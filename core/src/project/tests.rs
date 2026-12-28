//! 单元测试：合成端口替身，覆盖 contract.json 全部 14 个动作的正反路径。
//! 不使用真实档案、外部服务或跨域代码。
mod dependency;
mod errors;
mod guards;
mod links;
mod plan;
mod project_links;
mod projects;
mod readiness;
mod removal;
mod tasks;
mod transfer;
mod transition;
use super::{
    init, AcceptanceFact, AcceptanceQuery, DecisionFact, DeliveryEvidencePort, DeliveryFact,
    DeliveryQuery, EndpointAccessPort, Failure, PortOutcome, PortResult, ProjectDomain, ReturnFact,
    ReturnQuery, TargetCatalogPort, TargetFact,
};
use handoff::api::project::{
    ChangeTask, CreateGoal, CreateProject, CreateTask, Goal, Project, ReadTaskLinks, SetTaskLink,
    Task,
};
use rusqlite::Connection;
use std::collections::{HashMap, HashSet};

const ACTOR: &str = "tester";

// ---- 端口替身 ----------------------------------------------------------

#[derive(Default)]
struct MockAccess {
    hidden: HashSet<(String, String)>,
}
impl EndpointAccessPort for MockAccess {
    fn visible(&self, kind: &str, id: &str) -> bool {
        !self.hidden.contains(&(kind.to_string(), id.to_string()))
    }
    fn writable(&self, kind: &str, id: &str) -> bool {
        !self.hidden.contains(&(kind.to_string(), id.to_string()))
    }
}

#[derive(Default)]
struct MockCatalog {
    map: HashMap<(String, String), (i64, String)>,
}
impl MockCatalog {
    fn with(mut self, kind: &str, id: &str, revision: i64, state: &str) -> Self {
        self.map.insert(
            (kind.to_string(), id.to_string()),
            (revision, state.to_string()),
        );
        self
    }
}
impl TargetCatalogPort for MockCatalog {
    fn target(&self, kind: &str, id: &str) -> Option<TargetFact> {
        self.map
            .get(&(kind.to_string(), id.to_string()))
            .map(|(revision, state)| TargetFact {
                revision: *revision,
                state: state.clone(),
            })
    }
}

#[allow(dead_code)]
enum PortFail {
    Unsupported,
    Unavailable,
    Rejected,
}

#[derive(Default)]
struct MockDelivery {
    /// delivery_id → (revision, version, task_ids, criteria)
    deliveries: HashMap<String, (i64, String, Vec<String>, String)>,
    /// (delivery_id, task_id, version) 全部必需判断已有效验收
    accepted: HashSet<(String, String, String)>,
    /// 已生效退回决定的 decision_id
    returned: HashSet<String>,
    fail: Option<PortFail>,
}
impl MockDelivery {
    fn with_delivery(
        mut self,
        id: &str,
        revision: i64,
        version: &str,
        task_ids: &[&str],
        criteria: &str,
    ) -> Self {
        self.deliveries.insert(
            id.to_string(),
            (
                revision,
                version.to_string(),
                task_ids.iter().map(|s| s.to_string()).collect(),
                criteria.to_string(),
            ),
        );
        self
    }
    fn accept(mut self, delivery: &str, task: &str, version: &str) -> Self {
        self.accepted
            .insert((delivery.to_string(), task.to_string(), version.to_string()));
        self
    }
}
impl DeliveryEvidencePort for MockDelivery {
    fn check_delivery(&self, query: &DeliveryQuery) -> PortOutcome<DeliveryFact> {
        match self.fail {
            Some(PortFail::Unsupported) => return PortOutcome::Unsupported,
            Some(PortFail::Unavailable) => return PortOutcome::Unavailable,
            Some(PortFail::Rejected) => return PortOutcome::Rejected("核对失败".to_string()),
            None => {}
        }
        match self.deliveries.get(&query.delivery_id) {
            Some((revision, version, task_ids, criteria)) => PortOutcome::Verified(DeliveryFact {
                revision: *revision,
                version: version.clone(),
                task_ids: task_ids.clone(),
                criteria: criteria.clone(),
            }),
            None => PortOutcome::Rejected(format!("未知交付 {}", query.delivery_id)),
        }
    }
    fn check_acceptance(&self, query: &AcceptanceQuery) -> PortOutcome<AcceptanceFact> {
        match self.fail {
            Some(PortFail::Unsupported) => return PortOutcome::Unsupported,
            Some(PortFail::Unavailable) => return PortOutcome::Unavailable,
            Some(PortFail::Rejected) => return PortOutcome::Rejected("核对失败".to_string()),
            None => {}
        }
        let Some((revision, _, _, _)) = self.deliveries.get(&query.delivery_id) else {
            return PortOutcome::Rejected(format!("未知交付 {}", query.delivery_id));
        };
        let key = (
            query.delivery_id.clone(),
            query.task_id.clone(),
            query.version.clone(),
        );
        let decisions = if self.accepted.contains(&key) {
            vec![DecisionFact {
                point_id: "point-1".to_string(),
                point_revision: 1,
                decision_id: "decision-1".to_string(),
                decision_revision: 1,
                criterion: query.criteria.clone(),
                accepted: true,
            }]
        } else {
            vec![]
        };
        PortOutcome::Verified(AcceptanceFact {
            delivery_revision: *revision,
            decisions,
        })
    }
    fn check_return(&self, query: &ReturnQuery) -> PortOutcome<ReturnFact> {
        match self.fail {
            Some(PortFail::Unsupported) => return PortOutcome::Unsupported,
            Some(PortFail::Unavailable) => return PortOutcome::Unavailable,
            Some(PortFail::Rejected) => return PortOutcome::Rejected("核对失败".to_string()),
            None => {}
        }
        if self.returned.contains(&query.decision_id) {
            PortOutcome::Verified(ReturnFact {
                decision_revision: 1,
                point_id: "point-1".to_string(),
                returned: true,
            })
        } else {
            PortOutcome::Rejected(format!("无效退回决定 {}", query.decision_id))
        }
    }
}

// ---- 工具 ---------------------------------------------------------------

struct Rig {
    db: Connection,
    access: MockAccess,
    catalog: MockCatalog,
    delivery: MockDelivery,
}

impl Rig {
    fn new() -> Self {
        let db = Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        Rig {
            db,
            access: MockAccess::default(),
            catalog: MockCatalog::default(),
            delivery: MockDelivery::default(),
        }
    }
    fn domain(&self) -> ProjectDomain<'_> {
        ProjectDomain::new(&self.db, &self.access, &self.catalog, &self.delivery)
    }
    fn create_project(&self, request: &str, name: &str) -> Project {
        self.domain()
            .create_project(
                ACTOR,
                &CreateProject {
                    request_id: request.to_string(),
                    name: name.to_string(),
                    source_id: None,
                    source_revision: None,
                },
            )
            .unwrap()
    }
    fn create_goal(&self, request: &str, outcome: &str) -> Goal {
        self.domain()
            .create_goal(
                ACTOR,
                &CreateGoal {
                    request_id: request.to_string(),
                    outcome: outcome.to_string(),
                },
            )
            .unwrap()
    }
    fn create_task(&self, request: &str, title: &str, review_required: bool) -> Task {
        self.domain()
            .create_task(
                ACTOR,
                &CreateTask {
                    request_id: request.to_string(),
                    title: title.to_string(),
                    criteria: "交还条件".to_string(),
                    review_required,
                    goal_ids: vec![],
                    parent_id: None,
                    parent_revision: None,
                },
            )
            .unwrap()
    }
    fn change(&self, request: &str, task: &Task, intent: &str) -> PortResult<Task> {
        self.domain().change_task(
            ACTOR,
            &ChangeTask {
                request_id: request.to_string(),
                task_id: task.id.clone(),
                expected_revision: task.revision,
                intent: intent.to_string(),
                reason: None,
                basis_id: None,
                version: None,
                basis_revision: None,
            },
        )
    }
    fn start(&self, request: &str, task: &Task) -> PortResult<Task> {
        let mut req = ChangeTask {
            request_id: request.to_string(),
            task_id: task.id.clone(),
            expected_revision: task.revision,
            intent: "start".to_string(),
            reason: None,
            basis_id: None,
            version: None,
            basis_revision: None,
        };
        req.basis_id = Some("basis-1".to_string());
        req.basis_revision = Some(1);
        self.domain().change_task(ACTOR, &req)
    }
    fn submit(
        &self,
        request: &str,
        task: &Task,
        delivery: &str,
        version: &str,
    ) -> PortResult<Task> {
        self.domain().change_task(
            ACTOR,
            &ChangeTask {
                request_id: request.to_string(),
                task_id: task.id.clone(),
                expected_revision: task.revision,
                intent: "submit".to_string(),
                reason: None,
                basis_id: Some(delivery.to_string()),
                version: Some(version.to_string()),
                basis_revision: Some(1),
            },
        )
    }
    fn set_link(
        &self,
        request: &str,
        task: &str,
        kind: &str,
        id: &str,
        expected: i64,
        linked: bool,
        mark: Option<&str>,
    ) -> PortResult<i64> {
        self.domain().set_task_link(
            ACTOR,
            &SetTaskLink {
                request_id: request.to_string(),
                task_id: task.to_string(),
                target_kind: kind.to_string(),
                target_id: id.to_string(),
                expected_revision: expected,
                linked,
                mark: mark.map(str::to_string),
            },
        )
    }
    fn link_marks(&self, task: &str) -> Vec<(String, String, String, i64)> {
        self.domain()
            .read_task_links(&ReadTaskLinks {
                task_id: Some(task.to_string()),
                target_kind: None,
                target_id: None,
                mark: None,
                history: false,
            })
            .unwrap()
            .links
            .into_iter()
            .map(|l| (l.target_kind, l.target_id, l.mark, l.revision))
            .collect()
    }
    /// 全表转储，用于回滚/零写入探针逐字节比较。
    fn dump(&self) -> String {
        let mut out = String::new();
        for table in [
            "project_meta",
            "project_requests",
            "project_projects",
            "project_links",
            "project_goals",
            "project_tasks",
            "project_task_goals",
            "project_task_dependencies",
            "project_task_links",
            "project_task_link_history",
            "project_events",
            "project_previews",
        ] {
            let mut stmt = self
                .db
                .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
                .unwrap();
            let width = stmt.column_count();
            let rows = stmt
                .query_map([], |r| {
                    let mut values = Vec::new();
                    for i in 0..width {
                        let value: rusqlite::types::Value = r.get(i)?;
                        values.push(format!("{value:?}"));
                    }
                    Ok(values.join("|"))
                })
                .unwrap();
            out.push_str(table);
            out.push('\n');
            for row in rows {
                out.push_str(&row.unwrap());
                out.push('\n');
            }
        }
        out
    }
}

fn expect_failure<T>(result: PortResult<T>, candidate: &str) -> Failure {
    let failure = result.err().expect("应当失败");
    assert_eq!(
        failure.candidate(),
        candidate,
        "期望候选名 {candidate}，实际 {failure:?}"
    );
    failure
}
