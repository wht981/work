//! Public requests must leave neither partial writes nor reusable stale revisions.
use super::{expect_failure, Rig, ACTOR};
use handoff::api::project::{ReadTaskLinks, SetTaskDependency, TransferTaskLink};

#[test]
fn removed_pair_cannot_be_revived_by_a_stale_writer() {
    let rig = Rig::new();
    let task = rig.create_task("task", "check", true);
    let change = |request: &str, revision, linked| {
        rig.set_link(
            request,
            &task.id,
            "Chat",
            "left",
            revision,
            linked,
            linked.then_some("assigned"),
        )
    };
    assert_eq!(change("add", 0, true).unwrap(), 1);
    assert_eq!(change("unlink", 1, false).unwrap(), 2);
    let before = rig.dump();
    expect_failure(change("stale", 1, true), "conflict");
    assert_eq!(change("add", 0, true).unwrap(), 1);
    assert_eq!(change("unlink", 1, false).unwrap(), 2);
    assert_eq!(rig.dump(), before);
    for task_id in [Some(task.id.clone()), None] {
        let exact = task_id.is_some();
        let back = rig
            .domain()
            .read_task_links(&ReadTaskLinks {
                task_id,
                target_kind: Some("Chat".into()),
                target_id: Some("left".into()),
                mark: None,
                history: true,
            })
            .unwrap();
        assert!(back.links.is_empty());
        if exact {
            assert_eq!(back.pair_revision, Some(2));
        }
        assert_eq!(back.history.len(), 2);
    }
    assert!(rig.link_marks(&task.id).is_empty());
    assert_eq!(change("fresh", 2, true).unwrap(), 3);
}

#[test]
fn unlink_requires_current_prerequisite_and_rolls_back_late_failure() {
    let rig = Rig::new();
    let task = rig.create_task("task", "check", true);
    let pre = rig.create_task("pre", "prepare", true);
    let domain = rig.domain();
    let request = SetTaskDependency {
        request_id: "add".into(),
        task_id: task.id,
        expected_revision: task.revision,
        prerequisite_id: pre.id.clone(),
        prerequisite_revision: pre.revision,
        scope: "publish".into(),
        linked: true,
        condition: Some("ready".into()),
    };
    let linked = domain.set_task_dependency(ACTOR, &request).unwrap();
    let changed = rig.start("begin", &pre).unwrap();
    let mut unlink = SetTaskDependency {
        request_id: "unlink".into(),
        expected_revision: linked.revision,
        linked: false,
        condition: None,
        ..request
    };
    let before = rig.dump();
    expect_failure(domain.set_task_dependency(ACTOR, &unlink), "conflict");
    assert_eq!(rig.dump(), before);
    unlink.prerequisite_revision = changed.revision;
    rig.db.execute_batch("CREATE TEMP TRIGGER stop_record BEFORE INSERT ON project_requests BEGIN SELECT RAISE(ABORT, 'failed receipt'); END;").unwrap();
    expect_failure(domain.set_task_dependency(ACTOR, &unlink), "unknown");
    assert_eq!(rig.dump(), before);
    rig.db.execute_batch("DROP TRIGGER stop_record").unwrap();
    let done = domain.set_task_dependency(ACTOR, &unlink).unwrap();
    assert_eq!(done.revision, linked.revision + 1);
    let after = rig.dump();
    assert_eq!(domain.set_task_dependency(ACTOR, &unlink).unwrap(), done);
    assert_eq!(rig.dump(), after);
}

#[test]
fn transfer_second_event_failure_rolls_back_both_endpoints() {
    let rig = Rig::new();
    let task = rig.create_task("task", "check", true);
    rig.set_link("first", &task.id, "Chat", "left", 0, true, Some("assigned"))
        .unwrap();
    let request = TransferTaskLink {
        request_id: "move".into(),
        task_id: task.id,
        from_kind: "Chat".into(),
        from_id: "left".into(),
        to_kind: "Chat".into(),
        to_id: "right".into(),
        from_revision: 1,
        to_revision: 0,
    };
    let before = rig.dump();
    rig.db
        .execute_batch(
            "CREATE TEMP TRIGGER stop_right BEFORE INSERT ON project_events
        WHEN NEW.kind='TaskLinkChanged' AND json_extract(NEW.payload,'$.targetId')='right'
        BEGIN SELECT RAISE(ABORT, 'failed event'); END;",
        )
        .unwrap();
    expect_failure(rig.domain().transfer_task_link(ACTOR, &request), "unknown");
    assert_eq!(rig.dump(), before);
    rig.db.execute_batch("DROP TRIGGER stop_right").unwrap();
    assert_eq!(
        rig.domain().transfer_task_link(ACTOR, &request).unwrap(),
        (2, 1)
    );
    let committed = rig.dump();
    assert_eq!(
        rig.domain().transfer_task_link(ACTOR, &request).unwrap(),
        (2, 1)
    );
    assert_eq!(rig.dump(), committed);
}
