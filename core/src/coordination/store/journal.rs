use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

pub struct RequestRow {
    pub action: String,
    pub principal_key: String,
    pub params: String,
    pub result_json: String,
}

pub fn request(db: &Connection, request_id: &str) -> Result<Option<RequestRow>> {
    Ok(db
        .query_row(
            "SELECT action,principal_key,params,result_json FROM coordination_request WHERE request_id=?1",
            [request_id],
            |r| {
                Ok(RequestRow {
                    action: r.get(0)?,
                    principal_key: r.get(1)?,
                    params: r.get(2)?,
                    result_json: r.get(3)?,
                })
            },
        )
        .optional()?)
}

pub fn request_insert(
    db: &Connection,
    request_id: &str,
    row: &RequestRow,
    created_at: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_request(request_id,action,principal_key,params,result_json,created_at) \
         VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            request_id,
            row.action,
            row.principal_key,
            row.params,
            row.result_json,
            created_at
        ],
    )?;
    Ok(())
}

pub fn event_insert(
    db: &Connection,
    event_id: &str,
    kind: &str,
    payload: &str,
    at: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO coordination_event(event_id,kind,payload,created_at) VALUES(?1,?2,?3,?4)",
        params![event_id, kind, payload, at],
    )?;
    Ok(())
}

pub fn event_rows(db: &Connection) -> Result<Vec<(i64, String, String)>> {
    let mut st = db.prepare("SELECT seq,kind,payload FROM coordination_event ORDER BY seq ASC")?;
    let mapped = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    let rows = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub struct CursorRow {
    pub view: String,
    pub scope_ref: String,
    pub target_ref: Option<String>,
    pub watermark_seq: i64,
    pub last_ms: i64,
    pub last_key: String,
    pub expires_ms: i64,
}

pub fn cursor_insert(db: &Connection, row: &CursorRow) -> Result<String> {
    let token: String = db.query_row("SELECT hex(randomblob(16))", [], |r| r.get(0))?;
    let full = format!("pc1-{token}");
    db.execute(
        "INSERT INTO coordination_page_cursor(token,view,scope_ref,target_ref,watermark_seq,last_ms,last_key,expires_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![full, row.view, row.scope_ref, row.target_ref, row.watermark_seq, row.last_ms, row.last_key, row.expires_ms],
    )?;
    Ok(full)
}

pub fn cursor_prune_expired(db: &Connection, now_ms: i64) -> Result<()> {
    db.execute(
        "DELETE FROM coordination_page_cursor WHERE expires_ms <= ?1",
        [now_ms],
    )?;
    Ok(())
}

pub fn cursor_get(db: &Connection, token: &str) -> Result<Option<CursorRow>> {
    Ok(db
        .query_row(
            "SELECT view,scope_ref,target_ref,watermark_seq,last_ms,last_key,expires_ms FROM coordination_page_cursor WHERE token=?1",
            [token],
            |r| {
                Ok(CursorRow {
                    view: r.get(0)?,
                    scope_ref: r.get(1)?,
                    target_ref: r.get(2)?,
                    watermark_seq: r.get(3)?,
                    last_ms: r.get(4)?,
                    last_key: r.get(5)?,
                    expires_ms: r.get(6)?,
                })
            },
        )
        .optional()?)
}

/// Stream matching journal entries without decoding unrelated result bodies.
/// This is a consistency check, never a cached reply to the current caller.
pub fn check_return_results(
    db: &Connection,
    original: &str,
    query: &str,
    step_id: &str,
    return_id: &str,
    mut check: impl FnMut(bool, &str, &str) -> bool,
) -> Result<bool> {
    let mut stmt = db.prepare(
        "SELECT action=?1, params, result_json
         FROM coordination_request
         WHERE action IN (?1,?2) AND CASE WHEN json_valid(params) THEN
              (action=?1 AND json_extract(params,'$[0]')=?3)
           OR (action=?2 AND json_extract(params,'$.returnId')=?4)
         ELSE 0 END",
    )?;
    let mut rows = stmt.query(params![original, query, step_id, return_id])?;
    while let Some(row) = rows.next()? {
        if !check(
            row.get(0)?,
            row.get_ref(1)?.as_str()?,
            row.get_ref(2)?.as_str()?,
        ) {
            return Ok(false);
        }
    }
    Ok(true)
}
