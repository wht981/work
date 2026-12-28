//! 领域内的手工拆分与前置增量。沿用原任务、图和请求台账，无独立计划表。
use super::{
    check_id, check_revision, conflict, db_err, invalid, Failure, PortResult, ProjectDomain,
};
use handoff::api::project::CreateTask;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// 草案的 request_id 是本批内稳定键，存量任务按显式列入的 Task.id 引用。
/// 输入不能指定新任务的真实身份或阶段。
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskPlan {
    request_id: String,
    expected_graph_revision: i64,
    pub drafts: Vec<CreateTask>,
    pub existing: Vec<String>,
    edges: Vec<Edge>,
}

#[derive(Clone, Serialize)]
struct Edge {
    prerequisite: String,
    successor: String,
    scope: String,
    condition: String,
}

impl TaskPlan {
    /// 边的方向为前置到后继。作用范围不同的前置分别保留。
    pub fn require(&mut self, prerequisite: &str, successor: &str, scope: &str, condition: &str) {
        self.edges.push(Edge {
            prerequisite: prerequisite.into(),
            successor: successor.into(),
            scope: scope.into(),
            condition: condition.into(),
        });
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanReceipt {
    pub graph_revision: i64,
    pub task_ids: BTreeMap<String, String>,
}

#[derive(Serialize)]
struct Confirmed<'a> {
    #[serde(flatten)]
    plan: &'a TaskPlan,
    confirmed_ref: &'a str,
}

impl ProjectDomain<'_> {
    /// 只构造域内草案，不从客户端反序列化确认或权限。
    pub fn task_plan(request_id: &str, expected_graph_revision: i64) -> TaskPlan {
        TaskPlan {
            request_id: request_id.into(),
            expected_graph_revision,
            drafts: Vec::new(),
            existing: Vec::new(),
            edges: Vec::new(),
        }
    }

    /// 预检不登记请求、不分配 ID。提交仍按同一规则在写事务内重查。
    pub fn validate_plan(&self, plan: &TaskPlan) -> PortResult<()> {
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        self.prepare_plan(&tx, plan)?;
        tx.commit().map_err(db_err)
    }

    /// actor 和确认引用由可信宿主按整份草案核对。同号重放返回原回执，
    /// 不返回可直接消费的就绪列表，当前依据另经 ready_tasks 重读。
    pub fn apply_plan(
        &self,
        actor: &str,
        confirmed_ref: &str,
        plan: &TaskPlan,
    ) -> PortResult<PlanReceipt> {
        check_id(actor, "actor")?;
        if confirmed_ref.trim().is_empty() {
            return Err(Failure::Basis("缺本人确认依据".into()));
        }
        self.write(
            actor,
            "ApplyTaskPlan",
            &Confirmed {
                plan,
                confirmed_ref,
            },
            |tx| {
                let checked = self.prepare_plan(tx, plan)?;
                let mut ids = BTreeMap::new();
                for id in checked.existing {
                    ids.insert(id.clone(), id);
                }
                for draft in &checked.drafts {
                    let task = Self::insert_task(tx, draft)?;
                    ids.insert(draft.request_id.clone(), task.id);
                }
                for edge in checked.edges {
                    let row = Self::live_task(tx, &ids[&edge.successor])?;
                    Self::save_dependency(
                        tx,
                        row,
                        &ids[&edge.prerequisite],
                        &edge.scope,
                        Some(&edge.condition),
                    )?;
                }
                Ok(PlanReceipt {
                    graph_revision: self.graph_revision()?,
                    task_ids: ids,
                })
            },
        )
    }

    fn prepare_plan(&self, tx: &Connection, plan: &TaskPlan) -> PortResult<TaskPlan> {
        check_id(&plan.request_id, "requestId")?;
        check_revision(plan.expected_graph_revision, "graphRevision")?;
        if plan.expected_graph_revision != self.graph_revision()? {
            return conflict("任务图修订已变化");
        }
        if plan.drafts.is_empty() && plan.edges.is_empty() {
            return invalid("缺任务或前置");
        }
        let mut checked = Self::task_plan(&plan.request_id, plan.expected_graph_revision);
        let mut nodes = HashMap::new();
        for item in &plan.existing {
            let id = check_id(item, "taskId")?;
            Self::live_task(tx, &id)?;
            if nodes.insert(id.clone(), id.clone()).is_some() {
                return invalid("重复任务键");
            }
            checked.existing.push(id);
        }
        for item in &plan.drafts {
            let mut draft = Self::prepare_task(item)?;
            draft.request_id = check_id(&draft.request_id, "draftKey")?;
            Self::check_task_references(tx, &draft)?;
            // 临时节点与核心分配的 task-N 不重叠，即使草案键恰为另一个任务 ID。
            let temporary = format!("draft:{}", draft.request_id);
            if nodes.insert(draft.request_id.clone(), temporary).is_some() {
                return invalid("重复任务键");
            }
            checked.drafts.push(draft);
        }
        checked.edges = self.check_plan_edges(tx, &nodes, &plan.edges)?;
        Ok(checked)
    }

    fn check_plan_edges(
        &self,
        tx: &Connection,
        nodes: &HashMap<String, String>,
        edges: &[Edge],
    ) -> PortResult<Vec<Edge>> {
        let mut seen = HashSet::new();
        let mut proposed: HashMap<String, Vec<String>> = HashMap::new();
        let mut checked = Vec::new();
        for edge in edges {
            let before = check_id(&edge.prerequisite, "prerequisite")?;
            let after = check_id(&edge.successor, "successor")?;
            let (Some(pre), Some(task)) = (nodes.get(&before), nodes.get(&after)) else {
                return Err(Failure::TargetMissing("前置两端须在任务列表中".into()));
            };
            let scope = check_id(&edge.scope, "scope")?;
            let condition = check_id(&edge.condition, "condition")?;
            if !seen.insert((pre, task, scope.clone())) {
                return invalid("同一范围重复前置");
            }
            if self
                .dependencies(task)?
                .iter()
                .any(|d| &d.prerequisite_id == pre && d.scope == scope && d.condition != condition)
            {
                return conflict("已有不同前置条件，请核对后显式解除");
            }
            Self::check_cycle(tx, task, pre, &proposed)?;
            proposed.entry(task.clone()).or_default().push(pre.clone());
            checked.push(Edge {
                prerequisite: before,
                successor: after,
                scope,
                condition,
            });
        }
        Ok(checked)
    }
}
