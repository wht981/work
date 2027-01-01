//! 按调用者已核对的候选集合和步骤范围读取同一快照。这里没有派发或占用端口。
use super::{
    check_id, check_revision, conflict, db_err, PortResult, ProjectDomain, TaskRow, PHASE_PENDING,
    PHASE_REVIEW,
};
use handoff::api::project::TaskDependency;
use std::collections::{hash_map::Entry, BTreeMap, BTreeSet, HashMap};

#[derive(Debug, PartialEq)]
pub struct BlockedTask {
    /// 仅在当前阶段不能接手时提供。已退回待接手的 review 仍可推进。
    pub blocking_phase: Option<String>,
    pub paused: bool,
    pub archived: bool,
    pub waiting: Vec<TaskDependency>,
}

#[derive(Debug, PartialEq)]
pub struct Readiness {
    pub graph_revision: i64,
    pub ready: Vec<String>,
    pub blocked: BTreeMap<String, BlockedTask>,
}

impl TaskRow {
    pub(super) fn can_take_over(&self) -> bool {
        self.task.phase == PHASE_PENDING || (self.task.phase == PHASE_REVIEW && self.returned)
    }
}

impl ProjectDomain<'_> {
    /// 复用档案内的任务事件水位。单边编辑、拆分、阶段变化和移除也使旧图失效。
    pub(super) fn graph_revision(&self) -> PortResult<i64> {
        self.db
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM project_events WHERE kind = 'TaskChanged'",
                [],
                |row| row.get(0),
            )
            .map_err(db_err)
    }

    pub(super) fn check_graph_revision(&self, expected: i64) -> PortResult<i64> {
        check_revision(expected, "graphRevision")?;
        if self.graph_revision()? != expected {
            return conflict("任务图修订已变化");
        }
        Ok(expected)
    }

    /// 只读候选。调用者按当前权限限定 task_ids，消费时仍须重查依据和执行许可。
    pub fn ready_tasks(&self, task_ids: &[String], scope: &str) -> PortResult<Readiness> {
        self.readiness_snapshot(task_ids, scope, None)
    }

    /// 在登记尝试前按选定的图重查。交付可独立换版，即使图号相同也不复用旧结果。
    /// 若调用方已有事务，任务与交付端口应使用同一连接，事务仍由调用方结束。
    pub fn ready_tasks_at(
        &self,
        task_ids: &[String],
        scope: &str,
        expected_graph_revision: i64,
    ) -> PortResult<Readiness> {
        self.readiness_snapshot(task_ids, scope, Some(expected_graph_revision))
    }

    fn readiness_snapshot(
        &self,
        task_ids: &[String],
        scope: &str,
        expected: Option<i64>,
    ) -> PortResult<Readiness> {
        let scope = check_id(scope, "scope")?;
        let ids = task_ids
            .iter()
            .map(|id| check_id(id, "taskId"))
            .collect::<PortResult<BTreeSet<_>>>()?;
        let tx = self
            .db
            .is_autocommit()
            .then(|| self.db.unchecked_transaction())
            .transpose()
            .map_err(db_err)?;
        let graph_revision = match expected {
            Some(revision) => self.check_graph_revision(revision)?,
            None => self.graph_revision()?,
        };
        let mut result = Readiness {
            graph_revision,
            ready: Vec::new(),
            blocked: BTreeMap::new(),
        };
        let mut met = HashMap::new();
        for id in ids {
            let row = Self::live_task(self.db, &id)?;
            let mut waiting = Vec::new();
            for dep in self
                .dependencies(&id)?
                .into_iter()
                .filter(|d| d.scope == scope)
            {
                let done = match met.entry(dep.prerequisite_id.clone()) {
                    Entry::Occupied(e) => *e.get(),
                    Entry::Vacant(e) => *e.insert(self.prerequisite_met(&dep.prerequisite_id)?),
                };
                if !done {
                    waiting.push(dep);
                }
            }
            let blocking_phase = (!row.can_take_over()).then_some(row.task.phase);
            if blocking_phase.is_none()
                && !row.task.paused
                && !row.task.archived
                && waiting.is_empty()
            {
                result.ready.push(id);
            } else {
                result.blocked.insert(
                    id,
                    BlockedTask {
                        blocking_phase,
                        paused: row.task.paused,
                        archived: row.task.archived,
                        waiting,
                    },
                );
            }
        }
        if let Some(tx) = tx {
            tx.commit().map_err(db_err)?;
        }
        Ok(result)
    }
}
