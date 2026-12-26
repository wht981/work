use super::{expect_failure, Rig, ACTOR};
use handoff::api::project::{ReadTaskLinks, TransferTaskLink};
use std::collections::HashSet;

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
