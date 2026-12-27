use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Clone, Debug, PartialEq)]
pub struct RunRow {
    pub id: String,
    pub request_id: String,
    pub revision: i64,
    pub state: String,
    pub actor_id: String,
    pub scope_id: String,
    pub grant_id: String,
    pub target_version: String,
    pub origin_id: String,
    pub message_id: Option<String>,
    pub chat_id: Option<String>,
    pub session_id: Option<String>,
    pub harness_id: Option<String>,
    pub bot_id: Option<String>,
    pub parent_run_id: Option<String>,
    pub retry_of: Option<String>,
    pub delivery_ids: Option<Vec<String>>,
    pub native_run_id: Option<String>,
    pub checked_at: Option<String>,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub route_ref: String,
    pub generation: i64,
    pub action: String,
    pub created_at: String,
    pub writer_held: bool,
}

const RUN_COLS: &str = "id,request_id,revision,state,actor_id,scope_id,grant_id,target_version,origin_id,message_id,chat_id,session_id,harness_id,bot_id,parent_run_id,retry_of,delivery_ids,native_run_id,checked_at,source_id,account_id,profile_id,route_ref,generation,action,created_at,writer_held";

fn run_row(row: &rusqlite::Row) -> rusqlite::Result<RunRow> {
    let delivery_ids: Option<String> = row.get(16)?;
    Ok(RunRow {
        id: row.get(0)?,
        request_id: row.get(1)?,
        revision: row.get(2)?,
        state: row.get(3)?,
        actor_id: row.get(4)?,
        scope_id: row.get(5)?,
        grant_id: row.get(6)?,
        target_version: row.get(7)?,
        origin_id: row.get(8)?,
        message_id: row.get(9)?,
        chat_id: row.get(10)?,
        session_id: row.get(11)?,
        harness_id: row.get(12)?,
        bot_id: row.get(13)?,
        parent_run_id: row.get(14)?,
        retry_of: row.get(15)?,
        delivery_ids: delivery_ids.and_then(|s| serde_json::from_str(&s).ok()),
        native_run_id: row.get(17)?,
        checked_at: row.get(18)?,
        source_id: row.get(19)?,
        account_id: row.get(20)?,
        profile_id: row.get(21)?,
        route_ref: row.get(22)?,
        generation: row.get(23)?,
        action: row.get(24)?,
        created_at: row.get(25)?,
        writer_held: row.get(26)?,
    })
}

pub fn run(db: &Connection, id: &str) -> Result<Option<RunRow>> {
    Ok(db
        .query_row(
            &format!("SELECT {RUN_COLS} FROM dispatch_run WHERE id=?"),
            [id],
            run_row,
        )
        .optional()?)
}

pub fn run_insert(db: &Connection, row: &RunRow) -> Result<()> {
    db.execute(
        "INSERT INTO dispatch_run VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            row.id,
            row.request_id,
            row.revision,
            row.state,
            row.actor_id,
            row.scope_id,
            row.grant_id,
            row.target_version,
            row.origin_id,
            row.message_id,
            row.chat_id,
            row.session_id,
            row.harness_id,
            row.bot_id,
            row.parent_run_id,
            row.retry_of,
            row.delivery_ids
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
            row.native_run_id,
            row.checked_at,
            row.source_id,
            row.account_id,
            row.profile_id,
            row.route_ref,
            row.generation,
            row.action,
            row.created_at,
            row.writer_held,
        ],
    )?;
    Ok(())
}

pub fn run_update_state(
    db: &Connection,
    id: &str,
    state: &str,
    revision: i64,
    writer_held: bool,
    native_run_id: Option<&str>,
    checked_at: Option<&str>,
) -> Result<()> {
    db.execute(
        "UPDATE dispatch_run SET state=?, revision=?, writer_held=?, native_run_id=COALESCE(?, native_run_id), checked_at=COALESCE(?, checked_at) WHERE id=?",
        params![state, revision, writer_held, native_run_id, checked_at, id],
    )?;
    Ok(())
}

pub fn run_release_writer(db: &Connection, id: &str) -> Result<()> {
    db.execute("UPDATE dispatch_run SET writer_held=0 WHERE id=?", [id])?;
    Ok(())
}

/// A run holds the logical writer while `writer_held=1`.
/// Trusted seam for #71/#74: freeze the direct origin/retry reference of an
/// already registered run. No public action accepts parentRunId/retryOf.
pub fn run_link_origin(
    db: &Connection,
    child_run_id: &str,
    parent_run_id: &str,
    retry_of: Option<&str>,
) -> Result<()> {
    db.execute(
        "UPDATE dispatch_run SET parent_run_id=?, retry_of=COALESCE(?, retry_of) WHERE id=?",
        params![parent_run_id, retry_of, child_run_id],
    )?;
    Ok(())
}

pub fn writer_by_route(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
    route: &str,
) -> Result<bool> {
    Ok(db
        .prepare(
            "SELECT 1 FROM dispatch_run WHERE source_id=? AND account_id=? AND profile_id=? AND route_ref=? AND writer_held=1",
        )?
        .exists(params![source, account, profile, route])?)
}

/// A purpose such as "send" is shared by unrelated messages. Keep the
/// cross-route fence for the original action or overlapping target. Missing
/// scope evidence cannot prove that two targets are independent.
pub fn writer_by_action(db: &Connection, scope: &super::ScopeRow) -> Result<bool> {
    Ok(db
        .prepare(
            "SELECT 1 FROM dispatch_run r LEFT JOIN dispatch_scope s ON s.id=r.scope_id
             WHERE r.source_id=? AND r.account_id=? AND r.profile_id=? AND r.action=?
             AND r.writer_held=1 AND (r.origin_id=? OR s.target_id=? OR s.id IS NULL)",
        )?
        .exists(params![
            scope.source_id,
            scope.account_id,
            scope.profile_id,
            scope.action,
            scope.origin_id,
            scope.target_id
        ])?)
}

/// A rejected answer becomes invalid for retries, but the native approval
/// remains outstanding until its resolution is observed.
pub fn pending_approval(db: &Connection, run_id: &str) -> Result<bool> {
    Ok(db
        .prepare("SELECT 1 FROM dispatch_approval WHERE run_id=? AND state <> 'resolved'")?
        .exists([run_id])?)
}

/// Release the logical writer once the run is terminal and all approvals are resolved.
pub fn release_writer_if_idle(db: &Connection, run_id: &str) -> Result<()> {
    let Some(run) = run(db, run_id)? else {
        return Ok(());
    };
    if !matches!(run.state.as_str(), "succeeded" | "failed" | "interrupted") {
        return Ok(());
    }
    if pending_approval(db, run_id)? {
        return Ok(());
    }
    if run.writer_held {
        run_release_writer(db, run_id)?;
    }
    Ok(())
}

pub fn runs_by_message(db: &Connection, message_id: &str) -> Result<Vec<RunRow>> {
    let mut stmt = db.prepare(&format!(
        "SELECT {RUN_COLS} FROM dispatch_run WHERE message_id=? ORDER BY rowid"
    ))?;
    let rows = stmt.query_map([message_id], run_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn followup_runs(db: &Connection, run_id: &str) -> Result<Vec<RunRow>> {
    let mut stmt = db.prepare(&format!(
        "SELECT {RUN_COLS} FROM dispatch_run WHERE retry_of=? OR parent_run_id=? ORDER BY rowid"
    ))?;
    let rows = stmt.query_map(params![run_id, run_id], run_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReceiptRow {
    pub id: String,
    pub run_id: String,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub native_object: String,
    pub event_id: String,
    pub target_version: String,
    pub kind: String,
    pub evidence_id: String,
    pub observed_at: String,
    pub native_run_id: Option<String>,
    pub run_revision: i64,
}

const RECEIPT_COLS: &str = "id,run_id,source_id,account_id,profile_id,native_object,event_id,target_version,kind,evidence_id,observed_at,native_run_id,run_revision";

fn receipt_row(row: &rusqlite::Row) -> rusqlite::Result<ReceiptRow> {
    Ok(ReceiptRow {
        id: row.get(0)?,
        run_id: row.get(1)?,
        source_id: row.get(2)?,
        account_id: row.get(3)?,
        profile_id: row.get(4)?,
        native_object: row.get(5)?,
        event_id: row.get(6)?,
        target_version: row.get(7)?,
        kind: row.get(8)?,
        evidence_id: row.get(9)?,
        observed_at: row.get(10)?,
        native_run_id: row.get(11)?,
        run_revision: row.get(12)?,
    })
}

pub fn receipt_by_key(
    db: &Connection,
    source: &str,
    account: &str,
    profile: &str,
    native_object: &str,
    event_id: &str,
) -> Result<Option<ReceiptRow>> {
    Ok(db
        .query_row(
            &format!(
                "SELECT {RECEIPT_COLS} FROM dispatch_receipt WHERE source_id=? AND account_id=? AND profile_id=? AND native_object=? AND event_id=?"
            ),
            params![source, account, profile, native_object, event_id],
            receipt_row,
        )
        .optional()?)
}

pub fn receipt_insert(db: &Connection, row: &ReceiptRow) -> Result<()> {
    db.execute(
        "INSERT INTO dispatch_receipt VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            row.id,
            row.run_id,
            row.source_id,
            row.account_id,
            row.profile_id,
            row.native_object,
            row.event_id,
            row.target_version,
            row.kind,
            row.evidence_id,
            row.observed_at,
            row.native_run_id,
            row.run_revision,
        ],
    )?;
    Ok(())
}

pub fn receipts_for_run(db: &Connection, run_id: &str) -> Result<Vec<ReceiptRow>> {
    let mut stmt = db.prepare(&format!(
        "SELECT {RECEIPT_COLS} FROM dispatch_receipt WHERE run_id=? ORDER BY rowid"
    ))?;
    let rows = stmt.query_map([run_id], receipt_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}
