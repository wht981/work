//! Resolve the writer inside the same transaction as grant spend. A route
//! remains the address for the lease and receipts, never a second writer.
use super::access::{busy, db_err, hidden, stale};
use super::store::{self, ScopeRow};
use handoff::api::{code, ApiError};
use rusqlite::{params, Transaction};

struct NativeTarget {
    session: String,
    thread: String,
}

/// Only a resume *target* names an existing session. A fork's source is
/// read-only. Also recognize the raw thread used by older execution paths.
fn target(tx: &Transaction<'_>, scope: &ScopeRow) -> Result<Option<NativeTarget>, ApiError> {
    let raw = crate::ledger::writer_key(
        &scope.source_id,
        &scope.account_id,
        &scope.profile_id,
        &scope.route_ref,
    );
    let mut lookup = tx
        .prepare(
            "SELECT s.id, s.native_key, s.state='bound' AND r.generation=?2 AND e.generation=?2
         FROM harness_route r
         LEFT JOIN harness_session s ON s.id=r.session_id AND s.harness_id=r.harness_id
                                    AND s.chat_id=r.chat_id
         LEFT JOIN harness_env e ON e.id=r.harness_id AND e.source_id=?3
                                AND e.account_id=?4 AND e.profile_id=?5
         WHERE r.id=?1 AND r.mode='resume'
         UNION ALL
         SELECT s.id, s.native_key, s.state='bound' AND e.generation=?2
         FROM harness_session s LEFT JOIN harness_env e ON e.id=s.harness_id
         WHERE s.native_key=?6 OR s.id=?1",
        )
        .map_err(db_err)?;
    let mut rows = lookup
        .query(params![
            scope.route_ref,
            scope.generation,
            scope.source_id,
            scope.account_id,
            scope.profile_id,
            raw,
        ])
        .map_err(db_err)?;
    let Some(row) = rows.next().map_err(db_err)? else {
        return Ok(None);
    };
    let key: String = row
        .get::<_, Option<String>>(1)
        .map_err(db_err)?
        .ok_or_else(hidden)?;
    let [source, account, profile, thread] =
        serde_json::from_str::<[String; 4]>(&key).map_err(|_| hidden())?;
    if source != scope.source_id
        || account != scope.account_id
        || profile != scope.profile_id
        || thread.trim().is_empty()
    {
        return Err(hidden());
    }
    // The same string may denote both a route and a native handle.
    // Never pick an arbitrary winner when the address is ambiguous.
    let session = row.get(0).map_err(db_err)?;
    if row.get::<_, Option<bool>>(2).map_err(db_err)? != Some(true)
        || rows.next().map_err(db_err)?.is_some()
    {
        return Err(stale("接续线程归属、状态或代次已变化，重新核对。"));
    }
    if tx
        .prepare("SELECT 1 FROM harness_writer WHERE native_key=?")
        .and_then(|mut stmt| stmt.exists([key]))
        .map_err(db_err)?
    {
        return Err(busy());
    }
    Ok(Some(NativeTarget { session, thread }))
}

pub(super) fn require_idle(
    tx: &Transaction<'_>,
    scope: &ScopeRow,
    exclude_chat_request: Option<&str>,
) -> Result<Option<String>, ApiError> {
    if store::writer_by_route(
        tx,
        &scope.source_id,
        &scope.account_id,
        &scope.profile_id,
        &scope.route_ref,
    )
    .map_err(db_err)?
        || store::writer_by_action(tx, scope).map_err(db_err)?
    {
        return Err(busy());
    }
    let native = target(tx, scope)?;
    // Keep the native handle distinct from the original route used for receipts.
    let thread = native
        .as_ref()
        .map_or(scope.route_ref.as_str(), |n| &n.thread);
    if crate::ledger::cross_writer_busy_excluding(
        tx,
        &scope.source_id,
        &scope.account_id,
        &scope.profile_id,
        thread,
        Some(&scope.route_ref),
        exclude_chat_request,
    )
    .map_err(db_err)?
    {
        return Err(busy());
    }
    Ok(native.map(|n| n.session))
}

/// Do not let a lease or successful start outlive the verified binding.
/// The run itself owns the dispatch writer here, so only recheck the target.
pub(super) fn still_current(
    tx: &Transaction<'_>,
    scope: &ScopeRow,
    expected: Option<&str>,
) -> Result<bool, ApiError> {
    match target(tx, scope) {
        Ok(native) => Ok(native.as_ref().map(|n| n.session.as_str()) == expected),
        Err(e)
            if matches!(
                e.code.as_str(),
                code::NOT_PERMITTED | code::REVISION_MISMATCH | code::WRITE_LOCK_HELD
            ) =>
        {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}
