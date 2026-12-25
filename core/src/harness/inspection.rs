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
    store, HarnessPort, InspectRequest, InspectionView, NativeKey, ScopeFacts, SubscribeRequest,
    SubscriptionView, SESSION_CONFLICT,
};
use handoff::api::harness::{InspectNativeSession, SubscribeNativeSession};
use handoff::api::ApiError;
use rusqlite::TransactionBehavior;

enum Gate {
    Replay(String),
    Proceed(
        (
            sessions::SessionRow,
            registry::EnvRow,
            registry::ScopeRow,
            NativeKey,
        ),
    ),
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
                tx.commit().map_err(|e| invalid(e.to_string()))?;
                return Ok(Gate::Replay(outcome));
            }
            Some(Dedup::Pending) => {
                tx.commit().map_err(|e| invalid(e.to_string()))?;
                return Err(outcome_uncertain());
            }
            None => {}
        }
        let Some(scope) = registry::scope(&tx, scope_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(stale("范围快照不存在或已失效。"));
        };
        if scope.generation != env.generation || scope.harness_id != env.id {
            // 身份不符或旧代次一律隔离，不以恢复线程探测。
            return Err(hidden());
        }
        if session.state == SESSION_CONFLICT {
            return Err(session_unavailable("归属证据冲突，隔离待核实。"));
        }
        let Some(key_str) = session.native_key.clone() else {
            return Err(hidden());
        };
        let key = NativeKey {
            source_id: env.source_id.clone(),
            account_id: env.account_id.clone(),
            profile_id: env.profile_id.clone(),
            native_thread: serde_json::from_str::<Vec<String>>(&key_str)
                .map(|v| v.get(3).cloned().unwrap_or_default())
                .unwrap_or_default(),
        };
        let caps = registry::caps_current(&tx, &env.id, scope_id)
            .map_err(|e| invalid(e.to_string()))?
            .filter(|c| c.generation == env.generation)
            .ok_or_else(|| unsupported("能力目录未知，不能读取原生上下文。"))?;
        if passed(now_ms, caps.expires_at_ms) {
            return Err(expired("能力目录已过期，不能读取原生上下文。"));
        }
        let needed = if action == "InspectNativeSession" {
            "inspect"
        } else {
            "subscribe"
        };
        if !caps.complete || !caps.actions.iter().any(|a| a == needed) {
            return Err(unsupported(format!("当前能力目录不支持 {needed}。")));
        }
        let facts: ScopeFacts =
            serde_json::from_str(&scope.facts).map_err(|e| invalid(e.to_string()))?;
        let side_effect_free = if action == "InspectNativeSession" {
            facts.inspect_side_effect_free
        } else {
            facts.subscribe_side_effect_free
        };
        if !side_effect_free {
            return Err(unsupported(
                "无法证明读取无副作用，或订阅会唤醒、恢复、修改线程，拒绝探测。",
            ));
        }
        dedup_register(&tx, request_id, action, &params)?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(Gate::Proceed((session, env, scope, key)))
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
        let (session, env, scope, key) = match self.inspect_gate(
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
        let _ = &scope;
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
        let (session, env, scope, key) = match self.inspect_gate(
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
        let caps = registry::caps_current(&self.db, &env.id, &scope.id)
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
            key: key.clone(),
            until: effective.clone(),
            generation: env.generation,
        });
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
        let row = reads::SubscriptionRow {
            id: store::next_id(&tx, "subscription", "hsub").map_err(|e| invalid(e.to_string()))?,
            request_id: req.request_id.clone(),
            session_id: session.id.clone(),
            scope_id: scope.id.clone(),
            until: effective.clone(),
            until_ms: effective_ms,
            generation: env.generation,
            handle: Some(handle),
            state: "active".to_string(),
        };
        reads::subscription_insert(&tx, &row).map_err(|e| invalid(e.to_string()))?;
        let view = SubscriptionView {
            subscription_id: row.id.clone(),
            session_id: session.id.clone(),
            until: effective,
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
}
