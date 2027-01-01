use super::access::{db_err, invalid};
use super::{store, ExecutionEvent};
use handoff::api::execution::{
    ExecutionGrantChanged, ReceiptRecorded, RunApprovalChanged, RunChanged, RunStopChanged,
    ToolReturnChanged,
};
use handoff::api::ApiError;
use rusqlite::Transaction;

/// Check the live stream, never the foreground selection. A service can
/// restart before the host has advanced every individual route counter.
/// Independent historical receipts still belong to their frozen attempt.
pub(super) fn stream_current(tx: &Transaction<'_>, run: &store::RunRow) -> Result<bool, ApiError> {
    check_stream(tx, run, StreamUse::Directed)
}

enum StreamUse {
    Directed,
    PendingObservation,
}

/// A direct run may have a raw address equal to another account's preview.
/// Keep its observed writer hold on the original run only. This never grants
/// a directed answer, stop or lookup. All generation checks still apply.
pub(super) fn pending_current(tx: &Transaction<'_>, run: &store::RunRow) -> Result<bool, ApiError> {
    check_stream(tx, run, StreamUse::PendingObservation)
}

fn check_stream(
    tx: &Transaction<'_>,
    run: &store::RunRow,
    usage: StreamUse,
) -> Result<bool, ApiError> {
    if store::generation(tx, &run.route_ref).map_err(db_err)? != Some(run.generation) {
        return Ok(false);
    }
    // Chat pins the service on the attempt. Direct submissions can instead
    // pin it via a preview or a native session. All available pins must
    // agree. Only a legacy route without any such pin uses its counter alone.
    tx.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM dispatch_run d
             LEFT JOIN harness_route r ON r.id=d.route_ref
             LEFT JOIN harness_session s ON s.id=d.session_id
             LEFT JOIN harness_env e ON e.id=coalesce(d.harness_id,r.harness_id,s.harness_id)
             WHERE d.id=?1
               AND (r.id IS NULL OR (r.harness_id=e.id AND r.generation=d.generation
                    AND (r.session_id IS NULL OR r.session_id=d.session_id)))
               AND (d.session_id IS NULL OR s.harness_id=e.id)
               AND ((d.harness_id IS NULL AND r.id IS NULL AND d.session_id IS NULL)
                    OR (e.generation=d.generation AND (
                        (e.source_id=d.source_id AND e.account_id=d.account_id AND e.profile_id=d.profile_id)
                        OR (?2 AND d.harness_id IS NULL AND d.session_id IS NULL
                            AND r.mode='new' AND r.session_id IS NULL))))
         )",
        rusqlite::params![run.id, matches!(usage, StreamUse::PendingObservation)],
        |row| row.get(0),
    )
    .map_err(db_err)
}

fn emit(tx: &Transaction<'_>, now: &str, event: &ExecutionEvent) -> Result<(), ApiError> {
    let event_id = store::next_id(tx, "event", "devent").map_err(db_err)?;
    let (kind, payload, revision) = match event {
        ExecutionEvent::RunChanged(e) => (
            "RunChanged",
            serde_json::to_string(&RunChanged {
                event_id: event_id.clone(),
                occurred_at: now.to_string(),
                ..e.clone()
            }),
            e.revision,
        ),
        ExecutionEvent::ReceiptRecorded(e) => (
            "ReceiptRecorded",
            serde_json::to_string(&ReceiptRecorded {
                event_id: event_id.clone(),
                occurred_at: now.to_string(),
                ..e.clone()
            }),
            e.revision,
        ),
        ExecutionEvent::ExecutionGrantChanged(e) => (
            "ExecutionGrantChanged",
            serde_json::to_string(&ExecutionGrantChanged {
                event_id: event_id.clone(),
                occurred_at: now.to_string(),
                ..e.clone()
            }),
            e.revision,
        ),
        ExecutionEvent::RunApprovalChanged(e) => (
            "RunApprovalChanged",
            serde_json::to_string(&RunApprovalChanged {
                event_id: event_id.clone(),
                occurred_at: now.to_string(),
                ..e.clone()
            }),
            e.revision,
        ),
        ExecutionEvent::RunStopChanged(e) => (
            "RunStopChanged",
            serde_json::to_string(&RunStopChanged {
                event_id: event_id.clone(),
                occurred_at: now.to_string(),
                ..e.clone()
            }),
            e.revision,
        ),
        ExecutionEvent::ToolReturnChanged(e) => (
            "ToolReturnChanged",
            serde_json::to_string(&ToolReturnChanged {
                event_id: event_id.clone(),
                occurred_at: now.to_string(),
                ..e.clone()
            }),
            e.revision,
        ),
    };
    let payload = payload.map_err(|e| invalid(e.to_string()))?;
    store::event_insert(
        tx,
        &store::EventRow {
            event_id,
            revision,
            kind: kind.to_string(),
            payload,
        },
    )
    .map_err(db_err)
}

pub(super) fn emit_run_changed(
    tx: &Transaction<'_>,
    now: &str,
    run_id: &str,
    state: &str,
    receipt_id: Option<String>,
    revision: i64,
) -> Result<(), ApiError> {
    emit(
        tx,
        now,
        &ExecutionEvent::RunChanged(RunChanged {
            event_id: String::new(),
            run_id: run_id.to_string(),
            state: state.to_string(),
            receipt_id,
            revision,
            occurred_at: String::new(),
        }),
    )
}

pub(super) fn emit_receipt_recorded(
    tx: &Transaction<'_>,
    now: &str,
    run_id: &str,
    receipt_id: &str,
    revision: i64,
) -> Result<(), ApiError> {
    emit(
        tx,
        now,
        &ExecutionEvent::ReceiptRecorded(ReceiptRecorded {
            event_id: String::new(),
            run_id: run_id.to_string(),
            receipt_id: receipt_id.to_string(),
            revision,
            occurred_at: String::new(),
        }),
    )
}

pub(super) fn emit_grant_changed(
    tx: &Transaction<'_>,
    now: &str,
    grant_id: &str,
    revision: i64,
) -> Result<(), ApiError> {
    emit(
        tx,
        now,
        &ExecutionEvent::ExecutionGrantChanged(ExecutionGrantChanged {
            event_id: String::new(),
            grant_id: grant_id.to_string(),
            revision,
            occurred_at: String::new(),
        }),
    )
}

pub(super) fn emit_approval_changed(
    tx: &Transaction<'_>,
    now: &str,
    approval_id: &str,
    run_id: &str,
    state: &str,
    revision: i64,
) -> Result<(), ApiError> {
    emit(
        tx,
        now,
        &ExecutionEvent::RunApprovalChanged(RunApprovalChanged {
            event_id: String::new(),
            approval_id: approval_id.to_string(),
            run_id: run_id.to_string(),
            state: state.to_string(),
            revision,
            occurred_at: String::new(),
        }),
    )
}

pub(super) fn emit_stop_changed(
    tx: &Transaction<'_>,
    now: &str,
    stop_id: &str,
    run_id: &str,
    state: &str,
    revision: i64,
) -> Result<(), ApiError> {
    emit(
        tx,
        now,
        &ExecutionEvent::RunStopChanged(RunStopChanged {
            event_id: String::new(),
            stop_id: stop_id.to_string(),
            run_id: run_id.to_string(),
            state: state.to_string(),
            revision,
            occurred_at: String::new(),
        }),
    )
}

pub(super) fn emit_return_changed(
    tx: &Transaction<'_>,
    now: &str,
    return_id: &str,
    run_id: &str,
    state: &str,
    revision: i64,
) -> Result<(), ApiError> {
    emit(
        tx,
        now,
        &ExecutionEvent::ToolReturnChanged(ToolReturnChanged {
            event_id: String::new(),
            return_id: return_id.to_string(),
            run_id: run_id.to_string(),
            state: state.to_string(),
            revision,
            occurred_at: String::new(),
        }),
    )
}

impl<P, W> crate::Core<P, W> {
    /// Domain events in emission order. #73 consumes them by eventId dedup.
    pub fn execution_events(&self) -> Result<Vec<ExecutionEvent>, ApiError> {
        store::ensure(&self.db).map_err(db_err)?;
        let mut out = Vec::new();
        for row in store::events(&self.db).map_err(db_err)? {
            let event = match row.kind.as_str() {
                "RunChanged" => ExecutionEvent::RunChanged(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                "ReceiptRecorded" => ExecutionEvent::ReceiptRecorded(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                "ExecutionGrantChanged" => ExecutionEvent::ExecutionGrantChanged(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                "RunApprovalChanged" => ExecutionEvent::RunApprovalChanged(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                "RunStopChanged" => ExecutionEvent::RunStopChanged(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                "ToolReturnChanged" => ExecutionEvent::ToolReturnChanged(
                    serde_json::from_str(&row.payload).map_err(|e| invalid(e.to_string()))?,
                ),
                other => return Err(invalid(format!("未知事件类别 {other}。"))),
            };
            out.push(event);
        }
        Ok(out)
    }
}
