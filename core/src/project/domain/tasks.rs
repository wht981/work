//! 目标、任务树与任务读取。等待条件由前置图推导。
use super::{
    check_id, check_revision, conflict, db_err, invalid, store, Failure, PortResult, ProjectDomain,
    TaskRow, TaskView, PHASE_PENDING,
};
use handoff::api::project::{CreateGoal, CreateTask, Goal, ReadTask, Task};
use rusqlite::{Connection, OptionalExtension};

impl ProjectDomain<'_> {
    fn task_view(&self, row: TaskRow) -> PortResult<TaskView> {
        let id = &row.task.id;
        let mut stmt = self
            .db
            .prepare(
                "SELECT id FROM project_tasks WHERE parent_id = ?1 AND removed = 0 ORDER BY id",
            )
            .map_err(db_err)?;
        let children: Vec<String> = stmt
            .query_map([id], |r| r.get(0))
            .map_err(db_err)?
            .collect::<Result<_, _>>()
            .map_err(db_err)?;
        let (dependencies, waiting) = self.dependencies_for(id)?;
        Ok(TaskView {
            task: row.task,
            children,
            dependencies,
            waiting,
        })
    }

    pub fn read_task(&self, req: &ReadTask) -> PortResult<Vec<TaskView>> {
        let task_id = req
            .task_id
            .as_deref()
            .map(|s| store::trim_owned(s))
            .filter(|s| !s.is_empty());
        let goal_id = req
            .goal_id
            .as_deref()
            .map(|s| store::trim_owned(s))
            .filter(|s| !s.is_empty());
        if let Some(id) = &task_id {
            let row = Self::live_task(&self.db, id)?;
            if let Some(goal) = &goal_id {
                if !row.task.goal_ids.contains(goal) {
                    return Ok(vec![]);
                }
            }
            if row.task.archived && !req.include_archived {
                return Ok(vec![]);
            }
            return Ok(vec![self.task_view(row)?]);
        }
        let mut sql = "SELECT id FROM project_tasks WHERE removed = 0".to_string();
        let mut params: Vec<String> = Vec::new();
        if let Some(goal) = &goal_id {
            params.push(goal.clone());
            sql.push_str(&format!(
                " AND id IN (SELECT task_id FROM project_task_goals WHERE goal_id = ?{})",
                params.len()
            ));
        }
        if !req.include_archived {
            sql.push_str(" AND archived = 0");
        }
        sql.push_str(" ORDER BY id");
        let mut stmt = self.db.prepare(&sql).map_err(db_err)?;
        let ids: Vec<String> = stmt
            .query_map(rusqlite::params_from_iter(params.iter()), |r| r.get(0))
            .map_err(db_err)?
            .collect::<Result<_, _>>()
            .map_err(db_err)?;
        ids.into_iter()
            .map(|id| {
                let row = Self::load_task(&self.db, &id)?.expect("listed task");
                self.task_view(row)
            })
            .collect()
    }

    pub fn create_goal(&self, actor: &str, req: &CreateGoal) -> PortResult<Goal> {
        let outcome = check_id(&req.outcome, "outcome")?;
        self.write(actor, "CreateGoal", req, |tx| {
            let id = store::next_id(tx, "goal").map_err(db_err)?;
            tx.execute(
                "INSERT INTO project_goals(id, outcome, revision) VALUES(?1, ?2, 1)",
                rusqlite::params![id, outcome],
            )
            .map_err(db_err)?;
            Self::emit(
                tx,
                "GoalCreated",
                &id,
                1,
                &handoff::api::project::GoalCreated {
                    event_id: String::new(),
                    goal_id: id.clone(),
                    revision: 1,
                },
            )?;
            Ok(Goal {
                id,
                outcome,
                revision: 1,
            })
        })
    }

    pub fn create_task(&self, actor: &str, req: &CreateTask) -> PortResult<Task> {
        let draft = Self::prepare_task(req)?;
        self.write(actor, "CreateTask", req, |tx| {
            Self::check_task_references(tx, &draft)?;
            Self::insert_task(tx, &draft)
        })
    }

    pub(super) fn prepare_task(req: &CreateTask) -> PortResult<CreateTask> {
        let title = check_id(&req.title, "title")?;
        let criteria = check_id(&req.criteria, "criteria")?;
        if req.parent_id.is_some() != req.parent_revision.is_some() {
            return invalid("parentId 与 parentRevision 须成对传");
        }
        if let Some(revision) = req.parent_revision {
            check_revision(revision, "parentRevision")?;
        }
        let mut goal_ids: Vec<String> = Vec::new();
        for goal in &req.goal_ids {
            let goal = check_id(goal, "goalIds")?;
            if !goal_ids.contains(&goal) {
                goal_ids.push(goal);
            }
        }
        let parent_id = req
            .parent_id
            .as_deref()
            .map(|s| check_id(s, "parentId"))
            .transpose()?;
        Ok(CreateTask {
            title,
            criteria,
            goal_ids,
            parent_id,
            ..req.clone()
        })
    }

    pub(super) fn check_task_references(tx: &Connection, draft: &CreateTask) -> PortResult<()> {
        for goal in &draft.goal_ids {
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT revision FROM project_goals WHERE id = ?1",
                    [goal],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err)?;
            if exists.is_none() {
                return Err(Failure::TargetMissing(format!("目标 {goal} 不存在")));
            }
        }
        if let Some(parent_id) = &draft.parent_id {
            let parent = Self::live_task(tx, parent_id)?;
            if parent.task.revision != draft.parent_revision.unwrap_or_default() {
                return conflict("父项修订已变化");
            }
        }
        Ok(())
    }

    /// 所有草案先按同一初始父项修订核对，再逐项推进树修订。
    pub(super) fn insert_task(tx: &Connection, draft: &CreateTask) -> PortResult<Task> {
        let id = store::next_id(tx, "task").map_err(db_err)?;
        tx.execute(
            "INSERT INTO project_tasks(id, title, revision, phase, criteria, review_required,
                    paused, archived, returned, parent_id)
             VALUES(?1, ?2, 1, ?3, ?4, ?5, 0, 0, 0, ?6)",
            rusqlite::params![
                id,
                draft.title,
                PHASE_PENDING,
                draft.criteria,
                draft.review_required as i64,
                draft.parent_id
            ],
        )
        .map_err(db_err)?;
        for goal in &draft.goal_ids {
            tx.execute(
                "INSERT INTO project_task_goals(task_id, goal_id) VALUES(?1, ?2)",
                rusqlite::params![id, goal],
            )
            .map_err(db_err)?;
        }
        if let Some(parent_id) = &draft.parent_id {
            let revision = Self::live_task(tx, parent_id)?.task.revision + 1;
            // 拆分：同事务核实父项并更新其树修订。
            tx.execute(
                "UPDATE project_tasks SET revision = ?2 WHERE id = ?1",
                rusqlite::params![parent_id, revision],
            )
            .map_err(db_err)?;
            Self::emit_task(tx, parent_id, revision, "split")?;
        }
        Self::emit_task(tx, &id, 1, "create")?;
        let row = Self::load_task(tx, &id)?.expect("created task");
        Ok(row.task)
    }
}
