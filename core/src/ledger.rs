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

/// Across all three ledgers only one writer may own a logical
/// (source, account, profile, thread) at a time, including route aliases.
///
/// Key spaces and candidate generation (single source for all three tables):
/// - `thread` (`req.thread` / #13 `Request.thread`): logical/native thread string.
/// - `extra_route` (`route_id` from `harness_route.id` / `chat_attempts.route_id`,
///   or `scope.route_ref`): route identifier.
/// - `route_ref` (`dispatch_run.route_ref` / `Lease.route_id`): execution route ref,
///   which callers may set to either `req.thread` or `route_id`.
///
/// Candidate raw strings = `{thread, extra_route}` deduplicated. For JSON-tuple
/// columns (`attempts.writer`, `chat_attempts.thread`) each raw string is wrapped
/// as `writer_key(source, account, profile, raw)`. For bare `route_id` columns
/// (`chat_attempts.route_id`) raw strings are compared directly AND scoped by
/// `frozen` JSON's camelCase `sourceId`/`accountId`/`profileId` so another account's
/// identical string never conflicts. `dispatch_run.route_ref` is compared against
/// all raw candidates scoped by its subject columns. A bound native thread
/// also resolves to its session, even when the owner used a different preview.
/// Legacy and chat attempts block while unknown/accepted (chat also needs writer=1).
/// Dispatch owns its writer lifecycle. A terminal run can still have a pending
/// or unresolved approval, so writer_held alone determines its occupancy.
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
    let mut raws: Vec<String> = Vec::new();
    if !thread.is_empty() {
        raws.push(thread.to_string());
    }
    if let Some(extra) = extra_route.filter(|e| !e.trim().is_empty()) {
        if !raws.iter().any(|r| r == extra) {
            raws.push(extra.to_string());
        }
    }
    if raws.is_empty() {
        return Ok(false);
    }
    let wkeys: Vec<String> = raws
        .iter()
        .map(|raw| writer_key(source, account, profile, raw))
        .collect();

    if table_exists(db, "attempts") {
        for wk in &wkeys {
            if db
                .prepare(
                    "SELECT 1 FROM attempts WHERE writer=?1 AND state IN ('unknown','accepted')",
                )?
                .exists([wk])?
            {
                return Ok(true);
            }
        }
    }
    if table_exists(db, "chat_attempts") {
        for wk in &wkeys {
            if db
                .prepare(
                    "SELECT 1 FROM chat_attempts WHERE thread=?1 AND writer=1
                     AND state IN ('unknown','accepted') AND (?2 IS NULL OR request_id<>?2)",
                )?
                .exists(params![wk, exclude_chat_request])?
            {
                return Ok(true);
            }
        }
        for raw in &raws {
            if db
                .prepare(
                    "SELECT 1 FROM chat_attempts WHERE route_id=?1 AND writer=1
                     AND state IN ('unknown','accepted')
                     AND COALESCE(json_extract(frozen, '$.sourceId'), json_extract(frozen, '$.source_id'))=?2
                     AND COALESCE(json_extract(frozen, '$.accountId'), json_extract(frozen, '$.account_id'))=?3
                     AND COALESCE(json_extract(frozen, '$.profileId'), json_extract(frozen, '$.profile_id'))=?4
                     AND (?5 IS NULL OR request_id<>?5)",
                )?
                .exists(params![raw, source, account, profile, exclude_chat_request])?
            {
                return Ok(true);
            }
        }
    }
    if table_exists(db, "dispatch_run") {
        for raw in &raws {
            if db
                .prepare(
                    "SELECT 1 FROM dispatch_run WHERE writer_held=1
                     AND source_id=?1 AND account_id=?2 AND profile_id=?3 AND route_ref=?4",
                )?
                .exists(params![source, account, profile, raw])?
            {
                return Ok(true);
            }
        }
        if !thread.is_empty() {
            return dispatch_native_busy(db, source, account, profile, thread);
        }
    }
    Ok(false)
}

// A route is an address for leases and receipts. The native key is unique
// across sessions, so look up the owner independently of that address.
// A later change of generation or availability does not release a writer.
fn dispatch_native_busy(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
    thread: &str,
) -> rusqlite::Result<bool> {
    let session: Option<String> = db
        .query_row(
            "SELECT id FROM harness_session WHERE native_key=?",
            [writer_key(source, account, profile, thread)],
            |row| row.get(0),
        )
        .optional()?;
    let Some(session) = session else {
        return Ok(false);
    };

    // Old runs may only have their immutable preview. A new thread can
    // already be bound by SessionBound before RunContext is backfilled.
    db.prepare(
        "SELECT 1 FROM dispatch_run d
         LEFT JOIN harness_route r ON r.id=d.route_ref
         WHERE d.writer_held=1 AND d.source_id=?1 AND d.account_id=?2 AND d.profile_id=?3
           AND (d.session_id=?4 OR d.route_ref=?4 OR r.session_id=?4 OR (d.session_id IS NULL AND EXISTS(
               SELECT 1 FROM harness_event e WHERE e.kind='SessionBound'
                 AND json_extract(e.payload, '$.sessionId')=?4
                 AND json_extract(e.payload, '$.runId')=d.id
                 AND (d.chat_id IS NULL OR json_extract(e.payload, '$.chatId')=d.chat_id)
                 AND (d.harness_id IS NULL OR json_extract(e.payload, '$.harnessId')=d.harness_id)
           )))",
    )?
    .exists(params![source, account, profile, session])
}
