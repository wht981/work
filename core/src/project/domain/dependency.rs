//! 前置条件的唯一解释处。两端修订、成环判定、等待投影和移除共用此图。
use super::{
    check_id, check_revision, conflict, db_err, invalid, store, Failure, PortResult, ProjectDomain,
    Waiting, PHASE_COMPLETED,
};
use handoff::api::project::{SetTaskDependency, Task, TaskDependency};
use rusqlite::{Connection, OptionalExtension};

impl ProjectDomain<'_> {
    pub(super) fn dependents(&self, id: &str) -> PortResult<Vec<String>> {
        let mut stmt = self
            .db
            .prepare(
                "SELECT task_id FROM project_task_dependencies
                         WHERE prerequisite_id = ?1 AND linked = 1 ORDER BY task_id",
            )
            .map_err(db_err)?;
        let dependents: Vec<String> = stmt
            .query_map([id], |r| r.get(0))
            .map_err(db_err)?
            .collect::<Result<_, _>>()
            .map_err(db_err)?;
        Ok(dependents)
    }

    pub(super) fn dependencies_for(
        &self,
        id: &str,
    ) -> PortResult<(Vec<TaskDependency>, Vec<Waiting>)> {
        let mut stmt = self
            .db
            .prepare(
                "SELECT prerequisite_id, scope, condition, revision FROM project_task_dependencies
                 WHERE task_id = ?1 AND linked = 1 ORDER BY prerequisite_id, scope",
            )
            .map_err(db_err)?;
        let dependencies: Vec<TaskDependency> = stmt
            .query_map([id], |r| {
                Ok(TaskDependency {
                    task_id: id.to_string(),
                    prerequisite_id: r.get(0)?,
                    scope: r.get(1)?,
                    condition: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    revision: r.get(3)?,
                })
            })
            .map_err(db_err)?
            .collect::<Result<_, _>>()
            .map_err(db_err)?;
        let mut waiting = Vec::new();
        for dep in &dependencies {
            let prereq = Self::load_task(&self.db, &dep.prerequisite_id)?;
            let done = prereq
                .as_ref()
                .map(|p| p.task.phase == PHASE_COMPLETED)
                .unwrap_or(false);
            if !done {
                waiting.push(Waiting {
                    task_id: id.to_string(),
                    scope: dep.scope.clone(),
                    prerequisite_id: dep.prerequisite_id.to_string(),
                });
            }
        }
        Ok((dependencies, waiting))
    }

    pub(super) fn clear_dependencies(tx: &Connection, object_id: &str) -> PortResult<()> {
        tx.execute(
            "DELETE FROM project_task_dependencies WHERE task_id = ?1",
            [object_id],
        )
        .map_err(db_err)?;
        Ok(())
    }

    pub fn set_task_dependency(&self, actor: &str, req: &SetTaskDependency) -> PortResult<Task> {
        let task_id = check_id(&req.task_id, "taskId")?;
        let prerequisite_id = check_id(&req.prerequisite_id, "prerequisiteId")?;
        let scope = check_id(&req.scope, "scope")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        check_revision(req.prerequisite_revision, "prerequisiteRevision")?;
        if task_id == prerequisite_id {
            return Err(Failure::Cycle("自我依赖".to_string()));
        }
        if req.linked {
            match req.condition.as_deref() {
                Some(condition) if store::non_empty(condition) => {}
                _ => return invalid("新增前置需要 condition"),
            }
        } else if req.condition.is_some() {
            return invalid("解除前置必须省略 condition");
        }
        self.write(actor, "SetTaskDependency", req, |tx| {
            let task = Self::live_task(tx, &task_id)?;
            if task.task.revision != req.expected_revision {
                return conflict("任务修订已变化");
            }
            let prerequisite = Self::live_task(tx, &prerequisite_id)?;
            if prerequisite.task.revision != req.prerequisite_revision {
                return conflict("前置修订已变化");
            }
            let current: Option<(i64, Option<String>, i64)> = tx
                .query_row(
                    "SELECT linked, condition, revision FROM project_task_dependencies
                     WHERE task_id = ?1 AND prerequisite_id = ?2 AND scope = ?3",
                    rusqlite::params![task_id, prerequisite_id, scope],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(db_err)?;
            let linked_now = current.as_ref().map(|(l, _, _)| *l != 0).unwrap_or(false);
            if linked_now == req.linked {
                return Ok(task.task);
            }
            if req.linked {
                // 单写事务检查整张前置图（含不可见路径）：新边
                // task→prerequisite 若使 prerequisite 可达 task 即成环。
                let mut stack = vec![prerequisite_id.clone()];
                let mut seen = std::collections::HashSet::new();
                while let Some(node) = stack.pop() {
                    if node == task_id {
                        return Err(Failure::Cycle("前置成环".to_string()));
                    }
                    if seen.insert(node.clone()) {
                        let mut stmt = tx
                            .prepare(
                                "SELECT prerequisite_id FROM project_task_dependencies
                                 WHERE task_id = ?1 AND linked = 1",
                            )
                            .map_err(db_err)?;
                        let next: Vec<String> = stmt
                            .query_map([&node], |r| r.get(0))
                            .map_err(db_err)?
                            .collect::<Result<_, _>>()
                            .map_err(db_err)?;
                        stack.extend(next);
                    }
                }
            }
            let revision = task.task.revision + 1;
            tx.execute(
                "INSERT INTO project_task_dependencies(task_id, prerequisite_id, scope, linked, condition, revision)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(task_id, prerequisite_id, scope)
                 DO UPDATE SET linked = ?4, condition = ?5, revision = ?6",
                rusqlite::params![
                    task_id,
                    prerequisite_id,
                    scope,
                    req.linked as i64,
                    if req.linked {
                        req.condition.clone()
                    } else {
                        None
                    },
                    revision
                ],
            )
            .map_err(db_err)?;
            let mut next = Self::load_task(tx, &task_id)?.expect("dependency task");
            next.task.revision = revision;
            Self::save_task(tx, &next)?;
            Self::emit_task(tx, &task_id, revision, "dependency")?;
            Ok(next.task)
        })
    }
}
