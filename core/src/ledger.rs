//! Cross-ledger coordination helpers shared by the legacy #13 execution path,
//! the public execution domain (#70) and chat (#66). All queries run on the
//! caller's connection/transaction so checks and inserts commit atomically.

use rusqlite::{params, Connection, OptionalExtension};

pub(crate) fn table_exists(db: &Connection, name: &str) -> bool {
    db.query_row(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
        [name],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

pub(crate) fn writer_key(source: &str, account: &str, profile: &str, thread: &str) -> String {
    serde_json::to_string(&(source, account, profile, thread)).unwrap_or_default()
}

/// One logical writer `(source, account, profile, thread)` must not hold a live
/// writer claim in any of the three attempt/run ledgers at once. Extra route
/// references (e.g. a routeId distinct from a thread name) are also checked.
pub(crate) fn cross_writer_busy(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
    thread: &str,
    extra_route: Option<&str>,
) -> rusqlite::Result<bool> {
    cross_writer_busy_excluding(db, source, account, profile, thread, extra_route, None)
}

pub(crate) fn cross_writer_busy_excluding(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
    thread: &str,
    extra_route: Option<&str>,
    exclude_chat_request: Option<&str>,
) -> rusqlite::Result<bool> {
    let mut keys = vec![writer_key(source, account, profile, thread)];
    if let Some(extra) = extra_route.filter(|e| !e.is_empty() && *e != thread) {
        keys.push(writer_key(source, account, profile, extra));
    }
    if table_exists(db, "attempts") {
        for key in &keys {
            if db
                .prepare(
                    "SELECT 1 FROM attempts WHERE writer=?1 AND state IN ('unknown','accepted')",
                )?
                .exists([key])?
            {
                return Ok(true);
            }
        }
    }
    if table_exists(db, "chat_attempts") {
        for key in &keys {
            if db
                .prepare("SELECT 1 FROM chat_attempts WHERE thread=?1 AND writer=1 AND (?2 IS NULL OR request_id<>?2)")?
                .exists(params![key, exclude_chat_request])?
            {
                return Ok(true);
            }
        }
    }
    if table_exists(db, "dispatch_run") {
        let extra = extra_route.unwrap_or(thread);
        if db
            .prepare(
                "SELECT 1 FROM dispatch_run WHERE writer_held=1 AND source_id=?1 AND account_id=?2
                 AND profile_id=?3 AND (route_ref=?4 OR route_ref=?5)",
            )?
            .exists(params![source, account, profile, thread, extra])?
        {
            return Ok(true);
        }
    }
    Ok(false)
}
