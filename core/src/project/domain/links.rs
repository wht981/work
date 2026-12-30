//! 任务关联的当前值、双向读取、历史与事件。独立编辑和转移共用同一个关系写入点。
mod project;
use super::{
    db_err, invalid, store, Failure, PortResult, ProjectDomain, TaskLinksResult,
    LINK_ENDPOINT_KINDS, MARK_ASSIGNED, MARK_RELATED,
};
use handoff::api::project::{ReadTaskLinks, TaskLink, TaskLinkChanged};
use rusqlite::{Connection, OptionalExtension};

impl ProjectDomain<'_> {
    pub(super) fn removal_endpoints(&self, id: &str) -> PortResult<Vec<(String, String)>> {
        let mut stmt = self
            .db
            .prepare(
                "SELECT target_kind, target_id FROM project_task_links
                         WHERE task_id = ?1 AND mark IS NOT NULL
                         ORDER BY target_kind, target_id",
            )
            .map_err(db_err)?;
        let raw_refs: Vec<(String, String)> = stmt
            .query_map([id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(db_err)?
            .collect::<Result<_, _>>()
            .map_err(db_err)?;
        Ok(raw_refs)
    }

    pub(super) fn link_pair(
        db: &Connection,
        task: &str,
        kind: &str,
        id: &str,
    ) -> PortResult<(Option<String>, i64)> {
        let row = db
            .query_row(
                "SELECT mark, revision FROM project_task_links
                 WHERE task_id = ?1 AND target_kind = ?2 AND target_id = ?3",
                rusqlite::params![task, kind, id],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        Ok(row.unwrap_or((None, 0)))
    }

    pub(super) fn check_mark_known(mark: &Option<String>) -> PortResult<()> {
        if let Some(mark) = mark {
            if mark != MARK_RELATED && mark != MARK_ASSIGNED {
                return Err(Failure::Unsupported(format!("不可解释的负责标记 {mark}")));
            }
        }
        Ok(())
    }

    pub fn read_task_links(&self, req: &ReadTaskLinks) -> PortResult<TaskLinksResult> {
        let task_id = req
            .task_id
            .as_deref()
            .map(|s| store::trim_owned(s))
            .filter(|s| !s.is_empty());
        let target_kind = req
            .target_kind
            .as_deref()
            .map(|s| store::trim_owned(s))
            .filter(|s| !s.is_empty());
        let target_id = req
            .target_id
            .as_deref()
            .map(|s| store::trim_owned(s))
            .filter(|s| !s.is_empty());
        if target_kind.is_some() != target_id.is_some() {
            return invalid("targetKind 与 targetId 须成对传");
        }
        if let Some(mark) = req.mark.as_deref() {
            if mark != MARK_RELATED && mark != MARK_ASSIGNED {
                return invalid(format!("未知标记 {mark}"));
            }
        }
        if let Some(kind) = &target_kind {
            if !LINK_ENDPOINT_KINDS.contains(&kind.as_str()) {
                return invalid(format!("未知端点种类 {kind}"));
            }
        }
        if task_id.is_none() && target_id.is_none() {
            return invalid("taskId 或完整目标端至少给一项");
        }
        if let Some(id) = &task_id {
            Self::live_task(&self.db, id)?;
        }
        let mut sql =
            "SELECT task_id, target_kind, target_id, mark, revision FROM project_task_links"
                .to_string();
        let mut params: Vec<String> = Vec::new();
        let mut clauses: Vec<String> = Vec::new();
        if let Some(id) = &task_id {
            params.push(id.clone());
            clauses.push(format!("task_id = ?{}", params.len()));
        }
        if let Some(kind) = &target_kind {
            params.push(kind.clone());
            clauses.push(format!("target_kind = ?{}", params.len()));
        }
        if let Some(id) = &target_id {
            params.push(id.clone());
            clauses.push(format!("target_id = ?{}", params.len()));
        }
        if !clauses.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&clauses.join(" AND "));
        }
        sql.push_str(" ORDER BY task_id, target_kind, target_id");
        let mut stmt = self.db.prepare(&sql).map_err(db_err)?;
        let rows: Vec<(String, String, String, Option<String>, i64)> = stmt
            .query_map(rusqlite::params_from_iter(params.iter()), |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .map_err(db_err)?
            .collect::<Result<_, _>>()
            .map_err(db_err)?;
        let mut links = Vec::new();
        let mut pair_revision = None;
        for (task, kind, id, mark, revision) in rows {
            Self::check_mark_known(&mark)?;
            let Some(mark) = mark else {
                // 当前无显式关系；精查一对时单独给最近修订。
                if task_id.is_some() && target_id.is_some() {
                    pair_revision = Some(revision);
                }
                continue;
            };
            // 读两端关系须两端可见。
            if !self.access.visible(&kind, &id) {
                continue;
            }
            // 筛选 related 包括普通相关及负责，筛选 assigned 只看负责。
            if req.mark.as_deref() == Some(MARK_ASSIGNED) && mark != MARK_ASSIGNED {
                continue;
            }
            links.push(TaskLink {
                task_id: task,
                target_kind: kind,
                target_id: id,
                mark,
                revision,
            });
        }
        if task_id.is_some() && target_id.is_some() && pair_revision.is_none() && links.is_empty() {
            pair_revision = Some(0);
        }
        let mut history = Vec::new();
        if req.history {
            let mut sql = "SELECT event_id, task_id, target_kind, target_id, revision, linked,
                           mark, change_id, actor_id, at FROM project_task_link_history"
                .to_string();
            let mut params: Vec<String> = Vec::new();
            let mut clauses: Vec<String> = Vec::new();
            if let Some(id) = &task_id {
                params.push(id.clone());
                clauses.push(format!("task_id = ?{}", params.len()));
            }
            if let Some(kind) = &target_kind {
                params.push(kind.clone());
                clauses.push(format!("target_kind = ?{}", params.len()));
            }
            if let Some(id) = &target_id {
                params.push(id.clone());
                clauses.push(format!("target_id = ?{}", params.len()));
            }
            if !clauses.is_empty() {
                sql.push_str(" WHERE ");
                sql.push_str(&clauses.join(" AND "));
            }
            sql.push_str(" ORDER BY seq");
            let mut stmt = self.db.prepare(&sql).map_err(db_err)?;
            let events: Vec<TaskLinkChanged> = stmt
                .query_map(rusqlite::params_from_iter(params.iter()), |r| {
                    Ok(TaskLinkChanged {
                        event_id: r.get(0)?,
                        task_id: r.get(1)?,
                        target_kind: r.get(2)?,
                        target_id: r.get(3)?,
                        revision: r.get(4)?,
                        linked: r.get::<_, i64>(5)? != 0,
                        mark: r.get(6)?,
                        change_id: r.get(7)?,
                        actor_id: r.get(8)?,
                        at: r.get(9)?,
                    })
                })
                .map_err(db_err)?
                .collect::<Result<_, _>>()
                .map_err(db_err)?;
            for event in events {
                if self.access.visible(&event.target_kind, &event.target_id) {
                    history.push(event);
                }
            }
        }
        Ok(TaskLinksResult {
            links,
            pair_revision,
            history,
        })
    }

    pub(super) fn invalidate_links(
        tx: &Connection,
        object_id: &str,
        actor: &str,
    ) -> PortResult<()> {
        // 删除任务使相应关系失效，逐对给事件供投影重读。
        let change = Change::new(tx, object_id, actor)?;
        let mut stmt = tx
            .prepare(
                "SELECT target_kind, target_id, revision FROM project_task_links
                             WHERE task_id = ?1 AND mark IS NOT NULL",
            )
            .map_err(db_err)?;
        let pairs: Vec<(String, String, i64)> = stmt
            .query_map([object_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(db_err)?
            .collect::<Result<_, _>>()
            .map_err(db_err)?;
        for (target_kind, target_id, pair_revision) in pairs {
            let next = pair_revision + 1;
            tx.execute(
                "UPDATE project_task_links SET mark = NULL, revision = ?4
                             WHERE task_id = ?1 AND target_kind = ?2 AND target_id = ?3",
                rusqlite::params![object_id, target_kind, target_id, next],
            )
            .map_err(db_err)?;
            change.emit(
                tx,
                &Pair {
                    kind: &target_kind,
                    id: &target_id,
                    revision: next,
                    mark: None,
                },
            )?;
        }
        Ok(())
    }
}

// A change owns one actor, timestamp and id across both sides of a transfer.
// Keep the single-edit write before id allocation, as in the original transaction.
pub(super) struct Pair<'a> {
    pub(super) kind: &'a str,
    pub(super) id: &'a str,
    pub(super) mark: Option<&'a str>,
    pub(super) revision: i64,
}

pub(super) fn edit(tx: &Connection, task_id: &str, actor: &str, pair: Pair<'_>) -> PortResult<()> {
    pair.save(tx, task_id)?;
    Change::new(tx, task_id, actor)?.emit(tx, &pair)
}

pub(super) fn transfer(
    tx: &Connection,
    task_id: &str,
    actor: &str,
    pairs: [Pair<'_>; 2],
) -> PortResult<()> {
    let change = Change::new(tx, task_id, actor)?;
    for pair in pairs {
        pair.save(tx, task_id)?;
        change.emit(tx, &pair)?;
    }
    Ok(())
}

impl Pair<'_> {
    fn save(&self, tx: &Connection, task_id: &str) -> PortResult<()> {
        let Self {
            kind,
            id: target_id,
            mark,
            revision,
        } = *self;
        tx.execute(
            "INSERT INTO project_task_links(task_id, target_kind, target_id, mark, revision)
             VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(task_id, target_kind, target_id)
             DO UPDATE SET mark = ?4, revision = ?5",
            rusqlite::params![task_id, kind, target_id, mark, revision],
        )
        .map_err(db_err)?;
        Ok(())
    }
}

struct Change<'a> {
    task_id: &'a str,
    actor: &'a str,
    change_id: String,
    at: String,
}

impl<'a> Change<'a> {
    fn new(tx: &Connection, task_id: &'a str, actor: &'a str) -> PortResult<Self> {
        Ok(Self {
            task_id,
            actor,
            change_id: store::next_id(tx, "chg").map_err(db_err)?,
            at: store::rfc3339(store::now_epoch()),
        })
    }

    fn emit(&self, db: &Connection, pair: &Pair<'_>) -> PortResult<()> {
        let Self {
            task_id,
            actor,
            change_id,
            at,
        } = self;
        let Pair {
            kind,
            id,
            revision,
            mark,
        } = *pair;
        let linked = mark.is_some();
        let event_id = store::next_id(db, "evt").map_err(db_err)?;
        let event = TaskLinkChanged {
            event_id: event_id.clone(),
            task_id: task_id.to_string(),
            target_kind: kind.to_string(),
            target_id: id.to_string(),
            revision,
            linked,
            mark: mark.map(str::to_string),
            change_id: change_id.to_string(),
            actor_id: actor.to_string(),
            at: at.to_string(),
        };
        db.execute(
            "INSERT INTO project_task_link_history(task_id, target_kind, target_id, revision, linked,
                    mark, actor_id, at, change_id, event_id)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                task_id,
                kind,
                id,
                revision,
                linked as i64,
                mark,
                actor,
                at,
                change_id,
                event_id
            ],
        )
        .map_err(db_err)?;
        db.execute(
            "INSERT INTO project_events(event_id, kind, object_id, revision, payload)
             VALUES(?1, 'TaskLinkChanged', ?2, ?3, ?4)",
            rusqlite::params![
                event_id,
                task_id,
                revision,
                serde_json::to_string(&event).map_err(db_err)?
            ],
        )
        .map_err(db_err)?;
        Ok(())
    }
}
