//! 项目与任务行的编解码。当前任务及删除标记统一从同一连接读取。
use super::{db_err, Failure, PortResult, ProjectDomain, ProjectRow, TaskRow};
use handoff::api::project::{Project, Task};
use rusqlite::{Connection, OptionalExtension};

impl ProjectDomain<'_> {
    pub(super) fn load_project(db: &Connection, id: &str) -> PortResult<Option<ProjectRow>> {
        let row = db
            .query_row(
                "SELECT name, revision, archived, removed FROM project_projects WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(db_err)?;
        Ok(row.map(|(name, revision, archived, removed)| ProjectRow {
            project: Project {
                id: id.to_string(),
                name,
                revision,
                archived: archived != 0,
            },
            removed: removed != 0,
        }))
    }

    pub(super) fn load_task(db: &Connection, id: &str) -> PortResult<Option<TaskRow>> {
        let row = db
            .query_row(
                "SELECT title, revision, phase, criteria, review_required, paused, archived,
                        returned, parent_id, delivery_id, delivery_revision, decision_id,
                        version, reason, removed
                 FROM project_tasks WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, i64>(7)?,
                        r.get::<_, Option<String>>(8)?,
                        r.get::<_, Option<String>>(9)?,
                        r.get::<_, Option<i64>>(10)?,
                        r.get::<_, Option<String>>(11)?,
                        r.get::<_, Option<String>>(12)?,
                        r.get::<_, Option<String>>(13)?,
                        r.get::<_, i64>(14)?,
                    ))
                },
            )
            .optional()
            .map_err(db_err)?;
        match row {
            None => Ok(None),
            Some((
                title,
                revision,
                phase,
                criteria,
                review_required,
                paused,
                archived,
                returned,
                parent_id,
                delivery_id,
                delivery_revision,
                decision_id,
                version,
                reason,
                removed,
            )) => {
                let mut stmt = db
                    .prepare("SELECT goal_id FROM project_task_goals WHERE task_id = ?1 ORDER BY goal_id")
                    .map_err(db_err)?;
                let goal_ids: Vec<String> = stmt
                    .query_map([id], |r| r.get(0))
                    .map_err(db_err)?
                    .collect::<Result<_, _>>()
                    .map_err(db_err)?;
                Ok(Some(TaskRow {
                    task: Task {
                        id: id.to_string(),
                        title,
                        revision,
                        phase,
                        criteria,
                        review_required: review_required != 0,
                        paused: paused != 0,
                        archived: archived != 0,
                        parent_id,
                        goal_ids,
                        delivery_id,
                        decision_id,
                        version,
                        reason,
                    },
                    returned: returned != 0,
                    delivery_revision,
                    removed: removed != 0,
                }))
            }
        }
    }

    pub(super) fn live_project(db: &Connection, id: &str) -> PortResult<Project> {
        match Self::load_project(db, id)? {
            Some(row) if !row.removed => Ok(row.project),
            _ => Err(Failure::Denied),
        }
    }

    pub(super) fn live_task(db: &Connection, id: &str) -> PortResult<TaskRow> {
        match Self::load_task(db, id)? {
            Some(row) if !row.removed => Ok(row),
            _ => Err(Failure::Denied),
        }
    }

    pub(super) fn bump_project(db: &Connection, id: &str, revision: i64) -> PortResult<()> {
        db.execute(
            "UPDATE project_projects SET revision = ?2 WHERE id = ?1",
            rusqlite::params![id, revision],
        )
        .map_err(db_err)?;
        Ok(())
    }

    pub(super) fn save_task(db: &Connection, row: &TaskRow) -> PortResult<()> {
        let t = &row.task;
        db.execute(
            "UPDATE project_tasks SET title=?2, revision=?3, phase=?4, criteria=?5, review_required=?6,
                    paused=?7, archived=?8, returned=?9, parent_id=?10, delivery_id=?11,
                    delivery_revision=?12, decision_id=?13, version=?14, reason=?15
             WHERE id=?1",
            rusqlite::params![
                t.id,
                t.title,
                t.revision,
                t.phase,
                t.criteria,
                t.review_required as i64,
                t.paused as i64,
                t.archived as i64,
                row.returned as i64,
                t.parent_id,
                t.delivery_id,
                row.delivery_revision,
                t.decision_id,
                t.version,
                t.reason,
            ],
        )
        .map_err(db_err)?;
        Ok(())
    }
}
