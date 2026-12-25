use super::access::{
    hidden, invalid, offline, outcome_uncertain, parse_now, require_grant, stale, unsupported,
};
use super::journal::{
    dedup_err, dedup_finish, dedup_lookup, dedup_ok, dedup_register, fingerprint, replay_as, Dedup,
};
use super::read::caps_to_public;
use super::store::registry;
use super::time::parse_rfc3339_millis;
use super::{store, CatalogRequest, HarnessPort, RefreshOutcome, ScopeFacts};
use handoff::api::harness::{HarnessCapabilitiesChanged, RefreshHarnessCapabilities};
use handoff::api::ApiError;
use rusqlite::TransactionBehavior;

/// The scope identity a catalog response must echo.
pub(super) fn scope_key(scope: &registry::ScopeRow) -> String {
    serde_json::json!({
        "scopeId": scope.id,
        "chatId": scope.chat_id,
        "harnessId": scope.harness_id,
        "selection": scope.selection,
        "generation": scope.generation,
        "facts": serde_json::from_str::<serde_json::Value>(&scope.facts).unwrap_or_default(),
    })
    .to_string()
}

/// Union two capability lists, keeping the established order and dropping
/// duplicates (design: 数组去重).
fn merge_unique(base: &[String], extra: &[String]) -> Vec<String> {
    let mut merged = base.to_vec();
    for item in extra {
        if !merged.contains(item) {
            merged.push(item.clone());
        }
    }
    merged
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
        let (env, scope) = {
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
            require_grant(&tx, &env, now_ms)?;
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
            let Some(scope) =
                registry::scope(&tx, &req.scope_id).map_err(|e| invalid(e.to_string()))?
            else {
                return Err(stale("刷新的范围快照不存在或已失效。"));
            };
            let latest =
                registry::scope_latest(&tx, &scope.chat_id).map_err(|e| invalid(e.to_string()))?;
            if scope.harness_id != req.harness_id
                || scope.selection != req.selection
                || scope.generation != env.generation
                || latest.map(|l| l.selection) != Some(scope.selection)
            {
                return Err(stale("刷新依据或选择序号已过期，重读或重定位。"));
            }
            let facts: ScopeFacts =
                serde_json::from_str(&scope.facts).map_err(|e| invalid(e.to_string()))?;
            if !facts.online {
                return Err(offline());
            }
            if !facts.compatible || !facts.bounded {
                return Err(unsupported("环境实例与登记不兼容或宿主不可约束。"));
            }
            dedup_register(&tx, &req.request_id, "RefreshHarnessCapabilities", &params)?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            (env, scope)
        };

        let page = port.read_catalog(&CatalogRequest {
            source_id: env.source_id.clone(),
            account_id: env.account_id.clone(),
            profile_id: env.profile_id.clone(),
            scope_key: scope_key(&scope),
            generation: env.generation,
            selection: req.selection,
        });

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        let Some(page) = page else {
            let err = offline();
            dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            return Err(err);
        };
        // Late or wrong-generation responses are dropped without touching
        // the current catalog; a lower revision never rolls back a newer
        // accepted snapshot.
        let current = registry::caps_current(&tx, &req.harness_id, &req.scope_id)
            .map_err(|e| invalid(e.to_string()))?;
        let current_env = registry::env(&tx, &req.harness_id)
            .map_err(|e| invalid(e.to_string()))?
            .ok_or_else(|| hidden())?;
        if page.scope_key != scope_key(&scope) || page.generation != current_env.generation {
            let err = stale("迟到或错代次的目录响应已丢弃，当前目录保持不变。");
            dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            return Err(err);
        }
        if let Some(current) = &current {
            if page.revision < current.revision {
                let err = stale("目录响应修订低于已接纳版本，已丢弃。");
                dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
                tx.commit().map_err(|e| invalid(e.to_string()))?;
                return Err(err);
            }
            if page.revision == current.revision {
                let outcome = RefreshOutcome {
                    capabilities: caps_to_public(current),
                    replayed: true,
                    missing: current.missing.clone(),
                };
                dedup_finish(
                    &tx,
                    &req.request_id,
                    &dedup_ok(serde_json::to_value(&outcome).map_err(|e| invalid(e.to_string()))?),
                )?;
                tx.commit().map_err(|e| invalid(e.to_string()))?;
                return Ok(outcome);
            }
        }
        // A page without a parseable deadline can never back a decision;
        // drop it with zero side effects, leaving the current catalog.
        let Some(expires_at_ms) = parse_rfc3339_millis(&page.expires_at) else {
            let err = invalid("目录响应有效期不是合法 RFC3339 时间戳，已丢弃。");
            dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            return Err(err);
        };
        // 补页另验，范围内合并: a supplementary page extends the same
        // scope's not-yet-complete catalog; a page arriving over a complete
        // catalog starts a new series and replaces it wholesale, so
        // withdrawn capabilities never survive a full refresh and pages
        // from older revisions or other scopes never mix in.
        let (model_ids, actions) = match &current {
            Some(current) if !current.complete => (
                merge_unique(&current.model_ids, &page.model_ids),
                merge_unique(&current.actions, &page.actions),
            ),
            _ => (page.model_ids.clone(), page.actions.clone()),
        };
        let row = registry::CapsRow {
            id: store::next_id(&tx, "caps", "hcaps").map_err(|e| invalid(e.to_string()))?,
            harness_id: req.harness_id.clone(),
            scope_id: req.scope_id.clone(),
            revision: page.revision,
            selection: req.selection,
            generation: current_env.generation,
            observed_at: page.observed_at.clone(),
            expires_at: page.expires_at.clone(),
            expires_at_ms,
            complete: page.complete,
            missing: page.missing.clone(),
            model_ids,
            actions,
            evidence_id: page.evidence_id.clone(),
        };
        registry::caps_insert(&tx, &row).map_err(|e| invalid(e.to_string()))?;
        let event = HarnessCapabilitiesChanged {
            event_id: store::next_id(&tx, "event", "hevent").map_err(|e| invalid(e.to_string()))?,
            harness_id: req.harness_id.clone(),
            scope_id: req.scope_id.clone(),
            revision: page.revision,
            reason: "refresh".to_string(),
        };
        store::event_insert(
            &tx,
            &store::EventRow {
                event_id: event.event_id.clone(),
                revision: page.revision,
                kind: "HarnessCapabilitiesChanged".to_string(),
                payload: serde_json::to_string(&event).map_err(|e| invalid(e.to_string()))?,
            },
        )
        .map_err(|e| invalid(e.to_string()))?;
        let outcome = RefreshOutcome {
            capabilities: caps_to_public(&row),
            replayed: false,
            missing: page.missing.clone(),
        };
        dedup_finish(
            &tx,
            &req.request_id,
            &dedup_ok(serde_json::to_value(&outcome).map_err(|e| invalid(e.to_string()))?),
        )?;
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
