use super::super::PHASE_PENDING;
use super::{expect_failure, Rig, ACTOR};
use handoff::api::project::{CreateGoal, CreateTask, ReadTask};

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
