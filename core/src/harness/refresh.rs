use super::access::{hidden, invalid, offline, outcome_uncertain, parse_now, require_grant, stale};
use super::journal::{
    dedup_err, dedup_finish, dedup_lookup, dedup_register, fingerprint, replay_as, Dedup,
};
use super::read::caps_to_public;
use super::store::{grants::GrantRow, registry};
use super::{catalog, store, CatalogPage, CatalogRequest, HarnessPort, RefreshOutcome};
use handoff::api::harness::{HarnessCapabilitiesChanged, RefreshHarnessCapabilities};
use handoff::api::{code, ApiError};
use rusqlite::{Transaction, TransactionBehavior};

/// The scope identity a catalog response must echo.
pub(super) fn scope_key(scope: &registry::ScopeRow) -> String {
    serde_json::json!({
        "scopeId": scope.id,
        "chatId": scope.chat_id,
        "harnessId": scope.harness_id,
        "locationId": scope.location_id,
        "selection": scope.selection,
        "generation": scope.generation,
        "facts": serde_json::from_str::<serde_json::Value>(&scope.facts).unwrap_or_default(),
    })
    .to_string()
}

/// Union two capability lists, keeping the established order and dropping
/// duplicates (design: 数组去重).
fn merge_unique(base: &[String], extra: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    base.iter()
        .chain(extra)
        .filter(|id| seen.insert(*id))
        .cloned()
        .collect()
}

enum CatalogUpdate {
    Unchanged(RefreshOutcome),
    New(CatalogPage, i64),
}

/// A new request must revalidate the evidence, even when its revision
/// is unchanged. Only the request journal can replay without checking it.
fn reconcile_page(
    mut page: CatalogPage,
    current: Option<&registry::CapsRow>,
    last_verified: Option<&str>,
    now_ms: i64,
) -> Result<CatalogUpdate, ApiError> {
    if current.is_some_and(|c| page.revision < c.revision) {
        return Err(stale("目录响应修订低于已接纳版本，已丢弃。"));
    }
    let (observed, mut deadline) = catalog::validate_page(&page, now_ms)?;
    if let Some(prior) = current.filter(|c| c.revision == page.revision) {
        let prior_start = catalog::fresh(prior, now_ms)?;
        if prior.complete && last_verified != Some(&prior.id) {
            return Err(stale("原目录修订已失效，须取得更新修订或重新选择环境。"));
        }
        let matches = page.complete == prior.complete
            && page.missing == prior.missing
            && page.evidence_id == prior.evidence_id
            && observed == prior_start
            && deadline == prior.expires_at_ms
            && merge_unique(&[], &page.model_ids) == prior.model_ids
            && merge_unique(&[], &page.actions) == prior.actions;
        let missing = if matches {
            prior.missing.clone()
        } else if !prior.complete && !page.complete {
            // Partial reads expose the original incomplete snapshot and
            // the reason for rejecting this page. Neither can back a route.
            Some(code::REVISION_MISMATCH.into())
        } else {
            return Err(stale("同一目录修订的证据不一致，须重新核实。"));
        };
        return Ok(CatalogUpdate::Unchanged(RefreshOutcome {
            capabilities: caps_to_public(prior),
            replayed: true,
            missing,
        }));
    }

    // Only an open series contributes to the next revision. Preserve
    // the whole intersection, including a start later than the read.
    let previous = current.filter(|c| !c.complete);
    if let Some(prior) = previous {
        // The port has no page cursor. Only adjacent revisions with
        // the same evidence reference can prove an unbroken series.
        if page.evidence_id != prior.evidence_id
            || prior.revision.checked_add(1) != Some(page.revision)
        {
            return Err(stale("补页来源变化或修订不连续，须重新核实缺页。"));
        }
        let prior_start = catalog::unexpired_start(prior, now_ms)?;
        if prior_start.max(observed) >= prior.expires_at_ms.min(deadline) {
            return Err(stale("补页与已有目录没有共同有效时段，须重新核实。"));
        }
        if prior_start > observed {
            page.observed_at = prior.observed_at.clone();
        }
        if prior.expires_at_ms < deadline {
            deadline = prior.expires_at_ms;
            page.expires_at = prior.expires_at.clone();
        }
    }
    page.model_ids = merge_unique(previous.map_or(&[], |c| &c.model_ids), &page.model_ids);
    page.actions = merge_unique(previous.map_or(&[], |c| &c.actions), &page.actions);
    Ok(CatalogUpdate::New(page, deadline))
}

struct RefreshBasis {
    env: registry::EnvRow,
    scope: registry::ScopeRow,
    grant: GrantRow,
    last_verified: Option<String>,
}

/// A partial catalog has no adapter cursor. A later page can only extend
/// it while the read series is uninterrupted and under the original grant.
/// Out-of-order pages are discarded as before. An outage, pending request
/// or legacy record without a grant requires a fresh explicit selection.
fn check_open_series(
    tx: &Transaction<'_>,
    scope: &registry::ScopeRow,
    grant: &GrantRow,
    now_ms: i64,
) -> Result<(), ApiError> {
    let Some(partial) = registry::caps_current(tx, &scope.harness_id, &scope.id)
        .map_err(|e| invalid(e.to_string()))?
        .filter(|caps| !caps.complete)
    else {
        return Ok(());
    };
    catalog::unexpired_start(&partial, now_ms)?;
    let interrupted = || stale("目录补页已中断或读权已变化，请重新选择环境并刷新。");
    let (request, _) = registry::latest_refresh(tx, &scope.id, Some(code::REVISION_MISMATCH))
        .map_err(|e| invalid(e.to_string()))?
        .filter(|(_, accepted)| accepted.as_ref() == Some(&partial.id))
        .ok_or_else(interrupted)?;
    let log = store::reads::read_log(tx, &request)
        .map_err(|e| invalid(e.to_string()))?
        .ok_or_else(interrupted)?;
    let record: serde_json::Value =
        serde_json::from_str(&log.outcome).map_err(|_| interrupted())?;
    if record["pageGrant"].as_str() != Some(&grant.id) {
        return Err(interrupted());
    }
    Ok(())
}

impl RefreshBasis {
    /// Freeze the selection and page history before recording this request.
    fn prepare(
        tx: &Transaction<'_>,
        req: &RefreshHarnessCapabilities,
        env: registry::EnvRow,
        grant: GrantRow,
        now_ms: i64,
    ) -> Result<Self, ApiError> {
        let scope = registry::scope(tx, &req.scope_id)
            .map_err(|e| invalid(e.to_string()))?
            .ok_or_else(|| stale("刷新的范围快照不存在或已失效。"))?;
        catalog::current_scope(tx, &env, &scope.chat_id, &scope.id)?;
        if scope.selection != req.selection {
            return Err(stale("刷新依据或选择序号已过期，重读或重定位。"));
        }
        catalog::online(&scope)?;
        check_open_series(tx, &scope, &grant, now_ms)?;
        // For complete catalogs, an outage permits explicit verification
        // of identical evidence (#212). A conflict or pending read does not.
        let last_verified =
            registry::latest_refresh(tx, &scope.id, Some(code::TEMPORARILY_UNAVAILABLE))
                .map_err(|e| invalid(e.to_string()))?
                .and_then(|(_, accepted)| accepted);
        Ok(Self {
            env,
            scope,
            grant,
            last_verified,
        })
    }

    /// Recheck the frozen subject at the write boundary. A display rename
    /// is harmless. A replacement grant never covers a read already made.
    fn check(
        &self,
        tx: &Transaction<'_>,
        request_id: &str,
        page: Option<CatalogPage>,
        now_ms: i64,
    ) -> Result<CatalogUpdate, ApiError> {
        let env = registry::env(tx, &self.env.id)
            .map_err(|e| invalid(e.to_string()))?
            .ok_or_else(hidden)?;
        if env.generation != self.env.generation {
            return Err(stale("读取期间环境已换代，丢弃原响应。"));
        }
        if require_grant(tx, &env, now_ms)? != self.grant {
            return Err(stale("读取期间读权已变化，须重新核实。"));
        }
        let scope = catalog::current_scope(tx, &env, &self.scope.chat_id, &self.scope.id)?;
        let latest =
            registry::latest_refresh(tx, &scope.id, None).map_err(|e| invalid(e.to_string()))?;
        if scope != self.scope || !latest.is_some_and(|(id, _)| id == request_id) {
            return Err(stale("范围已变化或已有更新的目录请求，迟到响应已丢弃。"));
        }
        let page = page.ok_or_else(offline)?;
        if page.scope_key != scope_key(&scope) || page.generation != env.generation {
            return Err(stale("迟到或错代次的目录响应已丢弃，当前目录保持不变。"));
        }
        let current =
            registry::caps_current(tx, &env.id, &scope.id).map_err(|e| invalid(e.to_string()))?;
        reconcile_page(
            page,
            current.as_ref(),
            self.last_verified.as_deref(),
            now_ms,
        )
    }
}

impl<P, W> crate::Core<P, W> {
    /// RefreshHarnessCapabilities (query/external_read). The dedup record
    /// is committed before the port call; replays serve the recorded
    /// result without a new call. Late, drifted or older-revision
    /// responses are dropped with zero side effects and never roll back or
    /// re-enable an older catalog.
    pub fn harness_refresh_capabilities(
        &mut self,
        port: &mut dyn HarnessPort,
        now: &str,
        req: &RefreshHarnessCapabilities,
    ) -> Result<RefreshOutcome, ApiError> {
        // Gate phase: grant first, then the dedup conflict/replay check,
        // then scope currency. The pending dedup record is the last step
        // before commit — no external call happens before it exists.
        let now_ms = parse_now(now)?;
        let basis = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| invalid(e.to_string()))?;
            store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
            let Some(env) =
                registry::env(&tx, &req.harness_id).map_err(|e| invalid(e.to_string()))?
            else {
                return Err(hidden());
            };
            let grant = require_grant(&tx, &env, now_ms)?;
            let params = fingerprint(req)?;
            match dedup_lookup(&tx, &req.request_id, "RefreshHarnessCapabilities", &params)? {
                Some(Dedup::Replay(outcome)) => {
                    tx.commit().map_err(|e| invalid(e.to_string()))?;
                    return self.replay_refresh(&outcome);
                }
                Some(Dedup::Pending) => {
                    tx.commit().map_err(|e| invalid(e.to_string()))?;
                    return Err(outcome_uncertain());
                }
                None => {}
            }
            let basis = RefreshBasis::prepare(&tx, req, env, grant, now_ms)?;
            dedup_register(&tx, &req.request_id, "RefreshHarnessCapabilities", &params)?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            basis
        };

        let env = &basis.env;
        let page = port.read_catalog(&CatalogRequest {
            source_id: env.source_id.clone(),
            account_id: env.account_id.clone(),
            profile_id: env.profile_id.clone(),
            scope_key: scope_key(&basis.scope),
            generation: env.generation,
            selection: req.selection,
        });

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        let checked = basis.check(&tx, &req.request_id, page, now_ms);
        let outcome = match checked {
            Ok(CatalogUpdate::Unchanged(previous)) => previous,
            Ok(CatalogUpdate::New(page, deadline)) => {
                insert_page(&tx, &basis.scope, page, deadline)?
            }
            Err(err) => {
                dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
                tx.commit().map_err(|e| invalid(e.to_string()))?;
                return Err(err);
            }
        };
        // Journal-only metadata outside the public replay value.
        let mut record = serde_json::json!({"ok": outcome});
        if !outcome.capabilities.complete {
            record["pageGrant"] = basis.grant.id.into();
        }
        dedup_finish(&tx, &req.request_id, &record.to_string())?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(outcome)
    }

    fn replay_refresh(&self, outcome: &str) -> Result<RefreshOutcome, ApiError> {
        replay_as(outcome, |mut value: RefreshOutcome| {
            value.replayed = true;
            value
        })
    }
}

fn insert_page(
    tx: &Transaction<'_>,
    scope: &registry::ScopeRow,
    page: CatalogPage,
    expires_at_ms: i64,
) -> Result<RefreshOutcome, ApiError> {
    let row = registry::CapsRow {
        id: store::next_id(tx, "caps", "hcaps").map_err(|e| invalid(e.to_string()))?,
        harness_id: scope.harness_id.clone(),
        scope_id: scope.id.clone(),
        revision: page.revision,
        selection: scope.selection,
        generation: scope.generation,
        observed_at: page.observed_at,
        expires_at: page.expires_at,
        expires_at_ms,
        complete: page.complete,
        missing: page.missing.clone(),
        model_ids: page.model_ids,
        actions: page.actions,
        evidence_id: page.evidence_id,
    };
    registry::caps_insert(tx, &row).map_err(|e| invalid(e.to_string()))?;
    let event = HarnessCapabilitiesChanged {
        event_id: store::next_id(tx, "event", "hevent").map_err(|e| invalid(e.to_string()))?,
        harness_id: scope.harness_id.clone(),
        scope_id: scope.id.clone(),
        revision: page.revision,
        reason: "refresh".to_string(),
    };
    store::event_insert(
        tx,
        &store::EventRow {
            event_id: event.event_id.clone(),
            revision: page.revision,
            kind: "HarnessCapabilitiesChanged".to_string(),
            payload: serde_json::to_string(&event).map_err(|e| invalid(e.to_string()))?,
        },
    )
    .map_err(|e| invalid(e.to_string()))?;
    Ok(RefreshOutcome {
        capabilities: caps_to_public(&row),
        replayed: false,
        missing: page.missing,
    })
}
