use super::access::{begin, db_err, is_terminal, parse_now};
use super::events::{emit_receipt_recorded, emit_run_changed};
use super::runs::run_to_public;
use super::time::parse_rfc3339_millis;
use super::{
    store, ReceiptObservation, ReceiptOutcome, KIND_ACCEPTED, KIND_FAILED, KIND_INTERRUPTED,
    KIND_NOT_SENT, KIND_PROGRESS, KIND_SUCCEEDED, RUN_ACCEPTED, RUN_NOT_SENT, RUN_UNKNOWN,
};
use handoff::api::execution::Receipt;
use handoff::api::ApiError;
use rusqlite::Transaction;

fn valid_kind(kind: &str) -> bool {
    matches!(
        kind,
        KIND_NOT_SENT
            | KIND_ACCEPTED
            | KIND_PROGRESS
            | KIND_SUCCEEDED
            | KIND_FAILED
            | KIND_INTERRUPTED
    )
}

fn receipt_to_public(row: &store::ReceiptRow) -> Receipt {
    Receipt {
        id: row.id.clone(),
        run_id: row.run_id.clone(),
        source_id: row.source_id.clone(),
        event_id: row.event_id.clone(),
        target_version: row.target_version.clone(),
        kind: row.kind.clone(),
        evidence_id: row.evidence_id.clone(),
        observed_at: row.observed_at.clone(),
        run_revision: row.run_revision,
    }
}

/// Apply one trusted receipt observation inside the caller's transaction.
pub(super) fn apply_observation(
    tx: &Transaction<'_>,
    now: &str,
    obs: &ReceiptObservation,
) -> Result<ReceiptOutcome, ApiError> {
    let isolate = |reason: &str| {
        Ok(ReceiptOutcome {
            recorded: false,
            run: None,
            receipt: None,
            reason: Some(reason.to_string()),
        })
    };
    if obs.run_id.trim().is_empty() {
        return isolate("缺少尝试引用。");
    }
    let Some(run) = store::run(tx, &obs.run_id).map_err(db_err)? else {
        return isolate("尝试不存在，错配隔离不入账。");
    };
    if obs.source_id != run.source_id
        || obs.account_id != run.account_id
        || obs.profile_id != run.profile_id
        || obs.route_id != run.route_ref
        || obs.generation != run.generation
    {
        return isolate("来源、账户、档案、路由或代次与冻结值不符，错配隔离。");
    }
    if obs.target_version != run.target_version {
        return isolate("回执目标版本与冻结版本不符，错配隔离。");
    }
    if obs.event_id.trim().is_empty() || obs.evidence_id.trim().is_empty() {
        return isolate("回执缺少非空事件或证据依据。");
    }
    if obs.native_object_id.trim().is_empty() {
        return isolate("回执缺少原生对象引用。");
    }
    if !valid_kind(&obs.kind) {
        return isolate("未知回执类别。");
    }
    if parse_rfc3339_millis(&obs.observed_at).is_none() {
        return isolate("回执观察时间不是合法时间戳。");
    }
    if let Some(rv) = obs.run_revision {
        if rv != run.revision {
            return isolate("回执修订与当前尝试修订不符，旧修订不入新状态。");
        }
    }
    if let Some(existing) = store::receipt_by_key(
        tx,
        &obs.source_id,
        &obs.account_id,
        &obs.profile_id,
        &obs.native_object_id,
        &obs.event_id,
    )
    .map_err(db_err)?
    {
        if existing.run_id == obs.run_id
            && existing.target_version == obs.target_version
            && existing.kind == obs.kind
            && existing.evidence_id == obs.evidence_id
            && existing.observed_at == obs.observed_at
            && existing.native_run_id == obs.native_run_id
        {
            return isolate("同一来源事件同内容，忽略重复。");
        }
        return isolate("同一来源事件身份出现不同内容或归属，冲突隔离。");
    }
    // Older adapters may omit the native ID. Once present it binds this
    // attempt, even if a different event carries a newer observation.
    if let Some(native_id) = obs.native_run_id.as_deref() {
        if native_id.trim().is_empty() {
            return isolate("回执提供的原生运行标识为空。");
        }
        if run
            .native_run_id
            .as_deref()
            .is_some_and(|bound| bound != native_id)
        {
            return isolate("回执与本次尝试已绑定的原生运行标识不符。");
        }
    }
    if run.state == RUN_NOT_SENT || is_terminal(&run.state) {
        return isolate("已确定未发或终态不可被新回执覆盖。");
    }
    let (new_state, state_changed) = if run.state == RUN_ACCEPTED {
        match obs.kind.as_str() {
            KIND_PROGRESS => (RUN_ACCEPTED, false),
            KIND_SUCCEEDED | KIND_FAILED | KIND_INTERRUPTED => (obs.kind.as_str(), true),
            _ => return isolate("已受理回执不能回退或重复受理。"),
        }
    } else if run.state == RUN_UNKNOWN {
        match obs.kind.as_str() {
            KIND_ACCEPTED => (RUN_ACCEPTED, true),
            KIND_SUCCEEDED | KIND_FAILED | KIND_INTERRUPTED => (obs.kind.as_str(), true),
            KIND_NOT_SENT => (RUN_NOT_SENT, true),
            _ => return isolate("未知尝试不能直接记录进展。"),
        }
    } else {
        return isolate("尝试状态不可推进。");
    };
    let new_revision = run.revision + 1;
    let writer_held = if new_state == RUN_NOT_SENT {
        false
    } else if is_terminal(new_state) {
        store::pending_approval(tx, &run.id).map_err(db_err)?
    } else {
        run.writer_held
    };
    let receipt_id = store::next_id(tx, "receipt", "receipt").map_err(db_err)?;
    let receipt_row = store::ReceiptRow {
        id: receipt_id.clone(),
        run_id: run.id.clone(),
        source_id: run.source_id.clone(),
        account_id: run.account_id.clone(),
        profile_id: run.profile_id.clone(),
        native_object: obs.native_object_id.clone(),
        event_id: obs.event_id.clone(),
        target_version: run.target_version.clone(),
        kind: obs.kind.clone(),
        evidence_id: obs.evidence_id.clone(),
        observed_at: obs.observed_at.clone(),
        native_run_id: obs.native_run_id.clone(),
        run_revision: new_revision,
    };
    store::receipt_insert(tx, &receipt_row).map_err(db_err)?;
    store::run_update_state(
        tx,
        &run.id,
        new_state,
        new_revision,
        writer_held,
        obs.native_run_id.as_deref(),
        Some(now),
    )
    .map_err(db_err)?;
    if state_changed {
        emit_run_changed(
            tx,
            now,
            &run.id,
            new_state,
            Some(receipt_id.clone()),
            new_revision,
        )?;
    }
    emit_receipt_recorded(tx, now, &run.id, &receipt_id, new_revision)?;
    let updated = store::run(tx, &run.id).map_err(db_err)?.unwrap_or(run);
    Ok(ReceiptOutcome {
        recorded: true,
        run: Some(run_to_public(&updated)),
        receipt: Some(receipt_to_public(&receipt_row)),
        reason: None,
    })
}

impl<P, W> crate::Core<P, W> {
    /// Trusted adapter seam: record one receipt observation. Mismatched or
    /// stale proofs are isolated without touching local state.
    pub fn execution_observe_receipt(
        &self,
        now: &str,
        obs: &ReceiptObservation,
    ) -> Result<ReceiptOutcome, ApiError> {
        let _ = parse_now(now)?;
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let outcome = apply_observation(&tx, now, obs)?;
        tx.commit().map_err(db_err)?;
        Ok(outcome)
    }

    /// Receipts recorded for one run, in accounting order.
    pub fn execution_receipts(&self, run_id: &str) -> Result<Vec<Receipt>, ApiError> {
        store::ensure(&self.db).map_err(db_err)?;
        Ok(store::receipts_for_run(&self.db, run_id)
            .map_err(db_err)?
            .iter()
            .map(receipt_to_public)
            .collect())
    }
}
