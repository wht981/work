use super::super::{init, store, Failure};
use super::{expect_failure, Rig, ACTOR};
use handoff::api::project::{ChangeProject, CreateProject, ReadProject};
use rusqlite::Connection;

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
fn blank_filter_never_falls_back_to_another_project_or_the_list() {
    let rig = Rig::new();
    let project = rig.create_project("first", "候选");
    for (id, name) in [
        (Some("  "), None),
        (Some("\t"), Some("候选")),
        (None, Some(" ")),
        (Some(project.id.as_str()), Some(" ")),
    ] {
        expect_failure(
            rig.domain().read_project(&ReadProject {
                project_id: id.map(str::to_owned),
                name: name.map(str::to_owned),
                include_archived: true,
            }),
            "invalid",
        );
    }
}

#[test]
fn ambiguous_name_does_not_probe_chat_links_until_selection() {
    use super::super::{EndpointAccessPort, ProjectDomain};
    use handoff::api::project::SetProjectLink;
    use std::cell::Cell;

    struct Probe(Cell<usize>);
    impl EndpointAccessPort for Probe {
        fn visible(&self, kind: &str, id: &str) -> bool {
            assert_eq!((kind, id), ("Chat", "chat"));
            self.0.set(self.0.get() + 1);
            true
        }
        fn writable(&self, _: &str, _: &str) -> bool {
            panic!("read only")
        }
    }
    let mut rig = Rig::new();
    rig.catalog = rig.catalog.with("Chat", "chat", 1, "active");
    let first = rig.create_project("first", "设计");
    rig.create_project("second", "设计");
    rig.domain()
        .set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "link".into(),
                project_id: first.id.clone(),
                expected_revision: first.revision,
                target_kind: "Chat".into(),
                target_id: "chat".into(),
                target_revision: 1,
                linked: true,
            },
        )
        .unwrap();

    let probe = Probe(Cell::new(0));
    let domain = ProjectDomain::new(&rig.db, &probe, &rig.catalog, &rig.delivery);
    let mut query = ReadProject {
        project_id: None,
        name: Some(" 设计 ".into()),
        include_archived: false,
    };
    expect_failure(domain.read_project(&query), "ambiguous");
    assert_eq!(probe.0.get(), 0);
    query.project_id = Some(first.id);
    assert_eq!(domain.read_project(&query).unwrap()[0].links.len(), 1);
    assert_eq!(probe.0.get(), 1);
}

#[test]
fn skipped_archive_update_cannot_publish_a_revision_or_receipt() {
    let rig = Rig::new();
    let project = rig.create_project("first", "设计");
    let req = ChangeProject {
        request_id: "archive".into(),
        project_id: project.id,
        expected_revision: project.revision,
        intent: "archive".into(),
        name: None,
    };
    rig.db
        .execute_batch(
            "CREATE TEMP TRIGGER skip_archive BEFORE UPDATE ON project_projects
         BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
    let before = rig.dump();
    expect_failure(rig.domain().change_project(ACTOR, &req), "conflict");
    assert_eq!(rig.dump(), before);
}

#[test]
fn unavailable_source_is_hidden_without_destroying_its_link() {
    use handoff::api::project::SetProjectLink;

    let mut rig = Rig::new();
    rig.catalog = rig.catalog.with("Source", "s", 2, "available");
    let project = rig
        .domain()
        .create_project(
            ACTOR,
            &CreateProject {
                request_id: "create".into(),
                name: "项目".into(),
                source_id: Some("s".into()),
                source_revision: Some(2),
            },
        )
        .unwrap();
    let query = ReadProject {
        project_id: Some(project.id.clone()),
        name: None,
        include_archived: true,
    };
    let original = rig.domain().read_project(&query).unwrap().remove(0);
    assert_eq!(original.links.len(), 1);
    let before = rig.dump();
    rig.catalog = Default::default();
    assert!(rig.domain().read_project(&query).unwrap()[0]
        .links
        .is_empty());
    rig.catalog = rig.catalog.with("Source", "s", 2, "available");
    assert_eq!(
        rig.domain().read_project(&query).unwrap()[0].links,
        original.links
    );
    rig.catalog = rig.catalog.with("Source", "s", 3, "revoked");
    assert!(rig.domain().read_project(&query).unwrap()[0]
        .links
        .is_empty());
    assert_eq!(rig.dump(), before);
    let unlink = SetProjectLink {
        request_id: "unlink".into(),
        project_id: project.id,
        expected_revision: project.revision,
        target_kind: "Source".into(),
        target_id: "s".into(),
        target_revision: 3,
        linked: false,
    };
    assert!(
        rig.domain()
            .set_project_link(ACTOR, &unlink)
            .unwrap()
            .changed
    );
    rig.catalog = rig.catalog.with("Source", "s", 4, "available");
    assert!(rig.domain().read_project(&query).unwrap()[0]
        .links
        .is_empty());
}

#[test]
fn skipped_project_or_source_insert_never_creates_a_partial_project() {
    for table in ["project_projects", "project_links"] {
        let mut rig = Rig::new();
        rig.catalog = rig.catalog.with("Source", "s", 1, "available");
        rig.db
            .execute_batch(&format!(
                "CREATE TEMP TRIGGER skip_insert BEFORE INSERT ON {table}
             BEGIN SELECT RAISE(IGNORE); END;"
            ))
            .unwrap();
        let before = rig.dump();
        let request = CreateProject {
            request_id: "create".into(),
            name: "设计".into(),
            source_id: Some("s".into()),
            source_revision: Some(1),
        };
        expect_failure(rig.domain().create_project(ACTOR, &request), "unknown");
        assert_eq!(rig.dump(), before);
    }
}
