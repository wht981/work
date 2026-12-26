use crate::events::domain::{db_err, DResult, Failure, RowFact};
use rusqlite::{Connection, OptionalExtension, Row};

#[derive(Clone, Debug)]
pub(super) struct LogRow {
    pub seq: i64,
    pub txn_seq: i64,
    pub row_id: String,
    pub old_fact: Option<RowFact>,
    pub new_fact: Option<RowFact>,
    pub revision: i64,
    pub source_kind: String,
    pub source_id: String,
    pub source_revision: i64,
}

fn decode(row: &Row<'_>) -> DResult<LogRow> {
    let old_raw: Option<String> = row.get(3).map_err(db_err)?;
    let new_raw: Option<String> = row.get(4).map_err(db_err)?;
    let old_fact = match old_raw {
        Some(t) => Some(
            serde_json::from_str(&t)
                .map_err(|e| Failure::Unavailable(format!("日志旧投影损坏：{e}")))?,
        ),
        None => None,
    };
    let new_fact = match new_raw {
        Some(t) => Some(
            serde_json::from_str(&t)
                .map_err(|e| Failure::Unavailable(format!("日志新投影损坏：{e}")))?,
        ),
        None => None,
    };
    Ok(LogRow {
        seq: row.get(0).map_err(db_err)?,
        txn_seq: row.get(1).map_err(db_err)?,
        row_id: row.get(2).map_err(db_err)?,
        old_fact,
        new_fact,
        revision: row.get(5).map_err(db_err)?,
        source_kind: row.get(6).map_err(db_err)?,
        source_id: row.get(7).map_err(db_err)?,
        source_revision: row.get(8).map_err(db_err)?,
    })
}

const SELECT: &str = "SELECT seq, txn_seq, row_id, old_fact, new_fact, revision,
                             source_kind, source_id, source_revision FROM events_log";

pub(super) fn load_log_row(conn: &Connection, seq: i64) -> DResult<Option<LogRow>> {
    conn.query_row(&format!("{SELECT} WHERE seq=?1"), [seq], |row| {
        Ok(decode(row))
    })
    .optional()
    .map_err(db_err)?
    .transpose()
}

pub(super) fn load_after(conn: &Connection, archive: &str, position: i64) -> DResult<Vec<LogRow>> {
    let mut stmt = conn
        .prepare(&format!(
            "{SELECT} WHERE archive=?1 AND seq>?2 ORDER BY seq ASC"
        ))
        .map_err(db_err)?;
    let mut rows = stmt
        .query(rusqlite::params![archive, position])
        .map_err(db_err)?;
    let mut logs = vec![];
    while let Some(row) = rows.next().map_err(db_err)? {
        logs.push(decode(row)?);
    }
    Ok(logs)
}
