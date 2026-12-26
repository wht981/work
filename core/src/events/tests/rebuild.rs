use super::{
    assert_failure, ingest_one, query, task_event, task_row, with_test_anchor_scope, IngestOutcome,
    QueryView, ReadViewChanges, Reader, Rig, RowFact, RowsRead, SubscribeView, ARCHIVE,
};

#[test]
fn rebuild_atomically_switches_projection_and_closes_query_subscriptions() {
    let mut rig = Rig::new();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "seed",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:old",
            "Task",
            "old",
            1,
            "2026-12-25T00:00:01Z",
            "旧视图",
        ))],
    );
    rig.ingest(vec![task_event("local", "seed", 1)]).unwrap();
    let q1 = query("q1", "progress", 10);
    let q2 = query("q2", "progress", 10);
    let old_page = rig.query(&q1, None).unwrap();
    let old_cursor = old_page.page.change_cursor_id.clone().unwrap();
    let old_sub = rig.subscribe("q1", &old_cursor, "old").unwrap();
    let other_cursor = rig.query(&q2, None).unwrap().page.change_cursor_id.unwrap();
    let other_sub = rig.subscribe("q2", &other_cursor, "other").unwrap();

    // 影子构建：完整新快照在事务内一次性切换；旧视图不能半构建可见。
    rig.snap.projection = RowsRead::Rows(vec![
        with_test_anchor_scope(RowFact::new(
            "Task:new-a",
            "Task",
            "new-a",
            2,
            "2026-12-25T00:00:05Z",
            "新 A",
        )),
        with_test_anchor_scope(RowFact::new(
            "Task:new-b",
            "Task",
            "new-b",
            2,
            "2026-12-25T00:00:04Z",
            "新 B",
        )),
    ]);
    let calls_before = rig.snap.projection_calls.get();
    let fresh = rig.rebuild("q1").unwrap();
    assert_eq!(rig.snap.projection_calls.get(), calls_before + 1);
    assert_eq!(fresh.page.row_ids, vec!["Task:new-a", "Task:new-b"]);
    assert_eq!(fresh.rows.len(), 2);
    assert!(fresh.page.change_cursor_id.is_some());
    assert_eq!(fresh.rows[0].summary, "新 A");
    // 旧订阅关闭、旧游标 reset；同 queryId 新快照看到完整新视图。
    assert_eq!(
        rig.subscription_state(&old_sub.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(rig.read(&old_sub.id, &old_cursor), "closed");
    assert_failure(rig.query(&q1, Some(&old_cursor)), "reset");
    assert_failure(rig.subscribe("q1", &old_cursor, "old-2"), "reset");
    let reread = rig.query(&q1, None).unwrap();
    assert_eq!(reread.rows.len(), 2);
    assert_eq!(reread.rows[0].id, "Task:new-a");
    assert_eq!(reread.rows[1].id, "Task:new-b");
    // 其他查询代次不受影响，其他窗口订阅仍有效（但投影共享刷新）。
    assert_eq!(
        rig.subscription_state(&other_sub.id).unwrap().as_deref(),
        Some("live")
    );
    let _ = rig.read(&other_sub.id, &other_cursor).unwrap();
}

#[test]
fn rebuild_failure_keeps_old_view_and_old_handles_working() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "e1", 1),
        task_row(1, "2026-12-25T00:00:01Z", "旧可用"),
    );
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    let cursor = page.page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.snap.projection = RowsRead::Unavailable("来源离线".into());
    let calls_before = rig.snap.projection_calls.get();
    assert_failure(rig.rebuild("q1"), "unavailable");
    assert_eq!(rig.snap.projection_calls.get(), calls_before + 1);
    // 原视图、游标、订阅保持可用。
    let still = rig.query(&q, None).unwrap();
    assert_eq!(still.rows[0].summary, "旧可用");
    assert_eq!(still.rows.len(), 1);
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("live")
    );
    let batch = rig.read(&sub.id, &cursor).unwrap();
    assert!(batch.changes.is_empty());
    // 快照不完整也保旧。
    rig.snap.projection = RowsRead::Rows(vec![with_test_anchor_scope(RowFact::new(
        "",
        "Task",
        "x",
        1,
        "2026-12-25T00:00:01Z",
        "坏行",
    ))]);
    assert_failure(rig.rebuild("q1"), "reset");
    assert_eq!(rig.query(&q, None).unwrap().rows.len(), 1);
    // 重建未登记查询统一 denied（不区分「无此 query」与「无权」）。
    assert_failure(rig.rebuild("missing"), "denied");
}

#[test]
fn rebuild_auth_denied_zero_snapshot_calls() {
    let mut rig = Rig::new();
    let q = query("q1", "progress", 10);
    rig.query(&q, None).unwrap();
    rig.access.allowed = false;
    let calls_before = rig.snap.total_calls();
    assert_failure(rig.rebuild("q1"), "denied");
    assert_eq!(
        rig.snap.total_calls(),
        calls_before,
        "撤权后重建不得调用快照端口"
    );
    rig.access.allowed = true;
    rig.access.expires_at = 0;
    rig.now = 0;
    assert_failure(rig.rebuild("q1"), "denied");
    assert_eq!(
        rig.snap.total_calls(),
        calls_before,
        "过期等于期限即失效且零外调"
    );
}

#[test]
fn b3_rebuild_is_query_scoped_and_does_not_touch_other_queries_or_readers() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "旧共享行"),
    );
    let q1 = query("q1", "progress", 10);
    let q2 = query("q2", "progress", 10);
    let page1 = rig.query(&q1, None).unwrap();
    let cursor1 = page1.page.change_cursor_id.clone().unwrap();
    let sub1 = rig.subscribe("q1", &cursor1, "s1").unwrap();
    let page2 = rig.query(&q2, None).unwrap();
    let cursor2 = page2.page.change_cursor_id.clone().unwrap();
    let sub2 = rig.subscribe("q2", &cursor2, "s2").unwrap();
    // 另一读者另一查询也拥有独立投影视图。
    let other_reader = Reader::new(ARCHIVE, "other", "local", "design", "review");
    let q3 = query("q3", "progress", 10);
    let action3 = QueryView {
        query_id: "q3".into(),
        page_cursor_id: None,
    };
    let page3 = rig
        .domain()
        .query_view(&other_reader, &action3, &q3)
        .unwrap();
    let cursor3 = page3.page.change_cursor_id.clone().unwrap();
    let sub3 = rig
        .domain()
        .subscribe_view(
            &other_reader,
            &SubscribeView {
                query_id: "q3".into(),
                change_cursor_id: cursor3.clone(),
                request_id: "s3".into(),
            },
        )
        .unwrap();

    rig.snap.projection = RowsRead::Rows(vec![with_test_anchor_scope(RowFact::new(
        "Task:new",
        "Task",
        "new",
        2,
        "2026-12-25T00:00:05Z",
        "仅 q1 重建行",
    ))]);
    let rebuilt = rig.rebuild("q1").unwrap();
    assert_eq!(rebuilt.page.row_ids, vec!["Task:new"]);
    // q1 旧订阅关闭/旧游标 reset；q1 新快照见重建行。
    assert_eq!(
        rig.subscription_state(&sub1.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(rig.read(&sub1.id, &cursor1), "closed");
    assert_failure(rig.query(&q1, Some(&cursor1)), "reset");
    assert_eq!(rig.query(&q1, None).unwrap().rows[0].id, "Task:new");
    // q2 的行、游标与订阅完全不受影响；全局共享投影未被覆盖。
    let q2_after = rig.query(&q2, None).unwrap();
    assert_eq!(q2_after.rows.len(), 1);
    assert_eq!(q2_after.rows[0].id, "Task:t1");
    assert_eq!(q2_after.rows[0].summary, "旧共享行");
    assert_eq!(
        rig.subscription_state(&sub2.id).unwrap().as_deref(),
        Some("live")
    );
    assert!(rig.read(&sub2.id, &cursor2).unwrap().changes.is_empty());
    let q2_again = rig.query(&q2, None).unwrap();
    assert_eq!(q2_again.rows.len(), 1);
    assert_eq!(q2_again.rows[0].id, "Task:t1");
    // 另一读者/另一查询同样不受影响。
    let q3_after = rig
        .domain()
        .query_view(&other_reader, &action3, &q3)
        .unwrap();
    assert_eq!(q3_after.rows.len(), 1);
    assert_eq!(q3_after.rows[0].id, "Task:t1");
    assert_eq!(
        rig.subscription_state(&sub3.id).unwrap().as_deref(),
        Some("live")
    );
    assert!(rig
        .domain()
        .read_view_changes(
            &other_reader,
            &ReadViewChanges {
                subscription_id: sub3.id.clone(),
                change_cursor_id: cursor3,
            },
        )
        .unwrap()
        .changes
        .is_empty());
    // 重复 rebuild 继续只影响 q1，新代次递增并关闭上一代 q1 订阅。
    let fresh1 = rig.query(&q1, None).unwrap();
    let fresh_cursor1 = fresh1.page.change_cursor_id.clone().unwrap();
    let fresh_sub1 = rig.subscribe("q1", &fresh_cursor1, "s1-fresh").unwrap();
    rig.snap.projection = RowsRead::Rows(vec![with_test_anchor_scope(RowFact::new(
        "Task:new2",
        "Task",
        "new2",
        3,
        "2026-12-25T00:00:06Z",
        "二次重建",
    ))]);
    let rebuilt2 = rig.rebuild("q1").unwrap();
    assert_eq!(rebuilt2.page.row_ids, vec!["Task:new2"]);
    assert_eq!(
        rig.subscription_state(&fresh_sub1.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(rig.query(&q1, Some(&fresh_cursor1)), "reset");
    assert_eq!(rig.query(&q2, None).unwrap().rows[0].id, "Task:t1");
}

#[test]
fn n3_rebuild_old_snapshot_never_lowers_global_current_or_allows_rollback() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 5),
        task_row(5, "2026-12-25T00:00:05Z", "rev5"),
    );
    let q1 = query("q1", "progress", 10);
    let q2 = query("q2", "progress", 10);
    let cursor1 = rig.query(&q1, None).unwrap().page.change_cursor_id.unwrap();
    let sub1 = rig.subscribe("q1", &cursor1, "s1").unwrap();
    let _ = rig.query(&q2, None).unwrap();

    // q1 重建返回旧快照 rev1：只影响 q1 查询快照，不得把全局 current 降为 rev1。
    rig.snap.projection = RowsRead::Rows(vec![task_row(1, "2026-12-25T00:00:01Z", "rev1-old")]);
    let rebuilt = rig.rebuild("q1").unwrap();
    assert_eq!(rebuilt.rows[0].revision, 1);
    assert_eq!(rebuilt.rows[0].summary, "rev1-old");
    assert_eq!(
        rig.subscription_state(&sub1.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_eq!(
        rig.query(&q2, None).unwrap().rows[0].revision,
        5,
        "全局投影保持 rev5"
    );
    let current_rev: i64 = {
        let fact: String = rig
            .db
            .query_row(
                "SELECT fact FROM events_current WHERE row_id='Task:t1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&fact).unwrap();
        value["revision"].as_i64().unwrap()
    };
    assert_eq!(current_rev, 5, "重建旧快照不得覆盖全局 current");

    // 迟到的 rev3 事件必须 Stale，不得回退全局或 q2/q1 投影。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "late3",
        vec![task_row(3, "2026-12-25T00:00:03Z", "rev3-late")],
    );
    let out = rig.ingest(vec![task_event("local", "late3", 3)]).unwrap();
    assert_eq!(out, vec![IngestOutcome::Stale]);
    assert_eq!(rig.query(&q2, None).unwrap().rows[0].revision, 5);
    assert_eq!(rig.query(&q2, None).unwrap().rows[0].summary, "rev5");
    assert_eq!(rig.query(&q1, None).unwrap().rows[0].revision, 1);

    // 新修订 rev6 正常接受，并同步到 q1 重建查询快照与 q2。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "new6",
        vec![task_row(6, "2026-12-25T00:00:06Z", "rev6")],
    );
    let out = rig.ingest(vec![task_event("local", "new6", 6)]).unwrap();
    assert!(matches!(out[0], IngestOutcome::Applied { .. }));
    let q2_row = &rig.query(&q2, None).unwrap().rows[0];
    assert_eq!((q2_row.revision, q2_row.summary.as_str()), (6, "rev6"));
    let q1_row = &rig.query(&q1, None).unwrap().rows[0];
    assert_eq!((q1_row.revision, q1_row.summary.as_str()), (6, "rev6"));
}
