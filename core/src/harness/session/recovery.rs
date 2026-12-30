//! Re-establish local availability only. Resume preview, cursor creation,
//! and the execution ledger remain separate explicit operations.
use super::super::access::{outcome_uncertain, parse_now, stale};
use super::super::journal::{dedup_lookup, fingerprint, replay_as, Dedup};
use super::super::{HarnessPort, InspectRequest, InspectionView};
use super::*;
use handoff::api::harness::InspectNativeSession;
use rusqlite::Connection;

fn current(
    db: &Connection,
    req: &InspectNativeSession,
    endpoint: &InspectRequest,
    now_ms: i64,
) -> Result<(sessions::SessionRow, Basis), ApiError> {
    let row = sessions::session(db, &req.session_id)
        .map_err(|e| invalid(e.to_string()))?
        .ok_or_else(hidden)?;
    let basis = Basis::current(db, &row, &req.scope_id, now_ms, "inspect")?;
    if basis.key != endpoint.key || basis.generation != endpoint.generation {
        return Err(ambiguous("当前端点与原会话的身份、线程或代次不一致。"));
    }
    if !matches!(row.state.as_str(), SESSION_BOUND | SESSION_UNAVAILABLE) {
        return Err(session_unavailable("会话归属未核清。"));
    }
    Ok((row, basis))
}

fn recorded(db: &Connection, req: &InspectNativeSession) -> Result<String, ApiError> {
    match dedup_lookup(
        db,
        &req.request_id,
        "InspectNativeSession",
        &fingerprint(req)?,
    )? {
        Some(Dedup::Replay(outcome)) => Ok(outcome),
        Some(Dedup::Pending) => Err(outcome_uncertain()),
        None => Err(stale("请先只读核对原会话。")),
    }
}

impl<P, W> crate::Core<P, W> {
    /// The host supplies the verified identity of this read-only port, never
    /// a display name or the latest window selection. A replay cannot attach
    /// fresh evidence to an old or interrupted inspection.
    pub fn harness_reconcile_session(
        &mut self,
        port: &mut dyn HarnessPort,
        now: &str,
        req: &InspectNativeSession,
        endpoint: &InspectRequest,
    ) -> Result<InspectionView, ApiError> {
        let now_ms = parse_now(now)?;
        let (_, original) = current(&self.db, req, endpoint, now_ms)?;
        let view = self.harness_inspect_session(port, now, req)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        let (row, actual) = current(&tx, req, endpoint, now_ms)?;
        if original != actual
            || view.session != session_to_public(&row)
            || !(actual.observed_from..=now_ms).contains(&parse_now(&view.verified_at)?)
        {
            return Err(stale("核对期间原会话或依据已变化。"));
        }
        let outcome = recorded(&tx, req)?;
        actual.verify(&tx, &req.request_id, &outcome, !view.replayed)?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(view)
    }

    /// Explicitly confirm the recorded observation. The original request,
    /// live authorization and endpoint must still agree after a reopen.
    /// This method has no port and cannot resume a client or take a lock.
    pub fn harness_recover_session(
        &mut self,
        now: &str,
        req: &InspectNativeSession,
        endpoint: &InspectRequest,
    ) -> Result<Session, ApiError> {
        let now_ms = parse_now(now)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        let (row, basis) = current(&tx, req, endpoint, now_ms)?;
        let outcome = recorded(&tx, req)?;
        let view: InspectionView = replay_as(&outcome, |v| v)?;
        basis.verify(&tx, &req.request_id, &outcome, false)?;
        if row.state != SESSION_UNAVAILABLE
            || !view.reachable
            || view.session != session_to_public(&row)
            || !(basis.observed_from..=now_ms).contains(&parse_now(&view.verified_at)?)
        {
            return Err(session_unavailable("没有可核实的当前失联会话恢复依据。"));
        }
        let key = &basis.key;
        if sessions::writer_held(&tx, &key.encode()).map_err(|e| invalid(e.to_string()))?
            || crate::ledger::cross_writer_busy(
                &tx,
                &key.source_id,
                &key.account_id,
                &key.profile_id,
                &key.native_thread,
                None,
            )
            .map_err(|e| invalid(e.to_string()))?
        {
            return Err(writer_busy());
        }
        let restored = change_availability(&tx, row, SESSION_BOUND)?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(restored)
    }
}
