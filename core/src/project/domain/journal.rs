//! 请求冻结、去重、回放和原子提交。所有命令共用同一事务入口。
use super::{check_id, db_err, store, Failure, PortResult, ProjectDomain, StoredEvent};
use handoff::api::project::{ProjectChanged, TaskChanged};
use rusqlite::{Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Serialize};

impl ProjectDomain<'_> {
    // ---- 事件 --------------------------------------------------------

    pub(super) fn emit(
        db: &Connection,
        kind: &str,
        object_id: &str,
        revision: i64,
        payload: &impl Serialize,
    ) -> PortResult<()> {
        let event_id = store::next_id(db, "evt").map_err(db_err)?;
        let mut payload = serde_json::to_value(payload).map_err(db_err)?;
        payload["eventId"] = serde_json::Value::from(event_id.clone());
        db.execute(
            "INSERT INTO project_events(event_id, kind, object_id, revision, payload)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                event_id,
                kind,
                object_id,
                revision,
                serde_json::to_string(&payload).map_err(db_err)?
            ],
        )
        .map_err(db_err)?;
        Ok(())
    }

    pub(super) fn emit_project(
        db: &Connection,
        project_id: &str,
        revision: i64,
        intent: &str,
    ) -> PortResult<()> {
        Self::emit(
            db,
            "ProjectChanged",
            project_id,
            revision,
            &ProjectChanged {
                event_id: String::new(),
                project_id: project_id.to_string(),
                revision,
                intent: intent.to_string(),
            },
        )
    }

    pub(super) fn emit_task(
        db: &Connection,
        task_id: &str,
        revision: i64,
        intent: &str,
    ) -> PortResult<()> {
        Self::emit(
            db,
            "TaskChanged",
            task_id,
            revision,
            &TaskChanged {
                event_id: String::new(),
                task_id: task_id.to_string(),
                revision,
                intent: intent.to_string(),
            },
        )
    }

    /// 本域已提交事件（供 #73 投影与本模块测试；按提交序升序）。
    pub fn events(&self) -> PortResult<Vec<StoredEvent>> {
        let mut stmt = self
            .db
            .prepare(
                "SELECT seq, kind, object_id, revision, payload FROM project_events ORDER BY seq",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .map_err(db_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_err)?;
        rows.into_iter()
            .map(|(seq, kind, object_id, revision, payload)| {
                Ok(StoredEvent {
                    seq,
                    kind,
                    object_id,
                    revision,
                    payload: serde_json::from_str(&payload).map_err(db_err)?,
                })
            })
            .collect()
    }

    // ---- 去重台账 ----------------------------------------------------

    /// 权限核对通过后调用：同号同内容返回首次提交结果，同号换内容报 reused。
    fn dedup_lookup(
        db: &Connection,
        actor: &str,
        action: &str,
        request_id: &str,
        frozen: &str,
    ) -> PortResult<Option<String>> {
        let row = db
            .query_row(
                "SELECT action, frozen, result FROM project_requests
                 WHERE actor = ?1 AND request_id = ?2",
                rusqlite::params![actor, request_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(db_err)?;
        match row {
            None => Ok(None),
            Some((stored_action, stored_frozen, result)) => {
                if stored_action == action && stored_frozen == frozen {
                    Ok(Some(result))
                } else {
                    Err(Failure::Reused(format!(
                        "请求号 {request_id} 已用于其他内容"
                    )))
                }
            }
        }
    }

    fn dedup_record(
        db: &Connection,
        actor: &str,
        action: &str,
        request_id: &str,
        frozen: &str,
        result: &str,
    ) -> PortResult<()> {
        db.execute(
            "INSERT INTO project_requests(actor, request_id, action, frozen, result)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![actor, request_id, action, frozen, result],
        )
        .map_err(db_err)?;
        Ok(())
    }

    /// 写动作骨架：冻结输入 → 单事务 → 去重 → 执行 → 记录结果 → 提交。
    pub(super) fn write<R, F>(
        &self,
        actor: &str,
        action: &str,
        request: &impl Serialize,
        run: F,
    ) -> PortResult<R>
    where
        R: Serialize + DeserializeOwned,
        F: FnOnce(&Connection) -> PortResult<R>,
    {
        let request_id = serde_json::to_value(request).map_err(db_err)?["requestId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        check_id(&request_id, "requestId")?;
        let frozen = serde_json::to_string(request).map_err(db_err)?;
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let outcome = (|| {
            if let Some(result) = Self::dedup_lookup(&tx, actor, action, &request_id, &frozen)? {
                return serde_json::from_str(&result).map_err(db_err);
            }
            let result = run(&tx)?;
            Self::dedup_record(
                &tx,
                actor,
                action,
                &request_id,
                &frozen,
                &serde_json::to_string(&result).map_err(db_err)?,
            )?;
            Ok(result)
        })();
        match outcome {
            Ok(result) => {
                tx.commit().map_err(db_err)?;
                Ok(result)
            }
            Err(failure) => Err(failure),
        }
    }
}
