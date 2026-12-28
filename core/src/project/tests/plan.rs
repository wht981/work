use super::{expect_failure, Rig, ACTOR};
use crate::project::ProjectDomain;
use handoff::api::project::{CreateTask, ReadTask, SetTaskDependency};

fn draft(key: &str) -> CreateTask {
    CreateTask {
        request_id: key.into(),
        title: "同名任务".into(),
        criteria: "交还条件".into(),
        review_required: false,
        goal_ids: vec![],
        parent_id: None,
        parent_revision: None,
    }
}

fn revision(rig: &Rig) -> i64 {
    rig.domain()
        .ready_tasks(&[], "publish")
        .unwrap()
        .graph_revision
}

#[test]
fn confirmed_manual_split_uses_stable_keys_and_single_receipt() {
    let rig = Rig::new();
    let parent = rig.create_task("parent", "父", false);
    let mut plan = ProjectDomain::task_plan("split", revision(&rig));
    for key in ["A", "B", "C", "D", "E"] {
        plan.drafts.push(CreateTask {
            parent_id: Some(parent.id.clone()),
            parent_revision: Some(parent.revision),
            ..draft(key)
        });
    }
    for (from, to) in [("A", "B"), ("A", "C"), ("B", "D"), ("C", "D")] {
        plan.require(from, to, "publish", "完成");
    }
    let domain = rig.domain();
    let before = rig.db.total_changes();
    domain.validate_plan(&plan).unwrap();
    expect_failure(domain.apply_plan(ACTOR, " ", &plan), "basis");
    assert_eq!(rig.db.total_changes(), before);
    let receipt = domain.apply_plan(ACTOR, "manual-1", &plan).unwrap();
    let ids = &receipt.task_ids;
    let candidates: Vec<_> = ids.values().cloned().collect();
    let snapshot = domain.ready_tasks(&candidates, "publish").unwrap();
    assert_eq!(snapshot.graph_revision, receipt.graph_revision);
    assert_eq!(snapshot.ready, [ids["A"].clone(), ids["E"].clone()]);
    assert_eq!(snapshot.blocked[&ids["D"]].waiting.len(), 2);
    let tree = domain
        .read_task(&ReadTask {
            task_id: Some(parent.id),
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    assert_eq!(tree[0].children, candidates);
    assert_eq!(tree[0].task.revision, parent.revision + 5);
    assert!(candidates.iter().all(|id| rig.link_marks(id).is_empty()));
    assert_eq!(domain.events().unwrap().len(), 1 + 5 * 2 + 4);
    let after = rig.db.total_changes();
    assert_eq!(
        domain.apply_plan(ACTOR, "manual-1", &plan).unwrap(),
        receipt
    );
    expect_failure(domain.apply_plan(ACTOR, "manual-2", &plan), "reused");
    plan.drafts[0].title = "换内容".into();
    expect_failure(domain.apply_plan(ACTOR, "manual-1", &plan), "reused");
    assert_eq!(rig.db.total_changes(), after);
}

#[test]
fn back_edge_checks_hidden_paths_across_scopes_before_first_write() {
    let rig = Rig::new();
    let mut plan = ProjectDomain::task_plan("diamond", 0);
    plan.drafts = ["A", "B", "C", "D", "E"].map(draft).to_vec();
    for (from, to) in [("B", "D"), ("C", "D"), ("A", "C"), ("A", "B")] {
        plan.require(from, to, "publish", "完成");
    }
    let domain = rig.domain();
    let receipt = domain.apply_plan(ACTOR, "confirmed", &plan).unwrap();
    let a = &receipt.task_ids["A"];
    let d = &receipt.task_ids["D"];
    let mut cycle = ProjectDomain::task_plan("back", receipt.graph_revision);
    cycle.existing = vec![a.clone(), d.clone()];
    cycle.drafts.push(draft("new"));
    cycle.require(d, a, "review", "完成");
    let before = (rig.dump(), rig.db.total_changes());
    expect_failure(domain.validate_plan(&cycle), "cycle");
    expect_failure(domain.apply_plan(ACTOR, "confirmed-back", &cycle), "cycle");
    expect_failure(
        domain.set_task_dependency(
            ACTOR,
            &SetTaskDependency {
                request_id: "back-edge".into(),
                task_id: a.clone(),
                expected_revision: 1,
                prerequisite_id: d.clone(),
                prerequisite_revision: 3,
                scope: "review".into(),
                condition: Some("完成".into()),
                linked: true,
            },
        ),
        "cycle",
    );
    assert_eq!((rig.dump(), rig.db.total_changes()), before);
}

#[test]
fn invalid_draft_batch_never_allocates_ids_or_records_partial_edges() {
    let rig = Rig::new();
    let domain = rig.domain();
    let before = (rig.dump(), rig.db.total_changes());
    let mut plan = ProjectDomain::task_plan("invalid", 0);
    plan.drafts = vec![draft("a"), draft("b")];
    plan.require("a", "b", "publish", "完成");
    plan.require("b", "c", "test", "完成");
    expect_failure(domain.apply_plan(ACTOR, "ref", &plan), "target_missing");
    plan.drafts.push(draft(" a "));
    expect_failure(domain.apply_plan(ACTOR, "ref", &plan), "invalid");
    plan.drafts[2] = draft("c");
    plan.require("c", "a", "test", "完成");
    expect_failure(domain.apply_plan(ACTOR, "ref", &plan), "cycle");
    let mut missing = ProjectDomain::task_plan("ghost", 0);
    missing.drafts.push(draft("new"));
    missing.existing.push("task-1".into());
    expect_failure(domain.apply_plan(ACTOR, "ref", &missing), "denied");
    assert_eq!((rig.dump(), rig.db.total_changes()), before);
}

#[test]
fn final_receipt_failure_rolls_back_split_dependencies_and_events() {
    let rig = Rig::new();
    let parent = rig.create_task("parent", "父", false);
    let mut plan = ProjectDomain::task_plan("split", revision(&rig));
    plan.drafts.push(CreateTask {
        parent_id: Some(parent.id.clone()),
        parent_revision: Some(parent.revision),
        ..draft("child")
    });
    plan.existing.push(parent.id.clone());
    plan.require(&parent.id, "child", "publish", "完成");
    let domain = rig.domain();
    let before = rig.dump();
    rig.db
        .execute_batch(
            "CREATE TEMP TRIGGER stop_plan BEFORE INSERT ON project_requests
         WHEN NEW.action = 'ApplyTaskPlan' BEGIN SELECT RAISE(ABORT, 'receipt'); END;",
        )
        .unwrap();
    expect_failure(domain.apply_plan(ACTOR, "ref", &plan), "unknown");
    assert_eq!(rig.dump(), before);
    rig.db.execute_batch("DROP TRIGGER stop_plan").unwrap();
    let receipt = domain.apply_plan(ACTOR, "ref", &plan).unwrap();
    let child = &receipt.task_ids["child"];
    assert_eq!(child, "task-2");
    let ready = domain
        .ready_tasks(std::slice::from_ref(child), "publish")
        .unwrap();
    assert!(ready.ready.is_empty());
    assert_eq!(ready.blocked[child].waiting.len(), 1);
}

#[test]
fn concurrent_plans_on_one_writer_only_commit_one_graph_revision() {
    use std::sync::{Barrier, Mutex};
    // 同一档案只有一个核心连接。两个窗口先各自读图并预检，在屏障后同时提交。
    let writer = Mutex::new(Rig::new());
    let barrier = Barrier::new(2);
    let prepare = |key: &str| {
        let rig = writer.lock().unwrap();
        let mut plan = ProjectDomain::task_plan(key, revision(&rig));
        plan.drafts = vec![draft(key), draft("successor")];
        plan.require(key, "successor", "publish", "完成");
        rig.domain().validate_plan(&plan).unwrap();
        plan
    };
    let left_plan = prepare("left");
    let right_plan = prepare("right");
    let submit = |key: &str, plan| {
        barrier.wait();
        let rig = writer.lock().unwrap();
        let before = rig.dump();
        let result = rig.domain().apply_plan(ACTOR, key, &plan);
        match result {
            Ok(receipt) => Some(receipt),
            Err(error) => {
                assert!(matches!(error, crate::project::Failure::Conflict(_)));
                assert_eq!(rig.dump(), before);
                None
            }
        }
    };
    let winners = std::thread::scope(|scope| {
        let left = scope.spawn(|| submit("left", left_plan));
        let right = scope.spawn(|| submit("right", right_plan));
        [left.join().unwrap(), right.join().unwrap()]
    });
    let receipts: Vec<_> = winners.into_iter().flatten().collect();
    assert_eq!(receipts.len(), 1);
    let rig = writer.lock().unwrap();
    assert_eq!(rig.domain().events().unwrap().len(), 3);
    assert_eq!(revision(&rig), receipts[0].graph_revision);
    let ids = receipts[0].task_ids.values().cloned().collect::<Vec<_>>();
    let result = rig.domain().ready_tasks(&ids, "publish").unwrap();
    assert_eq!(result.ready, ["task-1"]);
    assert_eq!(result.blocked["task-2"].waiting.len(), 1);
}

#[test]
fn single_edge_edit_invalidates_preflight_and_conflicting_condition_is_never_ignored() {
    let rig = Rig::new();
    let a = rig.create_task("a", "A", false);
    let b = rig.create_task("b", "B", false);
    let domain = rig.domain();
    let mut stale = ProjectDomain::task_plan("stale", revision(&rig));
    stale.drafts.push(draft("c"));
    domain.validate_plan(&stale).unwrap();
    let linked = domain
        .set_task_dependency(
            ACTOR,
            &SetTaskDependency {
                request_id: "single".into(),
                task_id: b.id.clone(),
                expected_revision: 1,
                prerequisite_id: a.id.clone(),
                prerequisite_revision: 1,
                scope: "publish".into(),
                condition: Some("完成".into()),
                linked: true,
            },
        )
        .unwrap();
    let before = (rig.dump(), rig.db.total_changes());
    expect_failure(domain.apply_plan(ACTOR, "stale", &stale), "conflict");
    let mut incompatible = ProjectDomain::task_plan("other", revision(&rig));
    incompatible.existing = vec![a.id.clone(), b.id.clone()];
    incompatible.require(&a.id, &b.id, "publish", "已提交");
    expect_failure(domain.apply_plan(ACTOR, "other", &incompatible), "conflict");
    assert_eq!((rig.dump(), rig.db.total_changes()), before);

    let mut same = ProjectDomain::task_plan("same", revision(&rig));
    same.existing = vec![a.id.clone(), b.id.clone()];
    same.require(&a.id, &b.id, "publish", "完成");
    let current = revision(&rig);
    let result = domain.apply_plan(ACTOR, "same", &same).unwrap();
    assert_eq!(result.graph_revision, current);
    assert_eq!(domain.events().unwrap().len(), 3);
    let task = domain
        .read_task(&ReadTask {
            task_id: Some(b.id),
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    assert_eq!(task[0].task, linked);
    assert_eq!(task[0].dependencies.len(), 1);
}
