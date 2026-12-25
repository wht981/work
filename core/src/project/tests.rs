//! 单元测试：合成端口替身，覆盖 contract.json 全部 14 个动作的正反路径。
//! 不使用真实档案、外部服务或跨域代码。
use super::store;
use super::*;
use handoff::api::project::*;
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

// ---- 01 轻量项目与来源 ---------------------------------------------------

#[test]
fn init_idempotent() {
    let db = Connection::open_in_memory().unwrap();
    init(&db).unwrap();
    init(&db).unwrap();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name IN (
                'project_meta','project_requests','project_projects','project_links',
                'project_goals','project_tasks','project_task_goals','project_task_dependencies','project_task_links',
                'project_task_link_history','project_events','project_previews')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 12);
}

#[test]
fn rfc3339_epoch_zero_and_known_date() {
    assert_eq!(store::rfc3339(0), "1970-01-01T00:00:00Z");
    assert_eq!(store::rfc3339(1_766_700_000), "2025-12-25T22:00:00Z");
}

#[test]
fn create_project_minimal_without_git_or_source() {
    let rig = Rig::new();
    let project = rig.create_project("c1", "设计");
    assert_eq!(project.revision, 1);
    assert!(!project.archived);
    // 轻量项目：无目录、无来源也可建立并给事件。
    let events = rig.domain().events().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, "ProjectChanged");
    assert_eq!(events[0].payload["intent"], "create");
    let view = rig
        .domain()
        .read_project(&ReadProject {
            project_id: Some(project.id.clone()),
            name: None,
            include_archived: false,
        })
        .unwrap();
    assert_eq!(view.len(), 1);
    assert!(view[0].links.is_empty());
}

#[test]
fn create_project_source_validation() {
    let mut rig = Rig::new();
    // sourceId 与 sourceRevision 必须成对。
    let unpaired = CreateProject {
        request_id: "c1".to_string(),
        name: "x".to_string(),
        source_id: Some("s".to_string()),
        source_revision: None,
    };
    expect_failure(rig.domain().create_project(ACTOR, &unpaired), "invalid");
    // 未知来源：denied（不区分无权与不存在），且不暗建空项目。
    let unknown = CreateProject {
        request_id: "c2".to_string(),
        name: "x".to_string(),
        source_id: Some("s".to_string()),
        source_revision: Some(2),
    };
    expect_failure(rig.domain().create_project(ACTOR, &unknown), "denied");
    rig.catalog = rig.catalog.with("Source", "s", 3, "available");
    let stale = CreateProject {
        source_revision: Some(2),
        ..unknown.clone()
    };
    expect_failure(rig.domain().create_project(ACTOR, &stale), "conflict");
    rig.catalog = rig.catalog.with("Source", "s", 3, "revoked");
    let revoked = CreateProject {
        source_revision: Some(3),
        request_id: "c3".to_string(),
        ..unknown.clone()
    };
    expect_failure(rig.domain().create_project(ACTOR, &revoked), "unavailable");
    assert!(rig
        .domain()
        .read_project(&ReadProject {
            project_id: None,
            name: None,
            include_archived: true,
        })
        .unwrap()
        .is_empty());
}

#[test]
fn create_project_with_source_atomic_and_dedup() {
    let mut rig = Rig::new();
    rig.catalog = rig.catalog.with("Source", "s", 2, "available");
    let req = CreateProject {
        request_id: "c1".to_string(),
        name: "设计".to_string(),
        source_id: Some("s".to_string()),
        source_revision: Some(2),
    };
    let project = rig.domain().create_project(ACTOR, &req).unwrap();
    assert_eq!(project.revision, 1);
    let view = rig
        .domain()
        .read_project(&ReadProject {
            project_id: Some(project.id.clone()),
            name: None,
            include_archived: false,
        })
        .unwrap();
    assert_eq!(view[0].links.len(), 1);
    assert_eq!(view[0].links[0].target_kind, "Source");
    assert_eq!(view[0].links[0].revision, 1);
    // 同号同参重放幂等零副作用；同号换参报 reused。
    let replay = rig.domain().create_project(ACTOR, &req).unwrap();
    assert_eq!(replay, project);
    assert_eq!(rig.domain().events().unwrap().len(), 1);
    let changed = CreateProject {
        name: "另一个".to_string(),
        ..req.clone()
    };
    expect_failure(rig.domain().create_project(ACTOR, &changed), "reused");
}

#[test]
fn read_project_ambiguous_name_and_missing() {
    let rig = Rig::new();
    let first = rig.create_project("c1", "重名");
    let second = rig.create_project("c2", "重名");
    let result = rig.domain().read_project(&ReadProject {
        project_id: None,
        name: Some("重名".to_string()),
        include_archived: false,
    });
    match expect_failure(result, "ambiguous") {
        Failure::Ambiguous(candidates) => {
            let ids: Vec<_> = candidates.iter().map(|p| p.id.clone()).collect();
            assert!(ids.contains(&first.id) && ids.contains(&second.id));
        }
        other => panic!("期望候选列表，实际 {other:?}"),
    }
    expect_failure(
        rig.domain().read_project(&ReadProject {
            project_id: Some("missing".to_string()),
            name: None,
            include_archived: false,
        }),
        "denied",
    );
}

#[test]
fn change_project_intents_and_noop() {
    let rig = Rig::new();
    let project = rig.create_project("c1", "旧名");
    let domain = rig.domain();
    let renamed = domain
        .change_project(
            ACTOR,
            &ChangeProject {
                request_id: "r1".to_string(),
                project_id: project.id.clone(),
                expected_revision: 1,
                intent: "rename".to_string(),
                name: Some("新名".to_string()),
            },
        )
        .unwrap();
    assert_eq!(renamed.name, "新名");
    assert_eq!(renamed.revision, 2);
    let archived = domain
        .change_project(
            ACTOR,
            &ChangeProject {
                request_id: "r2".to_string(),
                project_id: project.id.clone(),
                expected_revision: 2,
                intent: "archive".to_string(),
                name: None,
            },
        )
        .unwrap();
    assert!(archived.archived);
    assert_eq!(archived.revision, 3);
    // 同值无新业务事件：重复归档不推进修订。
    let again = domain
        .change_project(
            ACTOR,
            &ChangeProject {
                request_id: "r3".to_string(),
                project_id: project.id.clone(),
                expected_revision: 3,
                intent: "archive".to_string(),
                name: None,
            },
        )
        .unwrap();
    assert_eq!(again.revision, 3);
    assert_eq!(domain.events().unwrap().len(), 3); // create + rename + archive
    let restored = domain
        .change_project(
            ACTOR,
            &ChangeProject {
                request_id: "r4".to_string(),
                project_id: project.id.clone(),
                expected_revision: 3,
                intent: "restore".to_string(),
                name: None,
            },
        )
        .unwrap();
    assert!(!restored.archived);
    // 矛盾组合与未知 intent 拒绝。
    expect_failure(
        domain.change_project(
            ACTOR,
            &ChangeProject {
                request_id: "r5".to_string(),
                project_id: project.id.clone(),
                expected_revision: 4,
                intent: "archive".to_string(),
                name: Some("多余".to_string()),
            },
        ),
        "invalid",
    );
    expect_failure(
        domain.change_project(
            ACTOR,
            &ChangeProject {
                request_id: "r6".to_string(),
                project_id: project.id.clone(),
                expected_revision: 4,
                intent: "explode".to_string(),
                name: None,
            },
        ),
        "invalid",
    );
    // 旧修订拒绝（项目域 conflict），零写入。
    let before = rig.dump();
    expect_failure(
        domain.change_project(
            ACTOR,
            &ChangeProject {
                request_id: "r7".to_string(),
                project_id: project.id.clone(),
                expected_revision: 1,
                intent: "rename".to_string(),
                name: Some("改名".to_string()),
            },
        ),
        "conflict",
    );
    assert_eq!(rig.dump(), before);
}

#[test]
fn set_project_link_rejects_user_bot() {
    let rig = Rig::new();
    let project = rig.create_project("c1", "p");
    for kind in ["User", "Bot"] {
        let result = rig.domain().set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: format!("l-{kind}"),
                project_id: project.id.clone(),
                expected_revision: 1,
                target_kind: kind.to_string(),
                target_id: "member".to_string(),
                target_revision: 1,
                linked: true,
            },
        );
        // 参与关系由协调域 SetParticipation 唯一维护。
        expect_failure(result, "invalid");
    }
    let view = rig
        .domain()
        .read_project(&ReadProject {
            project_id: Some(project.id.clone()),
            name: None,
            include_archived: false,
        })
        .unwrap();
    assert!(view[0].links.is_empty());
}

#[test]
fn set_project_link_three_kinds_and_revisions() {
    let mut rig = Rig::new();
    rig.catalog =
        rig.catalog
            .with("Chat", "design", 4, "active")
            .with("Source", "s", 2, "available");
    let project = rig.create_project("c1", "p");
    let task = rig.create_task("t1", "task", true);
    let domain = rig.domain();
    // Chat / Task / Source 三种端点各关联一次，项目修订逐次推进，
    // 关系修订取该次项目修订。
    let r1 = domain
        .set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l1".to_string(),
                project_id: project.id.clone(),
                expected_revision: 1,
                target_kind: "Chat".to_string(),
                target_id: "design".to_string(),
                target_revision: 4,
                linked: true,
            },
        )
        .unwrap();
    assert_eq!(r1.container_revision, 2);
    assert!(r1.changed);
    let r2 = domain
        .set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l2".to_string(),
                project_id: project.id.clone(),
                expected_revision: 2,
                target_kind: "Task".to_string(),
                target_id: task.id.clone(),
                target_revision: 1,
                linked: true,
            },
        )
        .unwrap();
    assert_eq!(r2.container_revision, 3);
    let r3 = domain
        .set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l3".to_string(),
                project_id: project.id.clone(),
                expected_revision: 3,
                target_kind: "Source".to_string(),
                target_id: "s".to_string(),
                target_revision: 2,
                linked: true,
            },
        )
        .unwrap();
    assert_eq!(r3.container_revision, 4);
    let view = domain
        .read_project(&ReadProject {
            project_id: Some(project.id.clone()),
            name: None,
            include_archived: false,
        })
        .unwrap();
    assert_eq!(view[0].links.len(), 3);
    assert_eq!(
        view[0]
            .links
            .iter()
            .find(|l| l.target_kind == "Chat")
            .unwrap()
            .revision,
        2
    );
    // 同值新请求：无修订推进、无新事件。
    let noop = domain
        .set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l4".to_string(),
                project_id: project.id.clone(),
                expected_revision: 4,
                target_kind: "Source".to_string(),
                target_id: "s".to_string(),
                target_revision: 2,
                linked: true,
            },
        )
        .unwrap();
    assert_eq!(noop.container_revision, 4);
    assert!(!noop.changed);
    assert_eq!(
        domain
            .events()
            .unwrap()
            .iter()
            .filter(|e| e.kind == "ProjectChanged")
            .count(),
        4 // create + 3 links
    );
}

#[test]
fn set_project_link_unlink_replay_no_revive_and_aba() {
    let mut rig = Rig::new();
    rig.catalog = rig.catalog.with("Chat", "design", 4, "active");
    let project = rig.create_project("c1", "p");
    let domain = rig.domain();
    domain
        .set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "link".to_string(),
                project_id: project.id.clone(),
                expected_revision: 1,
                target_kind: "Chat".to_string(),
                target_id: "design".to_string(),
                target_revision: 4,
                linked: true,
            },
        )
        .unwrap();
    let unlink = SetProjectLink {
        request_id: "unlink".to_string(),
        project_id: project.id.clone(),
        expected_revision: 2,
        target_kind: "Chat".to_string(),
        target_id: "design".to_string(),
        target_revision: 4,
        linked: false,
    };
    let removed = domain.set_project_link(ACTOR, &unlink).unwrap();
    assert_eq!(removed.container_revision, 3);
    // 解除后同请求重放返回首次结果，不复活关系。
    let replay = domain.set_project_link(ACTOR, &unlink).unwrap();
    assert_eq!(replay.container_revision, 3);
    let view = domain
        .read_project(&ReadProject {
            project_id: Some(project.id.clone()),
            name: None,
            include_archived: false,
        })
        .unwrap();
    assert!(view[0].links.is_empty());
    // 解除后新建是新修订。
    let relink = domain
        .set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "relink".to_string(),
                expected_revision: 3,
                linked: true,
                ..unlink.clone()
            },
        )
        .unwrap();
    assert_eq!(relink.container_revision, 4);
    let view = domain
        .read_project(&ReadProject {
            project_id: Some(project.id.clone()),
            name: None,
            include_archived: false,
        })
        .unwrap();
    assert_eq!(view[0].links[0].revision, 4);
}

#[test]
fn set_project_link_stale_and_revoked_source() {
    let mut rig = Rig::new();
    rig.catalog = rig.catalog.with("Source", "s", 2, "available");
    let project = rig.create_project("c1", "p");
    rig.domain()
        .set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l1".to_string(),
                project_id: project.id.clone(),
                expected_revision: 1,
                target_kind: "Source".to_string(),
                target_id: "s".to_string(),
                target_revision: 2,
                linked: true,
            },
        )
        .unwrap();
    // 来源修订漂移：旧修订拒绝且零写入。
    rig.catalog = rig.catalog.with("Source", "s", 3, "revoked");
    let before = rig.dump();
    expect_failure(
        rig.domain().set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l2".to_string(),
                project_id: project.id.clone(),
                expected_revision: 2,
                target_kind: "Source".to_string(),
                target_id: "s".to_string(),
                target_revision: 2,
                linked: false,
            },
        ),
        "conflict",
    );
    assert_eq!(rig.dump(), before);
    // 撤回后可按有效引用解除。
    let unlinked = rig
        .domain()
        .set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l3".to_string(),
                project_id: project.id.clone(),
                expected_revision: 2,
                target_kind: "Source".to_string(),
                target_id: "s".to_string(),
                target_revision: 3,
                linked: false,
            },
        )
        .unwrap();
    assert_eq!(unlinked.container_revision, 3);
    // 撤回的来源不能重新关联。
    expect_failure(
        rig.domain().set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l4".to_string(),
                project_id: project.id.clone(),
                expected_revision: 3,
                target_kind: "Source".to_string(),
                target_id: "s".to_string(),
                target_revision: 3,
                linked: true,
            },
        ),
        "unavailable",
    );
}

// ---- 02 目标、阶段和等待 --------------------------------------------------

#[test]
fn create_goal_and_event() {
    let rig = Rig::new();
    let goal = rig.create_goal("g1", "改善交接");
    assert_eq!(goal.revision, 1);
    let events = rig.domain().events().unwrap();
    assert_eq!(events[0].kind, "GoalCreated");
    assert_eq!(events[0].payload["goalId"], goal.id);
    expect_failure(
        rig.domain().create_goal(
            ACTOR,
            &CreateGoal {
                request_id: "g2".to_string(),
                outcome: "  ".to_string(),
            },
        ),
        "invalid",
    );
}

#[test]
fn create_task_defaults_and_goal_validation() {
    let rig = Rig::new();
    let goal = rig.create_goal("g1", "目标");
    let missing_goal = rig.domain().create_task(
        ACTOR,
        &CreateTask {
            request_id: "t0".to_string(),
            title: "任务".to_string(),
            criteria: "标准".to_string(),
            review_required: false,
            goal_ids: vec!["missing".to_string()],
            parent_id: None,
            parent_revision: None,
        },
    );
    expect_failure(missing_goal, "target_missing");
    let task = rig
        .domain()
        .create_task(
            ACTOR,
            &CreateTask {
                request_id: "t1".to_string(),
                title: "任务".to_string(),
                criteria: "标准".to_string(),
                review_required: true,
                goal_ids: vec![goal.id.clone(), goal.id.clone()],
                parent_id: None,
                parent_revision: None,
            },
        )
        .unwrap();
    assert_eq!(task.phase, PHASE_PENDING);
    assert_eq!(task.revision, 1);
    assert!(!task.paused && !task.archived);
    // goalIds 去重。
    assert_eq!(task.goal_ids, vec![goal.id.clone()]);
    // 按目标反查。
    let by_goal = rig
        .domain()
        .read_task(&ReadTask {
            task_id: None,
            goal_id: Some(goal.id.clone()),
            include_archived: false,
        })
        .unwrap();
    assert_eq!(by_goal.len(), 1);
    assert_eq!(by_goal[0].task.id, task.id);
}

#[test]
fn create_task_split_updates_parent_atomically() {
    let rig = Rig::new();
    let parent = rig.create_task("t1", "父", true);
    let stale_parent = rig.domain().create_task(
        ACTOR,
        &CreateTask {
            request_id: "t2".to_string(),
            title: "子".to_string(),
            criteria: "标准".to_string(),
            review_required: true,
            goal_ids: vec![],
            parent_id: Some(parent.id.clone()),
            parent_revision: Some(9),
        },
    );
    expect_failure(stale_parent, "conflict");
    let child = rig
        .domain()
        .create_task(
            ACTOR,
            &CreateTask {
                request_id: "t3".to_string(),
                title: "子".to_string(),
                criteria: "标准".to_string(),
                review_required: true,
                goal_ids: vec![],
                parent_id: Some(parent.id.clone()),
                parent_revision: Some(1),
            },
        )
        .unwrap();
    assert_eq!(child.parent_id, Some(parent.id.clone()));
    let parent_view = rig
        .domain()
        .read_task(&ReadTask {
            task_id: Some(parent.id.clone()),
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    // 同事务更新父项树修订。
    assert_eq!(parent_view[0].task.revision, 2);
    assert_eq!(parent_view[0].children, vec![child.id.clone()]);
    let events = rig.domain().events().unwrap();
    assert!(events
        .iter()
        .any(|e| e.kind == "TaskChanged" && e.payload["intent"] == "split"));
}

#[test]
fn task_dependency_cycle_and_condition_rules() {
    let rig = Rig::new();
    let a = rig.create_task("a", "A", false);
    let b = rig.create_task("b", "B", false);
    let c = rig.create_task("c", "C", false);
    let domain = rig.domain();
    // 解除时带 condition 拒绝；新增缺 condition 拒绝。
    expect_failure(
        domain.set_task_dependency(
            ACTOR,
            &SetTaskDependency {
                request_id: "d0".to_string(),
                task_id: a.id.clone(),
                expected_revision: 1,
                prerequisite_id: b.id.clone(),
                prerequisite_revision: 1,
                scope: "read".to_string(),
                condition: None,
                linked: true,
            },
        ),
        "invalid",
    );
    let linked = domain
        .set_task_dependency(
            ACTOR,
            &SetTaskDependency {
                request_id: "d1".to_string(),
                task_id: a.id.clone(),
                expected_revision: 1,
                prerequisite_id: b.id.clone(),
                prerequisite_revision: 1,
                scope: "publish".to_string(),
                condition: Some("完成".to_string()),
                linked: true,
            },
        )
        .unwrap();
    // 关系修订取本次任务修订。
    assert_eq!(linked.revision, 2);
    domain
        .set_task_dependency(
            ACTOR,
            &SetTaskDependency {
                request_id: "d2".to_string(),
                task_id: b.id.clone(),
                expected_revision: 1,
                prerequisite_id: c.id.clone(),
                prerequisite_revision: 1,
                scope: "write".to_string(),
                condition: Some("完成".to_string()),
                linked: true,
            },
        )
        .unwrap();
    // 整图查环：C→A 成环，自环也拒绝；失败零写入。
    let before = rig.dump();
    expect_failure(
        domain.set_task_dependency(
            ACTOR,
            &SetTaskDependency {
                request_id: "d3".to_string(),
                task_id: c.id.clone(),
                expected_revision: 1,
                prerequisite_id: a.id.clone(),
                prerequisite_revision: 2,
                scope: "read".to_string(),
                condition: Some("完成".to_string()),
                linked: true,
            },
        ),
        "cycle",
    );
    expect_failure(
        domain.set_task_dependency(
            ACTOR,
            &SetTaskDependency {
                request_id: "d4".to_string(),
                task_id: a.id.clone(),
                expected_revision: 2,
                prerequisite_id: a.id.clone(),
                prerequisite_revision: 2,
                scope: "read".to_string(),
                condition: Some("完成".to_string()),
                linked: true,
            },
        ),
        "cycle",
    );
    assert_eq!(rig.dump(), before);
    // 等待派生：A 的 publish 范围等待 B。
    let view = domain
        .read_task(&ReadTask {
            task_id: Some(a.id.clone()),
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    assert_eq!(view[0].waiting.len(), 1);
    assert_eq!(view[0].waiting[0].prerequisite_id, b.id);
    // 解除依赖，任务修订再推进。
    let unlinked = domain
        .set_task_dependency(
            ACTOR,
            &SetTaskDependency {
                request_id: "d5".to_string(),
                task_id: a.id.clone(),
                expected_revision: 2,
                prerequisite_id: b.id.clone(),
                prerequisite_revision: 2,
                scope: "publish".to_string(),
                condition: None,
                linked: false,
            },
        )
        .unwrap();
    assert_eq!(unlinked.revision, 3);
    let view = domain
        .read_task(&ReadTask {
            task_id: Some(a.id.clone()),
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    assert!(view[0].waiting.is_empty());
    assert!(view[0].dependencies.is_empty());
}

#[test]
fn start_requires_basis_and_clears_round() {
    let rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    // 缺依据拒绝启动，任务不变。
    let before = rig.dump();
    expect_failure(rig.change("s0", &task, "start"), "basis");
    assert_eq!(rig.dump(), before);
    let started = rig.start("s1", &task).unwrap();
    assert_eq!(started.phase, PHASE_ACTIVE);
    assert!(started.delivery_id.is_none());
    // 重复启动拒绝。
    expect_failure(rig.start("s2", &started), "invalid");
}

#[test]
fn pause_blocks_submit_and_resume() {
    let mut rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    rig.delivery = rig
        .delivery
        .with_delivery("d1", 1, "C", &[task.id.as_str()], "标准");
    let started = rig.start("s1", &task).unwrap();
    let mut pause_req = ChangeTask {
        request_id: "p1".to_string(),
        task_id: task.id.clone(),
        expected_revision: started.revision,
        intent: "pause".to_string(),
        reason: Some("等待".to_string()),
        basis_id: None,
        version: None,
        basis_revision: None,
    };
    let paused = rig.domain().change_task(ACTOR, &pause_req).unwrap();
    assert!(paused.paused);
    assert_eq!(paused.phase, PHASE_ACTIVE);
    // 暂停期间提交拒绝，阶段保留。
    expect_failure(rig.submit("p2", &paused, "d1", "C"), "paused");
    pause_req.request_id = "p3".to_string();
    pause_req.expected_revision = paused.revision;
    pause_req.intent = "resume".to_string();
    pause_req.reason = None;
    let resumed = rig.domain().change_task(ACTOR, &pause_req).unwrap();
    assert!(!resumed.paused);
    let submitted = rig.submit("p4", &resumed, "d1", "C").unwrap();
    assert_eq!(submitted.phase, PHASE_REVIEW);
}

#[test]
fn submit_verifies_delivery_via_port() {
    let mut rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    let started = rig.start("s1", &task).unwrap();
    // 未知交付拒绝。
    expect_failure(rig.submit("b1", &started, "ghost", "C"), "basis");
    rig.delivery = rig
        .delivery
        .with_delivery("d1", 1, "C", &[task.id.as_str()], "标准");
    // 版本错配拒绝（同版本不同对象/标准错配由端口事实核对）。
    expect_failure(rig.submit("b2", &started, "d1", "B"), "basis");
    // 旧交付修订拒绝。
    let mut stale_req = ChangeTask {
        request_id: "b3".to_string(),
        task_id: task.id.clone(),
        expected_revision: started.revision,
        intent: "submit".to_string(),
        reason: None,
        basis_id: Some("d1".to_string()),
        version: Some("C".to_string()),
        basis_revision: Some(9),
    };
    expect_failure(rig.domain().change_task(ACTOR, &stale_req), "basis");
    // 跨目标错配：交付不含该任务。
    rig.delivery = MockDelivery::default().with_delivery("d2", 1, "C", &["other-task"], "标准");
    stale_req.request_id = "b4".to_string();
    stale_req.basis_id = Some("d2".to_string());
    stale_req.basis_revision = Some(1);
    expect_failure(rig.domain().change_task(ACTOR, &stale_req), "basis");
    let still_active = rig
        .domain()
        .read_task(&ReadTask {
            task_id: Some(task.id.clone()),
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    assert_eq!(still_active[0].task.phase, PHASE_ACTIVE);
}

#[test]
fn submit_and_complete_review_required() {
    let mut rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    rig.delivery = rig
        .delivery
        .with_delivery("d1", 1, "C", &[task.id.as_str()], "标准")
        .accept("d1", &task.id, "C");
    let started = rig.start("s1", &task).unwrap();
    let submitted = rig.submit("s2", &started, "d1", "C").unwrap();
    assert_eq!(submitted.phase, PHASE_REVIEW);
    assert_eq!(submitted.delivery_id.as_deref(), Some("d1"));
    assert_eq!(submitted.version.as_deref(), Some("C"));
    let completed = rig.change("s3", &submitted, "complete").unwrap();
    assert_eq!(completed.phase, PHASE_COMPLETED);
    // 终态重复操作拒绝。
    expect_failure(rig.change("s4", &completed, "complete"), "invalid");
}

#[test]
fn complete_rejected_without_valid_decision() {
    let mut rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    rig.delivery = rig
        .delivery
        .with_delivery("d1", 1, "C", &[task.id.as_str()], "标准");
    let started = rig.start("s1", &task).unwrap();
    let submitted = rig.submit("s2", &started, "d1", "C").unwrap();
    // 无有效决定：拒绝，绝不标记完成。
    expect_failure(rig.change("c1", &submitted, "complete"), "basis");
    let view = rig
        .domain()
        .read_task(&ReadTask {
            task_id: Some(task.id.clone()),
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    assert_eq!(view[0].task.phase, PHASE_REVIEW);
}

#[test]
fn complete_rejected_when_port_unsupported_or_unavailable() {
    for fail in [PortFail::Unsupported, PortFail::Unavailable] {
        let mut rig = Rig::new();
        let task = rig.create_task("t1", "任务", true);
        let started = rig.start("s1", &task).unwrap();
        rig.delivery =
            MockDelivery::default().with_delivery("d1", 1, "C", &[task.id.as_str()], "标准");
        let submitted = rig.submit("s2", &started, "d1", "C").unwrap();
        rig.delivery.fail = Some(fail);
        let candidate = match rig.domain().change_task(
            ACTOR,
            &ChangeTask {
                request_id: "c1".to_string(),
                task_id: task.id.clone(),
                expected_revision: submitted.revision,
                intent: "complete".to_string(),
                reason: None,
                basis_id: None,
                version: None,
                basis_revision: None,
            },
        ) {
            Err(failure) => failure.candidate().to_string(),
            Ok(_) => panic!("端口异常时不得完成"),
        };
        assert!(candidate == "unsupported" || candidate == "unavailable");
        let view = rig
            .domain()
            .read_task(&ReadTask {
                task_id: Some(task.id.clone()),
                goal_id: None,
                include_archived: false,
            })
            .unwrap();
        assert_eq!(view[0].task.phase, PHASE_REVIEW);
    }
}

#[test]
fn delivery_port_unwired_refuses_submit() {
    let rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    let started = rig.start("s1", &task).unwrap();
    let no_delivery = NoDeliveryEvidence;
    let domain = ProjectDomain::new(&rig.db, &rig.access, &rig.catalog, &no_delivery);
    let result = domain.change_task(
        ACTOR,
        &ChangeTask {
            request_id: "s9".to_string(),
            task_id: task.id.clone(),
            expected_revision: started.revision,
            intent: "submit".to_string(),
            reason: None,
            basis_id: Some("d1".to_string()),
            version: Some("C".to_string()),
            basis_revision: Some(1),
        },
    );
    // 缺提供方时禁用相应写入，保持待验收降级而不是完成。
    expect_failure(result, "unsupported");
    let view = rig
        .domain()
        .read_task(&ReadTask {
            task_id: Some(task.id.clone()),
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    assert_eq!(view[0].task.phase, PHASE_ACTIVE);
}

#[test]
fn complete_review_not_required_from_active() {
    let mut rig = Rig::new();
    let task = rig.create_task("t1", "任务", false);
    let started = rig.start("s1", &task).unwrap();
    // 缺核实依据拒绝。
    expect_failure(rig.change("c0", &started, "complete"), "basis");
    rig.delivery = rig
        .delivery
        .with_delivery("d1", 1, "C", &[task.id.as_str()], "标准");
    let completed = rig
        .domain()
        .change_task(
            ACTOR,
            &ChangeTask {
                request_id: "c1".to_string(),
                task_id: task.id.clone(),
                expected_revision: started.revision,
                intent: "complete".to_string(),
                reason: None,
                basis_id: Some("d1".to_string()),
                version: Some("C".to_string()),
                basis_revision: Some(1),
            },
        )
        .unwrap();
    assert_eq!(completed.phase, PHASE_COMPLETED);
}

#[test]
fn return_then_complete_blocked_until_retake() {
    let mut rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    rig.delivery = rig
        .delivery
        .with_delivery("d1", 1, "C", &[task.id.as_str()], "标准")
        .accept("d1", &task.id, "C");
    rig.delivery.returned.insert("dec-1".to_string());
    let started = rig.start("s1", &task).unwrap();
    let submitted = rig.submit("s2", &started, "d1", "C").unwrap();
    // 无效退回决定拒绝。
    let mut return_req = ChangeTask {
        request_id: "r0".to_string(),
        task_id: task.id.clone(),
        expected_revision: submitted.revision,
        intent: "return".to_string(),
        reason: Some("不符合标准".to_string()),
        basis_id: Some("dec-x".to_string()),
        version: None,
        basis_revision: None,
    };
    expect_failure(rig.domain().change_task(ACTOR, &return_req), "basis");
    return_req.request_id = "r1".to_string();
    return_req.basis_id = Some("dec-1".to_string());
    let returned = rig.domain().change_task(ACTOR, &return_req).unwrap();
    assert_eq!(returned.phase, PHASE_REVIEW);
    assert_eq!(returned.decision_id.as_deref(), Some("dec-1"));
    // 退回后即使原决定已验收也不能完成。
    expect_failure(rig.change("r2", &returned, "complete"), "basis");
    // 同号换参报 reused；同号同参重放返回首次结果。
    let mut changed_req = return_req.clone();
    changed_req.reason = Some("换参".to_string());
    expect_failure(rig.domain().change_task(ACTOR, &changed_req), "reused");
    let replayed = rig.domain().change_task(ACTOR, &return_req).unwrap();
    assert_eq!(replayed, returned);
    // 重复退回拒绝（waiting：本轮已退回）。
    let mut second_return = return_req.clone();
    second_return.request_id = "r3".to_string();
    second_return.expected_revision = returned.revision;
    expect_failure(rig.domain().change_task(ACTOR, &second_return), "basis");
    // 显式接手后重新提交再验收。
    let retaken = rig.start("r4", &returned).unwrap();
    assert_eq!(retaken.phase, PHASE_ACTIVE);
    assert!(retaken.delivery_id.is_none());
    let resubmitted = rig.submit("r5", &retaken, "d1", "C").unwrap();
    let completed = rig.change("r6", &resubmitted, "complete").unwrap();
    assert_eq!(completed.phase, PHASE_COMPLETED);
}

#[test]
fn cancelled_after_return_requires_reopen() {
    let mut rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    rig.delivery = rig
        .delivery
        .with_delivery("d1", 1, "C", &[task.id.as_str()], "标准");
    rig.delivery.returned.insert("dec-1".to_string());
    // 先归档，验证重开保留归档位。
    let archived = rig.change("a0", &task, "archive").unwrap();
    let started = rig.start("s1", &archived).unwrap();
    let submitted = rig.submit("s2", &started, "d1", "C").unwrap();
    let returned = rig
        .domain()
        .change_task(
            ACTOR,
            &ChangeTask {
                request_id: "r1".to_string(),
                task_id: task.id.clone(),
                expected_revision: submitted.revision,
                intent: "return".to_string(),
                reason: Some("不符合标准".to_string()),
                basis_id: Some("dec-1".to_string()),
                version: None,
                basis_revision: None,
            },
        )
        .unwrap();
    let cancelled = rig
        .domain()
        .change_task(
            ACTOR,
            &ChangeTask {
                request_id: "x1".to_string(),
                task_id: task.id.clone(),
                expected_revision: returned.revision,
                intent: "cancel".to_string(),
                reason: Some("不再需要".to_string()),
                basis_id: None,
                version: None,
                basis_revision: None,
            },
        )
        .unwrap();
    assert_eq!(cancelled.phase, PHASE_CANCELLED);
    // 退回后取消不能直接启动：拒绝且状态逐字节不变。
    let before = rig.dump();
    expect_failure(rig.start("x2", &cancelled), "invalid");
    assert_eq!(rig.dump(), before);
    // 重复取消拒绝。
    expect_failure(rig.change("x3", &cancelled, "cancel"), "invalid");
    // 显式重开：清旧依据与退回标记，保留归档。
    let reopened = rig.change("x4", &cancelled, "reopen").unwrap();
    assert_eq!(reopened.phase, PHASE_PENDING);
    assert!(reopened.archived);
    assert!(reopened.version.is_none());
    assert!(reopened.delivery_id.is_none());
    assert!(reopened.decision_id.is_none());
    assert!(reopened.reason.is_none());
    // 缺新依据拒绝启动；凭新依据正常接手。
    expect_failure(rig.change("x5", &reopened, "start"), "basis");
    let restarted = rig.start("x6", &reopened).unwrap();
    assert_eq!(restarted.phase, PHASE_ACTIVE);
}

#[test]
fn reopen_from_completed_and_archive_any_phase() {
    let rig = Rig::new();
    let task = rig.create_task("t1", "任务", false);
    // pending 不能重开。
    expect_failure(rig.change("e1", &task, "reopen"), "invalid");
    // 归档不改变阶段。
    let archived = rig.change("e2", &task, "archive").unwrap();
    assert!(archived.archived);
    assert_eq!(archived.phase, PHASE_PENDING);
    let restored = rig.change("e3", &archived, "restore").unwrap();
    assert!(!restored.archived);
    // includeArchived 过滤。
    let archived_again = rig.change("e4", &restored, "archive").unwrap();
    let listed = rig
        .domain()
        .read_task(&ReadTask {
            task_id: None,
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    assert!(listed.is_empty());
    let with_archived = rig
        .domain()
        .read_task(&ReadTask {
            task_id: Some(archived_again.id.clone()),
            goal_id: None,
            include_archived: true,
        })
        .unwrap();
    assert_eq!(with_archived.len(), 1);
}

// ---- 07 双向查改 ----------------------------------------------------------

#[test]
fn task_links_two_way_independent_and_filters() {
    let rig = Rig::new();
    let t38 = rig.create_task("t1", "38", true);
    let t9 = rig.create_task("t2", "9", true);
    // 十对关系中的代表性子集。
    rig.set_link("l1", &t38.id, "Chat", "design", 0, true, Some("assigned"))
        .unwrap();
    rig.set_link("l2", &t38.id, "Chat", "hub", 0, true, Some("related"))
        .unwrap();
    rig.set_link("l3", &t38.id, "Bot", "R", 0, true, Some("assigned"))
        .unwrap();
    rig.set_link("l4", &t9.id, "Chat", "design", 0, true, Some("related"))
        .unwrap();
    // 双向独立：按任务与按端点查同一事实。
    let by_task = rig.link_marks(&t38.id);
    assert_eq!(by_task.len(), 3);
    let by_target = rig
        .domain()
        .read_task_links(&ReadTaskLinks {
            task_id: None,
            target_kind: Some("Chat".to_string()),
            target_id: Some("design".to_string()),
            mark: None,
            history: false,
        })
        .unwrap();
    assert_eq!(by_target.links.len(), 2);
    // related 筛选含负责；assigned 只看负责。
    let related = rig
        .domain()
        .read_task_links(&ReadTaskLinks {
            task_id: Some(t38.id.clone()),
            target_kind: None,
            target_id: None,
            mark: Some("related".to_string()),
            history: false,
        })
        .unwrap();
    assert_eq!(related.links.len(), 3);
    let assigned = rig
        .domain()
        .read_task_links(&ReadTaskLinks {
            task_id: Some(t38.id.clone()),
            target_kind: None,
            target_id: None,
            mark: Some("assigned".to_string()),
            history: false,
        })
        .unwrap();
    assert_eq!(assigned.links.len(), 2);
    assert!(!assigned.links.iter().any(|l| l.target_id == "hub"));
}

#[test]
fn set_task_link_validation_matrix() {
    let rig = Rig::new();
    let task = rig.create_task("t1", "38", true);
    // linked=false 带 mark 拒绝。
    expect_failure(
        rig.set_link("v1", &task.id, "Chat", "design", 0, false, Some("related")),
        "invalid",
    );
    // linked=true 缺 mark 拒绝。
    expect_failure(
        rig.set_link("v2", &task.id, "Chat", "design", 0, true, None),
        "invalid",
    );
    // 未知标记拒绝。
    expect_failure(
        rig.set_link("v3", &task.id, "Chat", "design", 0, true, Some("owner")),
        "invalid",
    );
    // 未知端点种类拒绝。
    expect_failure(
        rig.set_link("v4", &task.id, "Project", "p", 0, true, Some("related")),
        "invalid",
    );
    // 缺查询条件拒绝。
    expect_failure(
        rig.domain().read_task_links(&ReadTaskLinks {
            task_id: None,
            target_kind: None,
            target_id: None,
            mark: None,
            history: false,
        }),
        "invalid",
    );
}

#[test]
fn set_task_link_noop_stale_replay_reused() {
    let rig = Rig::new();
    let task = rig.create_task("t1", "38", true);
    let first = rig
        .set_link("l1", &task.id, "Chat", "design", 0, true, Some("assigned"))
        .unwrap();
    assert_eq!(first, 1);
    // 同值新请求无新事件。
    let same = rig
        .set_link("l2", &task.id, "Chat", "design", 1, true, Some("assigned"))
        .unwrap();
    assert_eq!(same, 1);
    assert_eq!(rig.domain().events().unwrap().len(), 2); // task create + first link
                                                         // 旧修订即使同值也报 conflict（项目域语义），零写入。
    let before = rig.dump();
    expect_failure(
        rig.set_link("l3", &task.id, "Chat", "design", 0, true, Some("assigned")),
        "conflict",
    );
    assert_eq!(rig.dump(), before);
    // 同号换参报 reused。
    expect_failure(
        rig.set_link("l1", &task.id, "Chat", "design", 0, true, Some("related")),
        "reused",
    );
    // 同号同参重放返回首次结果。
    let replay = rig
        .set_link("l1", &task.id, "Chat", "design", 0, true, Some("assigned"))
        .unwrap();
    assert_eq!(replay, 1);
}

#[test]
fn set_task_link_unlink_keeps_pair_revision_and_history() {
    let rig = Rig::new();
    let task = rig.create_task("t1", "38", true);
    rig.set_link("l1", &task.id, "Chat", "design", 0, true, Some("assigned"))
        .unwrap();
    let removed = rig
        .set_link("l2", &task.id, "Chat", "design", 1, false, None)
        .unwrap();
    assert_eq!(removed, 2);
    // 解除后同请求重放不复活。
    let replay = rig
        .set_link("l2", &task.id, "Chat", "design", 1, false, None)
        .unwrap();
    assert_eq!(replay, 2);
    assert!(rig.link_marks(&task.id).is_empty());
    // 精查一对无当前关系时单独给最近修订。
    let exact = rig
        .domain()
        .read_task_links(&ReadTaskLinks {
            task_id: Some(task.id.clone()),
            target_kind: Some("Chat".to_string()),
            target_id: Some("design".to_string()),
            mark: None,
            history: false,
        })
        .unwrap();
    assert!(exact.links.is_empty());
    assert_eq!(exact.pair_revision, Some(2));
    // 解除后重新建立是新修订。
    let relinked = rig
        .set_link("l3", &task.id, "Chat", "design", 2, true, Some("assigned"))
        .unwrap();
    assert_eq!(relinked, 3);
    // 历史含操作者、时间与变化。
    let history = rig
        .domain()
        .read_task_links(&ReadTaskLinks {
            task_id: Some(task.id.clone()),
            target_kind: Some("Chat".to_string()),
            target_id: Some("design".to_string()),
            mark: None,
            history: true,
        })
        .unwrap();
    assert_eq!(history.history.len(), 3);
    assert_eq!(history.history[0].mark.as_deref(), Some("assigned"));
    assert!(!history.history[1].linked);
    assert!(history.history[1].mark.is_none());
    assert_eq!(history.history[0].actor_id, ACTOR);
    assert!(!history.history[0].at.is_empty());
    assert!(history.history[1].revision < history.history[2].revision);
}

#[test]
fn transfer_task_link_happy_path() {
    let rig = Rig::new();
    let t38 = rig.create_task("t1", "38", true);
    let t9 = rig.create_task("t2", "9", true);
    rig.set_link("l1", &t38.id, "Chat", "review", 0, true, Some("assigned"))
        .unwrap();
    rig.set_link("l2", &t9.id, "Chat", "review", 0, true, Some("assigned"))
        .unwrap();
    let (from_rev, to_rev) = rig
        .domain()
        .transfer_task_link(
            ACTOR,
            &TransferTaskLink {
                request_id: "move".to_string(),
                task_id: t38.id.clone(),
                from_kind: "Chat".to_string(),
                from_id: "review".to_string(),
                from_revision: 1,
                to_kind: "Chat".to_string(),
                to_id: "new".to_string(),
                to_revision: 0,
            },
        )
        .unwrap();
    assert_eq!((from_rev, to_rev), (2, 1));
    // 原端退为相关，仍负责 9；新端负责 38。
    let marks = rig.link_marks(&t38.id);
    assert_eq!(
        marks,
        vec![
            (
                "Chat".to_string(),
                "new".to_string(),
                "assigned".to_string(),
                1
            ),
            (
                "Chat".to_string(),
                "review".to_string(),
                "related".to_string(),
                2
            ),
        ]
    );
    assert_eq!(
        rig.link_marks(&t9.id),
        vec![(
            "Chat".to_string(),
            "review".to_string(),
            "assigned".to_string(),
            1
        )]
    );
    // 两条 TaskLinkChanged 共用 changeId，各有独立修订与事件 ID。
    let events = rig.domain().events().unwrap();
    let link_events: Vec<_> = events
        .iter()
        .filter(|e| e.kind == "TaskLinkChanged")
        .collect();
    assert_eq!(link_events.len(), 4);
    let last_two = &link_events[2..];
    assert_eq!(
        last_two[0].payload["changeId"],
        last_two[1].payload["changeId"]
    );
    assert_ne!(
        last_two[0].payload["eventId"],
        last_two[1].payload["eventId"]
    );
    assert_ne!(
        last_two[0].payload["revision"],
        last_two[1].payload["revision"]
    );
    // 任务阶段修订不因关系变化推进。
    let view = rig
        .domain()
        .read_task(&ReadTask {
            task_id: Some(t38.id.clone()),
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    assert_eq!(view[0].task.revision, 1);
}

#[test]
fn transfer_rules_and_atomic_rollback() {
    let rig = Rig::new();
    let task = rig.create_task("t1", "38", true);
    rig.set_link("l1", &task.id, "Chat", "review", 0, true, Some("assigned"))
        .unwrap();
    rig.set_link("l2", &task.id, "Chat", "design", 0, true, Some("assigned"))
        .unwrap();
    rig.set_link("l3", &task.id, "User", "H", 0, true, Some("assigned"))
        .unwrap();
    let domain = rig.domain();
    let transfer = |request: &str, from: (&str, &str, i64), to: (&str, &str, i64)| {
        domain.transfer_task_link(
            ACTOR,
            &TransferTaskLink {
                request_id: request.to_string(),
                task_id: task.id.clone(),
                from_kind: from.0.to_string(),
                from_id: from.1.to_string(),
                from_revision: from.2,
                to_kind: to.0.to_string(),
                to_id: to.1.to_string(),
                to_revision: to.2,
            },
        )
    };
    // 跨类拒绝（Chat → User）。
    expect_failure(
        transfer("m1", ("Chat", "review", 1), ("User", "H", 1)),
        "invalid",
    );
    // 新端已负责拒绝。
    expect_failure(
        transfer("m2", ("Chat", "review", 1), ("Chat", "design", 1)),
        "invalid",
    );
    // 原端不负责拒绝。
    expect_failure(
        transfer("m3", ("Chat", "hub", 0), ("Chat", "new", 0)),
        "invalid",
    );
    // 两端相同拒绝。
    expect_failure(
        transfer("m4", ("Chat", "review", 1), ("Chat", "review", 1)),
        "invalid",
    );
    // 新端修订过期：整笔回滚，原端标记与修订逐字节不变。
    let before = rig.dump();
    expect_failure(
        transfer("m5", ("Chat", "review", 1), ("Chat", "new", 7)),
        "conflict",
    );
    assert_eq!(rig.dump(), before);
    assert_eq!(
        rig.link_marks(&task.id)
            .into_iter()
            .filter(|(_, id, _, _)| id == "review")
            .collect::<Vec<_>>(),
        vec![(
            "Chat".to_string(),
            "review".to_string(),
            "assigned".to_string(),
            1
        )]
    );
}

#[test]
fn transfer_between_user_and_bot_allowed() {
    let rig = Rig::new();
    let task = rig.create_task("t1", "38", true);
    rig.set_link("l1", &task.id, "Bot", "R", 0, true, Some("assigned"))
        .unwrap();
    let (from_rev, to_rev) = rig
        .domain()
        .transfer_task_link(
            ACTOR,
            &TransferTaskLink {
                request_id: "hand".to_string(),
                task_id: task.id.clone(),
                from_kind: "Bot".to_string(),
                from_id: "R".to_string(),
                from_revision: 1,
                to_kind: "User".to_string(),
                to_id: "H".to_string(),
                to_revision: 0,
            },
        )
        .unwrap();
    assert_eq!((from_rev, to_rev), (2, 1));
    let marks = rig.link_marks(&task.id);
    assert_eq!(
        marks,
        vec![
            ("Bot".to_string(), "R".to_string(), "related".to_string(), 2),
            (
                "User".to_string(),
                "H".to_string(),
                "assigned".to_string(),
                1
            ),
        ]
    );
}

#[test]
fn task_link_denied_when_endpoint_hidden_or_readonly() {
    let mut rig = Rig::new();
    let task = rig.create_task("t1", "38", true);
    rig.set_link("l1", &task.id, "Chat", "design", 0, true, Some("assigned"))
        .unwrap();
    rig.set_link("l2", &task.id, "Chat", "hub", 0, true, Some("related"))
        .unwrap();
    // 撤权后写入拒绝，重放同样拒绝（不得披露原结果）。
    rig.access
        .hidden
        .insert(("Chat".to_string(), "new".to_string()));
    let move_req = TransferTaskLink {
        request_id: "move".to_string(),
        task_id: task.id.clone(),
        from_kind: "Chat".to_string(),
        from_id: "design".to_string(),
        from_revision: 1,
        to_kind: "Chat".to_string(),
        to_id: "new".to_string(),
        to_revision: 0,
    };
    expect_failure(rig.domain().transfer_task_link(ACTOR, &move_req), "denied");
    expect_failure(rig.domain().transfer_task_link(ACTOR, &move_req), "denied");
    // 隐藏端点从读取中消失，其余保留。
    rig.access
        .hidden
        .insert(("Chat".to_string(), "design".to_string()));
    let visible = rig.link_marks(&task.id);
    assert_eq!(
        visible,
        vec![(
            "Chat".to_string(),
            "hub".to_string(),
            "related".to_string(),
            1
        )]
    );
    // 不存在的任务也不可区分。
    expect_failure(
        rig.set_link("l9", "ghost", "Chat", "hub", 0, true, Some("related")),
        "denied",
    );
}

#[test]
fn task_link_unknown_mark_unsupported() {
    let rig = Rig::new();
    let task = rig.create_task("t1", "38", true);
    rig.set_link("l1", &task.id, "Chat", "design", 0, true, Some("assigned"))
        .unwrap();
    rig.db
        .execute(
            "UPDATE project_task_links SET mark = 'future' WHERE task_id = ?1",
            [&task.id],
        )
        .unwrap();
    // 不可解释的负责标记：读写均只读降级保留未知。
    expect_failure(
        rig.domain().read_task_links(&ReadTaskLinks {
            task_id: Some(task.id.clone()),
            target_kind: None,
            target_id: None,
            mark: None,
            history: false,
        }),
        "unsupported",
    );
    expect_failure(
        rig.set_link("l2", &task.id, "Chat", "design", 1, false, None),
        "unsupported",
    );
}

// ---- 移除与恢复 -----------------------------------------------------------

#[test]
fn project_removal_preview_confirm_and_blocked() {
    let mut rig = Rig::new();
    rig.catalog = rig.catalog.with("Chat", "design", 4, "active");
    let project = rig.create_project("c1", "p");
    let task = rig.create_task("t1", "未结", true);
    let domain = rig.domain();
    domain
        .set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l1".to_string(),
                project_id: project.id.clone(),
                expected_revision: 1,
                target_kind: "Chat".to_string(),
                target_id: "design".to_string(),
                target_revision: 4,
                linked: true,
            },
        )
        .unwrap();
    domain
        .set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l2".to_string(),
                project_id: project.id.clone(),
                expected_revision: 2,
                target_kind: "Task".to_string(),
                target_id: task.id.clone(),
                target_revision: 1,
                linked: true,
            },
        )
        .unwrap();
    // 未结任务阻塞确认。
    let preview = domain
        .preview_removal(&PreviewRemoval {
            object_kind: "Project".to_string(),
            object_id: project.id.clone(),
        })
        .unwrap();
    assert_eq!(preview.revision, 3);
    assert_eq!(preview.open_items, vec![format!("task:{}", task.id)]);
    assert_eq!(preview.references.len(), 2);
    expect_failure(
        domain.confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm1".to_string(),
                object_kind: "Project".to_string(),
                object_id: project.id.clone(),
                expected_revision: 3,
                preview_id: preview.preview_id.clone(),
            },
        ),
        "blocked",
    );
    // 预览与确认对象不一致。
    expect_failure(
        domain.confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm2".to_string(),
                object_kind: "Project".to_string(),
                object_id: "other".to_string(),
                expected_revision: 3,
                preview_id: preview.preview_id.clone(),
            },
        ),
        "invalid",
    );
    // 影响变化后旧预览失效。
    let cancelled = rig
        .domain()
        .change_task(
            ACTOR,
            &ChangeTask {
                request_id: "x1".to_string(),
                task_id: task.id.clone(),
                expected_revision: 1,
                intent: "cancel".to_string(),
                reason: Some("不再需要".to_string()),
                basis_id: None,
                version: None,
                basis_revision: None,
            },
        )
        .unwrap();
    assert_eq!(cancelled.phase, PHASE_CANCELLED);
    expect_failure(
        domain.confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm3".to_string(),
                object_kind: "Project".to_string(),
                object_id: project.id.clone(),
                expected_revision: 3,
                preview_id: preview.preview_id.clone(),
            },
        ),
        "conflict",
    );
    // 重新预览后确认成功：只结束组织关联。
    let fresh = domain
        .preview_removal(&PreviewRemoval {
            object_kind: "Project".to_string(),
            object_id: project.id.clone(),
        })
        .unwrap();
    assert!(fresh.open_items.is_empty());
    let result = domain
        .confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm4".to_string(),
                object_kind: "Project".to_string(),
                object_id: project.id.clone(),
                expected_revision: 3,
                preview_id: fresh.preview_id.clone(),
            },
        )
        .unwrap();
    assert_eq!(result.last_revision, 4);
    assert_eq!(result.invalidated.len(), 2);
    // 任务与对话保留；项目不再可读。
    expect_failure(
        domain.read_project(&ReadProject {
            project_id: Some(project.id.clone()),
            name: None,
            include_archived: true,
        }),
        "denied",
    );
    let task_view = rig
        .domain()
        .read_task(&ReadTask {
            task_id: Some(task.id.clone()),
            goal_id: None,
            include_archived: true,
        })
        .unwrap();
    assert_eq!(task_view[0].task.phase, PHASE_CANCELLED);
    // 新写入拒绝，旧对象不复活。
    expect_failure(
        domain.set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l9".to_string(),
                project_id: project.id.clone(),
                expected_revision: 4,
                target_kind: "Chat".to_string(),
                target_id: "design".to_string(),
                target_revision: 4,
                linked: true,
            },
        ),
        "denied",
    );
}

#[test]
fn removal_preview_expired_and_unknown() {
    let rig = Rig::new();
    let project = rig.create_project("c1", "p");
    let mut domain = rig.domain();
    domain.set_preview_ttl(-1);
    let preview = domain
        .preview_removal(&PreviewRemoval {
            object_kind: "Project".to_string(),
            object_id: project.id.clone(),
        })
        .unwrap();
    expect_failure(
        domain.confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm1".to_string(),
                object_kind: "Project".to_string(),
                object_id: project.id.clone(),
                expected_revision: 1,
                preview_id: preview.preview_id.clone(),
            },
        ),
        "conflict",
    );
    expect_failure(
        domain.confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm2".to_string(),
                object_kind: "Project".to_string(),
                object_id: project.id.clone(),
                expected_revision: 1,
                preview_id: "prev-999".to_string(),
            },
        ),
        "invalid",
    );
    expect_failure(
        domain.preview_removal(&PreviewRemoval {
            object_kind: "Chat".to_string(),
            object_id: "design".to_string(),
        }),
        "invalid",
    );
}

#[test]
fn task_removal_requires_children_handled_and_invalidates_links() {
    let mut rig = Rig::new();
    rig.catalog = rig.catalog.with("Chat", "design", 4, "active");
    let project = rig.create_project("c1", "p");
    let parent = rig.create_task("t1", "父", true);
    let child = rig
        .domain()
        .create_task(
            ACTOR,
            &CreateTask {
                request_id: "t2".to_string(),
                title: "子".to_string(),
                criteria: "标准".to_string(),
                review_required: true,
                goal_ids: vec![],
                parent_id: Some(parent.id.clone()),
                parent_revision: Some(1),
            },
        )
        .unwrap();
    rig.set_link(
        "l1",
        &parent.id,
        "Chat",
        "design",
        0,
        true,
        Some("assigned"),
    )
    .unwrap();
    let domain = rig.domain();
    domain
        .set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l2".to_string(),
                project_id: project.id.clone(),
                expected_revision: 1,
                target_kind: "Task".to_string(),
                target_id: parent.id.clone(),
                target_revision: 2,
                linked: true,
            },
        )
        .unwrap();
    // 未处置子任务阻塞删除。
    let preview = domain
        .preview_removal(&PreviewRemoval {
            object_kind: "Task".to_string(),
            object_id: parent.id.clone(),
        })
        .unwrap();
    assert_eq!(preview.open_items, vec![format!("child:{}", child.id)]);
    expect_failure(
        domain.confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm1".to_string(),
                object_kind: "Task".to_string(),
                object_id: parent.id.clone(),
                expected_revision: 2,
                preview_id: preview.preview_id.clone(),
            },
        ),
        "blocked",
    );
    // 处置子任务（先删除子项）后重新预览并确认。
    let child_preview = domain
        .preview_removal(&PreviewRemoval {
            object_kind: "Task".to_string(),
            object_id: child.id.clone(),
        })
        .unwrap();
    domain
        .confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm2".to_string(),
                object_kind: "Task".to_string(),
                object_id: child.id.clone(),
                expected_revision: 1,
                preview_id: child_preview.preview_id.clone(),
            },
        )
        .unwrap();
    let fresh = domain
        .preview_removal(&PreviewRemoval {
            object_kind: "Task".to_string(),
            object_id: parent.id.clone(),
        })
        .unwrap();
    let result = domain
        .confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm3".to_string(),
                object_kind: "Task".to_string(),
                object_id: parent.id.clone(),
                expected_revision: 2,
                preview_id: fresh.preview_id.clone(),
            },
        )
        .unwrap();
    assert_eq!(result.last_revision, 3);
    assert!(result.invalidated.contains(&"Chat:design".to_string()));
    // 关系失效：TaskLinkChanged linked=false，项目侧也给解除事件。
    let events = domain.events().unwrap();
    let unlink_events: Vec<_> = events
        .iter()
        .filter(|e| e.kind == "TaskLinkChanged" && e.payload["linked"] == false)
        .collect();
    assert_eq!(unlink_events.len(), 1);
    assert_eq!(unlink_events[0].payload["targetId"], "design");
    assert!(events
        .iter()
        .any(|e| e.kind == "ProjectChanged" && e.payload["intent"] == "unlink"));
    assert!(events
        .iter()
        .any(|e| e.kind == "TaskChanged" && e.payload["intent"] == "remove"));
    // 旧请求不能复活对象：已删除任务的关联查询与读取一律拒绝。
    expect_failure(
        domain.read_task_links(&ReadTaskLinks {
            task_id: Some(parent.id.clone()),
            target_kind: Some("Chat".to_string()),
            target_id: Some("design".to_string()),
            mark: None,
            history: false,
        }),
        "denied",
    );
    expect_failure(
        domain.read_task(&ReadTask {
            task_id: Some(parent.id.clone()),
            goal_id: None,
            include_archived: true,
        }),
        "denied",
    );
}

// ---- 错误名映射 -----------------------------------------------------------

#[test]
fn failure_candidate_canonical_mapping() {
    // 项目域 conflict 指旧修订，reused 指同号换参，与 chat 域语义互换。
    assert_eq!(
        Failure::Conflict("x".to_string()).canonical(),
        Some(handoff::api::code::REVISION_MISMATCH)
    );
    assert_eq!(
        Failure::Reused("x".to_string()).canonical(),
        Some(handoff::api::code::REQUEST_MISMATCH)
    );
    assert_eq!(
        Failure::Ambiguous(vec![]).canonical(),
        Some(handoff::api::code::TARGET_MISMATCH)
    );
    assert_eq!(
        Failure::Cycle("x".to_string()).canonical(),
        Some(handoff::api::code::INVALID)
    );
    assert_eq!(
        Failure::Unsupported("x".to_string()).canonical(),
        Some(handoff::api::code::CAPABILITY_MISSING)
    );
    assert_eq!(
        Failure::Unavailable("x".to_string()).canonical(),
        Some(handoff::api::code::TEMPORARILY_UNAVAILABLE)
    );
    assert_eq!(
        Failure::Denied.canonical(),
        Some(handoff::api::code::NOT_PERMITTED)
    );
    // waiting 类不是线上错误码。
    assert_eq!(Failure::Basis("x".to_string()).canonical(), None);
    assert_eq!(Failure::Paused.canonical(), None);
    assert_eq!(Failure::Blocked("x".to_string()).canonical(), None);
    assert!(Failure::Basis("x".to_string())
        .api_error("ChangeTask")
        .is_none());
    let error = Failure::Conflict("旧修订".to_string())
        .api_error("SetTaskLink")
        .unwrap();
    assert_eq!(error.code, handoff::api::code::REVISION_MISMATCH);
    assert!(!error.allowed.is_empty());
}

#[test]
fn task_link_changed_event_shape_matches_contract() {
    let rig = Rig::new();
    let task = rig.create_task("t1", "38", true);
    rig.set_link("l1", &task.id, "Chat", "design", 0, true, Some("assigned"))
        .unwrap();
    rig.set_link("l2", &task.id, "Chat", "design", 1, false, None)
        .unwrap();
    let events = rig.domain().events().unwrap();
    let link_events: Vec<_> = events
        .iter()
        .filter(|e| e.kind == "TaskLinkChanged")
        .collect();
    assert_eq!(link_events.len(), 2);
    let keys: HashSet<String> = link_events[0]
        .payload
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    // contract.json TaskLinkChanged 字段全集。
    assert_eq!(
        keys,
        [
            "eventId",
            "taskId",
            "targetKind",
            "targetId",
            "revision",
            "linked",
            "mark",
            "changeId",
            "actorId",
            "at",
        ]
        .into_iter()
        .map(String::from)
        .collect()
    );
    // 解除显式 linked=false 且省略 mark（serde skip_serializing_if 不适用，
    // null 等价缺席），不能推断解除以外的含义。
    assert_eq!(link_events[1].payload["linked"], false);
    assert!(link_events[1].payload["mark"].is_null());
}

mod guards;
