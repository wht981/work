use super::{expect_failure, Rig, ACTOR};
use handoff::api::project::{ReadProject, SetProjectLink};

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
