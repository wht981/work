use super::{
    assert_failure, ingest_one, query, task_event, task_row, QueryView, ReadViewChanges,
    RebuildView, Rig,
};

#[test]
fn n3_query_level_denial_same_code_as_missing_ledger_handle() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub_a = rig.subscribe("q1", &cursor, "a").unwrap();
    let sub_b = rig.subscribe("q1", &cursor, "b").unwrap();
    let sub_c = rig.subscribe("q1", &cursor, "c").unwrap();
    // grant(None) 允许，但 query 级范围不足拒绝；存在与不存在的 handle 同码 denied。
    rig.access.deny_query = Some("q1".into());
    assert_failure(rig.subscribe("q1", &cursor, "probe-exist"), "denied");
    assert_failure(
        rig.subscribe("q-missing", &cursor, "probe-missing"),
        "denied",
    );
    assert_failure(rig.read(&sub_a.id, &cursor), "denied");
    let read_missing = ReadViewChanges {
        subscription_id: "sub-unknown".into(),
        change_cursor_id: "cur-unknown".into(),
    };
    assert_failure(
        rig.domain()
            .read_view_changes(&rig.reader.clone(), &read_missing),
        "denied",
    );
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), &sub_b.id),
        "denied",
    );
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), "sub-unknown"),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), &sub_c.id),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), "sub-unknown"),
        "denied",
    );
}

#[test]
fn f1_query_level_denial_closes_query_subscriptions_once_and_uniform_denied() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q1 = query("q1", "progress", 10);
    let q2 = query("q2", "progress", 10);
    let cursor1 = rig.query(&q1, None).unwrap().page.change_cursor_id.unwrap();
    let sub1 = rig.subscribe("q1", &cursor1, "s1").unwrap();
    let cursor2 = rig.query(&q2, None).unwrap().page.change_cursor_id.unwrap();
    let sub2 = rig.subscribe("q2", &cursor2, "s2").unwrap();
    let subs_before = rig.table_count("events_subscriptions");
    let reqs_before = rig.table_count("events_requests");
    let calls_before = rig.snap.projection_calls.get();

    // RebuildView 查询级拒绝：关闭该查询订阅（一次性写），零快照调用。
    rig.access.deny_query = Some("q1".into());
    let total0 = rig.db.total_changes();
    assert_failure(
        rig.domain().rebuild_view(
            &rig.reader.clone(),
            &RebuildView {
                query_id: "q1".into(),
            },
        ),
        "denied",
    );
    let total1 = rig.db.total_changes();
    assert_eq!(total1 - total0, 1, "只关闭 q1 的 live 订阅一次");
    assert_eq!(
        rig.subscription_state(&sub1.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_eq!(
        rig.subscription_state(&sub2.id).unwrap().as_deref(),
        Some("live"),
        "其他查询订阅不受影响"
    );
    assert_eq!(rig.snap.projection_calls.get(), calls_before);
    // 同句柄再次 pause/resume/read、QueryView/SubscribeView 与缺失句柄均 Denied，
    // 且 total_changes 不再增长（一次性迁移后重放只读拒绝）。
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), &sub1.id),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), &sub1.id),
        "denied",
    );
    assert_failure(rig.read(&sub1.id, &cursor1), "denied");
    assert_failure(rig.subscribe("q1", &cursor1, "new-under-deny"), "denied");
    let q1_action = QueryView {
        query_id: "q1".into(),
        page_cursor_id: None,
    };
    assert_failure(
        rig.domain()
            .query_view(&rig.reader.clone(), &q1_action, &q1),
        "denied",
    );
    let missing_read = ReadViewChanges {
        subscription_id: "sub-missing".into(),
        change_cursor_id: "cur-missing".into(),
    };
    assert_failure(
        rig.domain()
            .read_view_changes(&rig.reader.clone(), &missing_read),
        "denied",
    );
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), "sub-missing"),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), "sub-missing"),
        "denied",
    );
    assert_eq!(rig.db.total_changes(), total1, "重放/缺失句柄不再写账本");
    assert_eq!(rig.table_count("events_subscriptions"), subs_before);
    assert_eq!(rig.table_count("events_requests"), reqs_before);

    // QueryView 查询级拒绝：关闭 q2 订阅（一次性写）并 Denied，q1 已 closed 不变。
    rig.access.deny_query = Some("q2".into());
    let total2 = rig.db.total_changes();
    let q2_action = QueryView {
        query_id: "q2".into(),
        page_cursor_id: None,
    };
    assert_failure(
        rig.domain()
            .query_view(&rig.reader.clone(), &q2_action, &q2),
        "denied",
    );
    assert_eq!(rig.db.total_changes() - total2, 1);
    assert_eq!(
        rig.subscription_state(&sub2.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(
        rig.domain()
            .query_view(&rig.reader.clone(), &q2_action, &q2),
        "denied",
    );
    assert_eq!(rig.db.total_changes() - total2, 1, "重复拒绝不重复迁移");
    assert_eq!(rig.table_count("events_subscriptions"), subs_before);
    assert_eq!(rig.table_count("events_requests"), reqs_before);
}

#[test]
fn f1b_pause_resume_query_denial_before_state_and_valid_permission_lifecycle() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let live_sub = rig.subscribe("q1", &cursor, "live").unwrap();
    let closed_sub = rig.subscribe("q1", &cursor, "closed").unwrap();
    rig.cancel(&closed_sub.id).unwrap();
    // 有效权限下：live 暂停/恢复成功；closed→Closed；缺失→Denied。
    rig.domain()
        .pause_view(&rig.reader.clone(), &live_sub.id)
        .unwrap();
    let resumed = rig
        .domain()
        .resume_view(&rig.reader.clone(), &live_sub.id)
        .unwrap();
    assert_eq!(resumed.state, "live");
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), &closed_sub.id),
        "closed",
    );
    assert_failure(
        rig.domain()
            .resume_view(&rig.reader.clone(), &closed_sub.id),
        "closed",
    );
    assert_failure(rig.read(&closed_sub.id, &cursor), "closed");
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), "sub-missing"),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), "sub-missing"),
        "denied",
    );
    assert_failure(rig.read("sub-missing", &cursor), "denied");

    // 查询级拒绝：先授权后状态，live 句柄 pause 返回 Denied 并关闭查询订阅；
    // 随后 closed 句柄 pause/resume/read 以及缺失句柄全部 Denied（非 Closed）。
    rig.access.deny_query = Some("q1".into());
    let total0 = rig.db.total_changes();
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), &live_sub.id),
        "denied",
    );
    let total1 = rig.db.total_changes();
    assert_eq!(total1 - total0, 1);
    assert_eq!(
        rig.subscription_state(&live_sub.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), &live_sub.id),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), &live_sub.id),
        "denied",
    );
    assert_failure(rig.read(&live_sub.id, &cursor), "denied");
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), &closed_sub.id),
        "denied",
    );
    assert_failure(
        rig.domain()
            .resume_view(&rig.reader.clone(), &closed_sub.id),
        "denied",
    );
    assert_failure(rig.read(&closed_sub.id, &cursor), "denied");
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), "sub-missing"),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), "sub-missing"),
        "denied",
    );
    assert_failure(rig.read("sub-missing", &cursor), "denied");
    assert_eq!(rig.db.total_changes(), total1, "后续拒绝不再写账本");
}
