//! 前置条件的唯一解释处。两端修订、成环判定、等待投影和移除共用此图。
use super::{
    check_id, check_revision, conflict, db_err, invalid, store, Failure, PortResult, ProjectDomain,
    Waiting, PHASE_COMPLETED,
};
use handoff::api::project::{SetTaskDependency, Task, TaskDependency};
use rusqlite::{Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};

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

    pub(super) fn dependencies(&self, id: &str) -> PortResult<Vec<TaskDependency>> {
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
        Ok(dependencies)
    }

    /// 交付可能在任务完成后失效。依据缺失只阻塞对应范围，保留原阶段。
    pub(super) fn prerequisite_met(&self, id: &str) -> PortResult<bool> {
        let Some(row) = Self::load_task(self.db, id)? else {
            return Ok(false);
        };
        Ok(!row.removed
            && row.task.phase == PHASE_COMPLETED
            && self.verify_recorded_completion(&row).is_ok())
    }

    pub(super) fn dependencies_for(
        &self,
        id: &str,
    ) -> PortResult<(Vec<TaskDependency>, Vec<Waiting>)> {
        let dependencies = self.dependencies(id)?;
        let mut waiting = Vec::new();
        for dep in &dependencies {
            if !self.prerequisite_met(&dep.prerequisite_id)? {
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
            if let Some(condition) = &req.condition {
                Self::check_dependency(
                    tx,
                    &task_id,
                    &prerequisite_id,
                    &scope,
                    condition,
                    &HashMap::new(),
                )?;
            }
            Self::save_dependency(tx, task, &prerequisite_id, &scope, req.condition.as_deref())
        })
    }

    /// 单边与整批都只允许增加前置，不能静默忽略同一范围的条件变化。
    pub(super) fn check_dependency(
        tx: &Connection,
        task_id: &str,
        prerequisite_id: &str,
        scope: &str,
        condition: &str,
        proposed: &HashMap<String, Vec<String>>,
    ) -> PortResult<()> {
        let current: Option<String> = tx
            .query_row(
                "SELECT condition FROM project_task_dependencies
                 WHERE task_id = ?1 AND prerequisite_id = ?2 AND scope = ?3 AND linked = 1",
                [task_id, prerequisite_id, scope],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if current.is_some_and(|value| value.trim() != condition.trim()) {
            return conflict("已有不同前置条件，请核对后显式解除");
        }
        Self::check_cycle(tx, task_id, prerequisite_id, proposed)
    }

    /// 逆向检查新边。先前尚未写入的草案边与所有范围的存量边一起遍历。
    /// 不对外返回路径，避免暴露调用者不可见的节点。
    fn check_cycle(
        tx: &Connection,
        task_id: &str,
        prerequisite_id: &str,
        proposed: &HashMap<String, Vec<String>>,
    ) -> PortResult<()> {
        let mut stmt = tx
            .prepare(
                "SELECT prerequisite_id FROM project_task_dependencies
                 WHERE task_id = ?1 AND linked = 1",
            )
            .map_err(db_err)?;
        let mut stack = vec![prerequisite_id.to_owned()];
        let mut seen = HashSet::new();
        while let Some(node) = stack.pop() {
            if node == task_id {
                return Err(Failure::Cycle("前置成环".to_string()));
            }
            if !seen.insert(node.clone()) {
                continue;
            }
            if let Some(extra) = proposed.get(&node) {
                stack.extend(extra.iter().cloned());
            }
            let next = stmt
                .query_map([&node], |r| r.get::<_, String>(0))
                .map_err(db_err)?;
            for id in next {
                stack.push(id.map_err(db_err)?);
            }
        }
        Ok(())
    }

    /// 只在同一事务内通过两端或整图修订、成环检查后写入。
    pub(super) fn save_dependency(
        tx: &Connection,
        mut row: super::TaskRow,
        prerequisite_id: &str,
        scope: &str,
        condition: Option<&str>,
    ) -> PortResult<Task> {
        let task_id = &row.task.id;
        let current: Option<bool> = tx
            .query_row(
                "SELECT linked FROM project_task_dependencies
                 WHERE task_id = ?1 AND prerequisite_id = ?2 AND scope = ?3",
                rusqlite::params![task_id, prerequisite_id, scope],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        let linked = condition.is_some();
        if current.unwrap_or(false) == linked {
            return Ok(row.task);
        }
        row.task.revision += 1;
        let revision = row.task.revision;
        tx.execute(
            "INSERT INTO project_task_dependencies(task_id, prerequisite_id, scope, linked, condition, revision)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(task_id, prerequisite_id, scope)
             DO UPDATE SET linked = ?4, condition = ?5, revision = ?6",
            rusqlite::params![task_id, prerequisite_id, scope, linked, condition, revision],
        )
        .map_err(db_err)?;
        Self::save_task(tx, &row)?;
        Self::emit_task(tx, task_id, revision, "dependency")?;
        Ok(row.task)
    }
}
