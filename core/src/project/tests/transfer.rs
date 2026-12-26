use super::{expect_failure, Rig, ACTOR};
use handoff::api::project::{ReadTask, TransferTaskLink};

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
