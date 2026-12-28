use super::{Rig, ACTOR};
use handoff::api::project::{ReadTask, SetTaskDependency, Task};

fn link(rig: &Rig, before: &Task, after: &Task) -> Task {
    rig.domain()
        .set_task_dependency(
            ACTOR,
            &SetTaskDependency {
                request_id: format!("{}-{}", before.id, after.id),
                task_id: after.id.clone(),
                expected_revision: after.revision,
                prerequisite_id: before.id.clone(),
                prerequisite_revision: before.revision,
                scope: "publish".into(),
                condition: Some("完成".into()),
                linked: true,
            },
        )
        .unwrap()
}

fn waiting(rig: &Rig, task: &Task) -> Vec<String> {
    rig.domain()
        .read_task(&ReadTask {
            task_id: Some(task.id.clone()),
            goal_id: None,
            include_archived: true,
        })
        .unwrap()[0]
        .waiting
        .iter()
        .map(|w| w.prerequisite_id.clone())
        .collect()
}

#[test]
fn withdrawn_acceptance_reblocks_successor_without_reopening_task() {
    let mut rig = Rig::new();
    let a = rig.create_task("a", "A", true);
    let b = link(&rig, &a, &rig.create_task("b", "B", false));
    rig.delivery = rig
        .delivery
        .with_delivery("report", 1, "v1", &[&a.id], "交还条件")
        .accept("report", &a.id, "v1");
    let active = rig.start("start", &a).unwrap();
    let review = rig.submit("submit", &active, "report", "v1").unwrap();
    rig.change("complete", &review, "complete").unwrap();
    let original = rig.dump();
    let read = |r: &Rig| {
        r.domain()
            .ready_tasks(std::slice::from_ref(&b.id), "publish")
            .unwrap()
    };
    assert!(waiting(&rig, &b).is_empty());
    let accepted = read(&rig);
    assert_eq!(accepted.ready, [b.id.clone()]);
    rig.delivery.accepted.clear();
    assert_eq!(waiting(&rig, &b), [a.id]);
    let revoked = read(&rig);
    assert_eq!(revoked.graph_revision, accepted.graph_revision);
    assert!(revoked.ready.is_empty());
    assert_eq!(revoked.blocked[&b.id].waiting.len(), 1);
    assert_eq!(rig.dump(), original);
}

fn complete(rig: &mut Rig, task: &Task) -> Task {
    let active = rig.start(&format!("start-{}", task.id), task).unwrap();
    let id = format!("report-{}", task.id);
    rig.delivery =
        std::mem::take(&mut rig.delivery).with_delivery(&id, 1, "v1", &[&task.id], "交还条件");
    let review = rig
        .submit(&format!("submit-{}", task.id), &active, &id, "v1")
        .unwrap();
    rig.change(&format!("complete-{}", task.id), &review, "complete")
        .unwrap()
}

#[test]
fn diamond_requires_both_branches_and_leaves_isolated_task_ready() {
    let mut rig = Rig::new();
    let a = rig.create_task("a", "A", false);
    let b = link(&rig, &a, &rig.create_task("b", "B", false));
    let c = link(&rig, &a, &rig.create_task("c", "C", false));
    let d = link(&rig, &c, &link(&rig, &b, &rig.create_task("d", "D", false)));
    let e = rig.create_task("e", "E", false);
    let ids = [&e, &d, &c, &b, &a, &a].map(|t| t.id.clone());
    let ready = |r: &Rig| {
        let before = r.db.total_changes();
        let result = r.domain().ready_tasks(&ids, "publish").unwrap();
        assert_eq!(r.db.total_changes(), before);
        result.ready
    };
    assert_eq!(ready(&rig), [a.id.clone(), e.id.clone()]);
    assert_eq!(
        rig.domain().ready_tasks(&ids, "draft").unwrap().ready.len(),
        5
    );
    assert_eq!(waiting(&rig, &d), [b.id.clone(), c.id.clone()]);
    complete(&mut rig, &a);
    assert_eq!(ready(&rig), [b.id.clone(), c.id.clone(), e.id.clone()]);
    complete(&mut rig, &c);
    assert_eq!(ready(&rig), [b.id.clone(), e.id.clone()]);
    assert_eq!(waiting(&rig, &d), [b.id.clone()]);
    let done = complete(&mut rig, &b);
    assert_eq!(ready(&rig), [d.id.clone(), e.id.clone()]);
    rig.change("reopen", &done, "reopen").unwrap();
    assert_eq!(ready(&rig), [b.id, e.id]);
}

#[test]
fn failed_or_paused_branch_does_not_freeze_neighbors_or_release_join() {
    use handoff::api::project::ChangeTask;
    let rig = Rig::new();
    let b = rig.create_task("b", "B", false);
    let c = rig.create_task("c", "C", false);
    let d = link(&rig, &c, &link(&rig, &b, &rig.create_task("d", "D", false)));
    let mut request = ChangeTask {
        request_id: "pause".into(),
        task_id: b.id.clone(),
        expected_revision: b.revision,
        intent: "pause".into(),
        reason: Some("检查失败".into()),
        basis_id: None,
        basis_revision: None,
        version: None,
    };
    let paused = rig.domain().change_task(ACTOR, &request).unwrap();
    let ids = [b.id.clone(), c.id.clone(), d.id.clone()];
    let read = || rig.domain().ready_tasks(&ids, "publish").unwrap();
    assert!(read().blocked[&b.id].paused);
    request.intent = "cancel".into();
    request.request_id = "cancel".into();
    request.expected_revision = paused.revision;
    rig.domain().change_task(ACTOR, &request).unwrap();
    let result = read();
    assert_eq!(result.ready, [c.id.clone()]);
    assert_eq!(
        result.blocked[&b.id].blocking_phase.as_deref(),
        Some("cancelled")
    );
    assert!(matches!(&result.blocked[&d.id].waiting[..],
        [x, y] if x.prerequisite_id == b.id &&
        y.prerequisite_id == c.id && x.condition == "完成" && x.scope == "publish"));
    rig.change("archive", &c, "archive").unwrap();
    assert!(read().blocked[&c.id].archived);
    assert!(read().ready.is_empty());
}

#[test]
fn unknown_or_superseded_delivery_reblocks_only_its_scope() {
    let mut rig = Rig::new();
    let a = rig.create_task("a", "A", false);
    let b = link(&rig, &a, &rig.create_task("b", "B", false));
    let done = complete(&mut rig, &a);
    let read = |r: &Rig, scope| {
        r.domain()
            .ready_tasks(std::slice::from_ref(&b.id), scope)
            .unwrap()
    };
    let original = read(&rig, "publish");
    assert_eq!(original.ready, [b.id.clone()]);
    rig.delivery.fail = Some(super::PortFail::Unavailable);
    assert!(read(&rig, "publish").ready.is_empty());
    assert_eq!(read(&rig, "draft").ready, [b.id.clone()]);
    rig.delivery.fail = None;
    let id = done.delivery_id.unwrap();
    rig.delivery.deliveries.get_mut(&id).unwrap().1 = "v2".into();
    let stale = read(&rig, "publish");
    assert_eq!(stale.graph_revision, original.graph_revision);
    assert!(stale.ready.is_empty());
    assert_eq!(waiting(&rig, &b), [a.id]);
}

#[test]
fn returned_review_allows_retake_but_keeps_successor_waiting() {
    use handoff::api::project::ChangeTask;
    let mut rig = Rig::new();
    let a = rig.create_task("a", "A", true);
    let b = link(&rig, &a, &rig.create_task("b", "B", false));
    rig.delivery = rig
        .delivery
        .with_delivery("report", 1, "v1", &[&a.id], "交还条件");
    rig.delivery.returned.insert("decision".into());
    let ids = [a.id.clone(), b.id];
    let ready = || rig.domain().ready_tasks(&ids, "publish").unwrap().ready;
    let active = rig.start("start", &a).unwrap();
    assert!(ready().is_empty());
    let review = rig.submit("submit", &active, "report", "v1").unwrap();
    assert!(ready().is_empty());
    let returned = rig
        .domain()
        .change_task(
            ACTOR,
            &ChangeTask {
                request_id: "return".into(),
                task_id: a.id.clone(),
                expected_revision: review.revision,
                intent: "return".into(),
                reason: Some("需返工".into()),
                basis_id: Some("decision".into()),
                basis_revision: None,
                version: None,
            },
        )
        .unwrap();
    assert_eq!(ready(), [a.id]);
    rig.start("retake", &returned).unwrap();
    assert!(ready().is_empty());
}
