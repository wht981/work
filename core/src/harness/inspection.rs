use super::access::{
    expired, hidden, invalid, offline, outcome_uncertain, parse_now, passed, require_grant,
    session_unavailable, stale, unsupported,
};
use super::journal::{
    dedup_err, dedup_finish, dedup_lookup, dedup_ok, dedup_register, fingerprint, replay_as, Dedup,
};
use super::read::session_to_public;
use super::store::{grants, reads, registry, sessions};
use super::time::parse_rfc3339_millis;
use super::{
    catalog, store, HarnessPort, InspectRequest, InspectionView, NativeKey, SubscribeRequest,
    SubscriptionView, SESSION_CONFLICT,
};
use handoff::api::harness::{InspectNativeSession, SubscribeNativeSession};
use handoff::api::ApiError;
use rusqlite::{params, Connection, TransactionBehavior};
use serde::Serialize;

// The reader and creator compare the same evidence. A replacement grant
// never proves that the previous observer was continuously authorized.
#[derive(PartialEq, Serialize)]
pub(in crate::harness) struct Basis {
    pub key: NativeKey,
    pub generation: i64,
    #[serde(skip)]
    pub observed_from: i64,
    session_id: String,
    session_revision: i64,
    scope_id: String,
    grant_id: String,
    grant_revision: i64,
    withdrawals: i64,
}

impl Basis {
    pub(in crate::harness) fn current(
        db: &Connection,
        row: &sessions::SessionRow,
        scope_id: &str,
        now_ms: i64,
        action: &str,
    ) -> Result<Self, ApiError> {
        if row.state == SESSION_CONFLICT {
            return Err(session_unavailable("归属证据冲突，隔离待核实。"));
        }
        let env = registry::env(db, &row.harness_id)
            .map_err(|e| invalid(e.to_string()))?
            .ok_or_else(hidden)?;
        let grant = require_grant(db, &env, now_ms)?;
        let key = row.verified_key(&env).ok_or_else(hidden)?;
        let scope = catalog::current_scope(db, &env, &row.chat_id, scope_id)?;
        let facts = catalog::online(&scope)?;
        let caps = catalog::current_catalog(db, &scope)?;
        let observed_from = catalog::fresh(&caps, now_ms)?;
        let safe = match action {
            "subscribe" => facts.subscribe_side_effect_free,
            "inspect" => facts.inspect_side_effect_free,
            _ => false,
        };
        if !safe || !caps.actions.iter().any(|a| a == action) {
            return Err(unsupported("不能证明本次读取无副作用。"));
        }

        // Even when another overlapping grant stays live, a withdrawal must
        // invalidate the old observer. Scope this counter to the full subject.
        let withdrawals = db
            .query_row(
                "SELECT count(*) FROM harness_read_grant
             WHERE source_id=? AND account_id=? AND profile_id=? AND revoked<>0",
                params![key.source_id, key.account_id, key.profile_id],
                |r| r.get(0),
            )
            .map_err(|e| invalid(e.to_string()))?;
        Ok(Self {
            key,
            generation: env.generation,
            observed_from,
            session_id: row.id.clone(),
            session_revision: row.revision,
            scope_id: scope.id,
            grant_id: grant.id,
            grant_revision: grant.revision,
            withdrawals,
        })
    }
}

enum Gate {
    Replay(String),
    Proceed((sessions::SessionRow, registry::EnvRow, Basis)),
}

impl<P, W> crate::Core<P, W> {
    /// Shared gate for InspectNativeSession and SubscribeNativeSession:
    /// session, grant, dedup, scope currency, capability and the
    /// side-effect-free proof. The pending dedup record is committed
    /// before the caller's port call.
    fn inspect_gate(
        &mut self,
        now_ms: i64,
        request_id: &str,
        session_id: &str,
        scope_id: &str,
        action: &str,
        params: String,
    ) -> Result<Gate, ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let Some(session) =
            sessions::session(&tx, session_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(hidden());
        };
        let Some(env) =
            registry::env(&tx, &session.harness_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(hidden());
        };
        require_grant(&tx, &env, now_ms)?;
        match dedup_lookup(&tx, request_id, action, &params)? {
            Some(Dedup::Replay(outcome)) => {
                // Replaying a receipt does not restore the original subscription.
                tx.commit().map_err(|e| invalid(e.to_string()))?;
                return Ok(Gate::Replay(outcome));
            }
            Some(Dedup::Pending) => {
                tx.commit().map_err(|e| invalid(e.to_string()))?;
                return Err(outcome_uncertain());
            }
            None => {}
        }
        let needed = if action == "InspectNativeSession" {
            "inspect"
        } else {
            "subscribe"
        };
        let basis = Basis::current(&tx, &session, scope_id, now_ms, needed)?;
        dedup_register(&tx, request_id, action, &params)?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(Gate::Proceed((session, env, basis)))
    }

    /// InspectNativeSession (query/external_read): observe one bound
    /// session without waking or modifying it.
    pub fn harness_inspect_session(
        &mut self,
        port: &mut dyn HarnessPort,
        now: &str,
        req: &InspectNativeSession,
    ) -> Result<InspectionView, ApiError> {
        let now_ms = parse_now(now)?;
        let (session, env, basis) = match self.inspect_gate(
            now_ms,
            &req.request_id,
            &req.session_id,
            &req.scope_id,
            "InspectNativeSession",
            fingerprint(req)?,
        )? {
            Gate::Replay(outcome) => {
                return replay_as(&outcome, |mut view: InspectionView| {
                    view.replayed = true;
                    view
                });
            }
            Gate::Proceed(parts) => parts,
        };
        let key = basis.key;
        let observation = port.inspect(&InspectRequest {
            key: key.clone(),
            generation: env.generation,
        });
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        let Some(observation) = observation else {
            let err = offline();
            dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            return Err(err);
        };
        if observation.native_thread != key.native_thread {
            // 身份不符隔离，不以恢复线程探测，不揭示细节。
            let err = hidden();
            dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            return Err(err);
        }
        let view = InspectionView {
            session: session_to_public(&session),
            reachable: observation.reachable,
            history: observation.history.clone(),
            verified_at: observation.verified_at.clone(),
            replayed: false,
        };
        dedup_finish(
            &tx,
            &req.request_id,
            &dedup_ok(serde_json::to_value(&view).map_err(|e| invalid(e.to_string()))?),
        )?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(view)
    }

    /// SubscribeNativeSession (query/external_read). The effective
    /// deadline is the earliest of the requested until, the read grant and
    /// the capability expiry. Replays neither re-subscribe nor extend.
    pub fn harness_subscribe_session(
        &mut self,
        port: &mut dyn HarnessPort,
        now: &str,
        req: &SubscribeNativeSession,
    ) -> Result<SubscriptionView, ApiError> {
        let now_ms = parse_now(now)?;
        // A malformed deadline is a malformed request: refuse before any
        // dedup record or port call exists.
        let until_ms = parse_rfc3339_millis(&req.until)
            .ok_or_else(|| invalid("订阅截止时间必须是合法 RFC3339 时间戳。"))?;
        let (_, env, basis) = match self.inspect_gate(
            now_ms,
            &req.request_id,
            &req.session_id,
            &req.scope_id,
            "SubscribeNativeSession",
            fingerprint(req)?,
        )? {
            Gate::Replay(outcome) => {
                return replay_as(&outcome, |mut view: SubscriptionView| {
                    view.replayed = true;
                    view
                });
            }
            Gate::Proceed(parts) => parts,
        };
        let grant_expiry = grants::grant_min_expiry(
            &self.db,
            &env.source_id,
            &env.account_id,
            &env.profile_id,
            now_ms,
        )
        .map_err(|e| invalid(e.to_string()))?
        .ok_or_else(hidden)?;
        let caps = registry::caps_current(&self.db, &env.id, &req.scope_id)
            .map_err(|e| invalid(e.to_string()))?
            .filter(|c| c.generation == env.generation)
            .ok_or_else(|| unsupported("能力目录未知，不能订阅。"))?;
        // The effective deadline is the earliest instant; its display text
        // travels with the integer so views stay readable.
        let (effective, effective_ms) = [
            (req.until.as_str(), until_ms),
            (grant_expiry.0.as_str(), grant_expiry.1),
            (caps.expires_at.as_str(), caps.expires_at_ms),
        ]
        .into_iter()
        .min_by_key(|(_, ms)| *ms)
        .map(|(text, ms)| (text.to_string(), ms))
        .unwrap_or_default();
        if passed(now_ms, effective_ms) {
            return Err(expired("读权或能力依据已过有效期，不能订阅。"));
        }
        let handle = port.subscribe(&SubscribeRequest {
            key: basis.key.clone(),
            until: effective.clone(),
            generation: env.generation,
        });
        // The port runs outside the database transaction. Commit the handle and
        // its original evidence together, or release it after the transaction.
        let result = self.store_subscription(
            req,
            &basis,
            now_ms,
            (effective, effective_ms),
            handle.as_deref(),
        );
        if result.is_err() {
            if let Some(handle) = handle {
                port.unsubscribe(&handle);
            }
        }
        result
    }

    fn store_subscription(
        &mut self,
        req: &SubscribeNativeSession,
        basis: &Basis,
        now_ms: i64,
        (effective, effective_ms): (String, i64),
        handle: Option<&str>,
    ) -> Result<SubscriptionView, ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        let Some(handle) = handle else {
            let err = offline();
            dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            return Err(err);
        };
        let current = sessions::session(&tx, &basis.session_id)
            .map_err(|e| invalid(e.to_string()))?
            .ok_or_else(hidden)
            .and_then(|row| Basis::current(&tx, &row, &req.scope_id, now_ms, "subscribe"));
        if current.as_ref().ok() != Some(basis) {
            let err = current
                .err()
                .unwrap_or_else(|| stale("订阅期间依据已变化。"));
            dedup_finish(&tx, &req.request_id, &dedup_err(&err))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            return Err(err);
        }
        let row = reads::SubscriptionRow {
            id: store::next_id(&tx, "subscription", "hsub").map_err(|e| invalid(e.to_string()))?,
            request_id: req.request_id.clone(),
            session_id: basis.session_id.clone(),
            scope_id: req.scope_id.clone(),
            until: effective.clone(),
            until_ms: effective_ms,
            generation: basis.generation,
            handle: Some(handle.to_owned()),
            state: "active".to_string(),
        };
        reads::subscription_insert(&tx, &row).map_err(|e| invalid(e.to_string()))?;
        let view = SubscriptionView {
            subscription_id: row.id.clone(),
            session_id: basis.session_id.clone(),
            until: effective,
            replayed: false,
        };
        dedup_finish(
            &tx,
            &req.request_id,
            &serde_json::json!({"ok": view, "observationBasis": basis}).to_string(),
        )?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(view)
    }
}
