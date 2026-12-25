//! 事件和引发事件的事实使用同一事务，外部读取先授权。
use super::access::AccessTarget;
use super::db_err;
use crate::materials::{store, Failure, MaterialsDomain, PortResult, StoredEvent};
use rusqlite::{params, Connection};
use serde_json::{json, Value};

pub(super) fn emit_event(
    tx: &Connection,
    kind: &str,
    object_id: &str,
    revision: i64,
    mut payload: Value,
) -> PortResult<String> {
    let event_id = store::next_id(tx, "event").map_err(db_err)?;
    let at = store::rfc3339(store::now_epoch());
    payload["eventId"] = json!(event_id);
    if payload.get("at").is_none() {
        payload["at"] = json!(at);
    }
    tx.execute(
        "INSERT INTO files_events(event_id,kind,object_id,revision,payload)
         VALUES(?1,?2,?3,?4,?5)",
        params![event_id, kind, object_id, revision, payload.to_string()],
    )
    .map_err(db_err)?;
    Ok(event_id)
}

impl MaterialsDomain<'_> {
    /// 受信内部事件读取缝（供同核心投影管线在已鉴权后读取）。外部/门面调用
    /// 使用 [`Self::events_authorized`] 先过 AccessPort 的 read 门控。
    pub fn events(&self) -> PortResult<Vec<StoredEvent>> {
        events(self.db)
    }

    /// 经 AccessPort 授权 `read` 后读取材料事件；无权或跨账户主体拒绝。
    pub fn events_authorized(&self) -> PortResult<Vec<StoredEvent>> {
        self.authorize("ReadMaterialEvents", "read", AccessTarget::default())?;
        events(self.db)
    }
}

pub fn events(db: &Connection) -> PortResult<Vec<StoredEvent>> {
    let mut stmt = db
        .prepare(
            "SELECT seq,event_id,kind,object_id,revision,payload FROM files_events ORDER BY seq",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(db_err)?;
    let mut out = Vec::new();
    for row in rows {
        let (seq, event_id, kind, object_id, revision, payload) = row.map_err(db_err)?;
        let payload: Value = serde_json::from_str(&payload)
            .map_err(|_| Failure::Unavailable("事件负载无法解析".into()))?;
        out.push(StoredEvent {
            seq,
            event_id,
            kind,
            object_id,
            revision,
            payload,
        });
    }
    Ok(out)
}
