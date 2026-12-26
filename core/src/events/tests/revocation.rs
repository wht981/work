use super::{
    assert_failure, ingest_one, query, task_event, task_row, with_test_anchor_scope, QueryView,
    ReadViewChanges, Reader, Rig, RowFact, SubscribeView, ARCHIVE,
};

#[test]
fn revocation_blocks_everything_and_zero_snapshot_reads() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "u", 1),
        task_row(1, "2026-12-25T00:00:01Z", "复检未核清"),
    );
    let q = query("q1", "progress", 1);
    let page = rig.query(&q, None).unwrap();
    let cursor = page.page.change_cursor_id.clone().unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "v",
        vec![task_row(2, "2026-12-25T00:00:02Z", "已受理")],
    );
    rig.ingest(vec![task_event("local", "v", 2)]).unwrap();
    let pending = rig.read(&sub.id, &cursor).unwrap();

    // 分页：第一页非末页，撤回阅读权。
    let mut q_pages = query("q-pages", "progress", 1);
    q_pages.limit = 1;
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "p2",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:p2",
            "Task",
            "p2",
            1,
            "2026-12-25T00:00:03Z",
            "P2",
        ))],
    );
    rig.ingest(vec![task_event("local", "p2", 1)]).unwrap();
    let first_page = rig.query(&q_pages, None).unwrap();
    let old_page_cursor = first_page.page.page_cursor_id.clone().unwrap();

    let calls_before = rig.snap.total_calls();
    rig.access.revision = 11;
    rig.access.allowed = false;
    // 撤权后：旧订阅读、旧游标次页、重建全部拒绝，快照端口调用增量为 0。
    assert_failure(rig.read(&sub.id, &pending.batch.from_cursor_id), "denied");
    assert_failure(rig.query(&q_pages, Some(&old_page_cursor)), "denied");
    assert_failure(rig.rebuild("q1"), "denied");
    assert_failure(rig.query(&q, None), "denied");
    assert_failure(rig.subscribe("q1", &cursor, "again"), "denied");
    assert_eq!(
        rig.snap.total_calls(),
        calls_before,
        "撤权后快照端口调用严格为 0"
    );
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );

    // 重新授权（授权修订递增）：旧页游标、旧 change 游标、旧订阅句柄全部失效。
    rig.access.allowed = true;
    rig.access.revision = 12;
    assert_failure(rig.query(&q_pages, Some(&old_page_cursor)), "reset");
    assert_failure(rig.query(&q_pages, Some(&old_page_cursor)), "reset");
    assert_failure(rig.subscribe("q1", &cursor, "again-2"), "reset");
    assert_failure(rig.read(&sub.id, &cursor), "closed");
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );
    // 必须拉新快照 + 新游标/新订阅；只显示最新状态。
    let q_all = query("q-all", "progress", 10);
    let fresh = rig.query(&q_all, None).unwrap();
    let fresh_cursor = fresh.page.change_cursor_id.unwrap();
    let fresh_sub = rig.subscribe("q-all", &fresh_cursor, "fresh").unwrap();
    let accepted = fresh.rows.iter().find(|r| r.id == "Task:t1").unwrap();
    assert_eq!(accepted.summary, "已受理");
    assert_eq!(accepted.revision, 2);
    assert_eq!(fresh.rows.len(), 2);
    assert_eq!(
        rig.subscription_state(&fresh_sub.id).unwrap().as_deref(),
        Some("live")
    );
    // 新订阅从新快照起不重放旧事件。
    let empty = rig.read(&fresh_sub.id, &fresh_cursor).unwrap();
    assert!(empty.changes.is_empty());
}

#[test]
fn b2_revoked_or_expired_caller_gets_uniform_denied_without_ledger_oracle() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    let missing_q = query("q-missing", "progress", 10);
    let action_missing = QueryView {
        query_id: "q-missing".into(),
        page_cursor_id: None,
    };
    let missing_sub_action = ReadViewChanges {
        subscription_id: "sub-missing".into(),
        change_cursor_id: "cur-missing".into(),
    };

    for (mode, revoke) in [("allowed", true), ("expired", false)] {
        if revoke {
            rig.access.allowed = false;
        } else {
            rig.now = rig.access.expires_at;
        }
        // QueryView 存在 vs 不存在 query 返回同一 denied（不能探出存在性）。
        assert_failure(
            rig.domain()
                .query_view(&rig.reader.clone(), &action_missing, &missing_q),
            "denied",
        );
        let existing_action = QueryView {
            query_id: "q1".into(),
            page_cursor_id: None,
        };
        assert_failure(
            rig.domain()
                .query_view(&rig.reader.clone(), &existing_action, &q),
            "denied",
        );
        // SubscribeView 存在 query（带有效游标）vs 不存在 query 同样 denied。
        assert_failure(rig.subscribe("q1", &cursor, "probe-existing"), "denied");
        assert_failure(
            rig.subscribe("q-missing", &cursor, "probe-missing"),
            "denied",
        );
        // ReadViewChanges 存在订阅/游标 vs 不存在同样 denied。
        assert_failure(rig.read(&sub.id, &cursor), "denied");
        let _ = &missing_sub_action;
        let read_missing = ReadViewChanges {
            subscription_id: "sub-missing".into(),
            change_cursor_id: "cur-missing".into(),
        };
        assert_failure(
            rig.domain()
                .read_view_changes(&rig.reader.clone(), &read_missing),
            "denied",
        );
        // pause/resume 存在 vs 不存在同样 denied。
        assert_failure(
            rig.domain().pause_view(&rig.reader.clone(), &sub.id),
            "denied",
        );
        assert_failure(
            rig.domain().pause_view(&rig.reader.clone(), "sub-missing"),
            "denied",
        );
        assert_failure(
            rig.domain().resume_view(&rig.reader.clone(), &sub.id),
            "denied",
        );
        assert_failure(
            rig.domain().resume_view(&rig.reader.clone(), "sub-missing"),
            "denied",
        );
        let _ = mode;
        if revoke {
            rig.access.allowed = true;
            rig.access.revision += 1;
        } else {
            rig.now = 0;
        }
    }
}

#[test]
fn n1_unverified_identity_denied_with_zero_side_effects() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("live")
    );
    let subs_before = rig.table_count("events_subscriptions");
    let req_before = rig.table_count("events_requests");

    // 身份不可验证：所有动作直接 denied，且不得关闭/改写任何订阅或请求台账。
    rig.access.identity_verified = false;
    assert_failure(rig.subscribe("q1", &cursor, "forged-1"), "denied");
    rig.access.allowed = false;
    assert_failure(rig.read(&sub.id, &cursor), "denied");
    assert_failure(
        rig.domain().pause_view(&rig.reader.clone(), &sub.id),
        "denied",
    );
    assert_failure(
        rig.domain().resume_view(&rig.reader.clone(), &sub.id),
        "denied",
    );
    assert_failure(rig.subscribe("q-missing", &cursor, "forged-2"), "denied");
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("live"),
        "身份未验证不得关闭订阅"
    );
    assert_eq!(rig.table_count("events_subscriptions"), subs_before);
    assert_eq!(rig.table_count("events_requests"), req_before);

    // 身份恢复后原订阅仍可正常使用。
    rig.access.identity_verified = true;
    rig.access.allowed = true;
    assert!(rig.read(&sub.id, &cursor).unwrap().changes.is_empty());
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("live")
    );
    // 对照：身份可验证但撤权时关闭订阅并 denied（既有行为保持）。
    rig.access.allowed = false;
    assert_failure(rig.read(&sub.id, &cursor), "denied");
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );
}

#[test]
fn f2_queryview_and_rebuild_use_precheck_and_close_only_matching_principal_subs() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q1 = query("q1", "progress", 10);
    let cursor1 = rig.query(&q1, None).unwrap().page.change_cursor_id.unwrap();
    let sub1 = rig.subscribe("q1", &cursor1, "s1").unwrap();
    // 另一主体及其 own query/sub 不受影响。
    let other = Reader::new(ARCHIVE, "other", "local", "design", "review");
    let q_other = query("q-other", "progress", 10);
    let page_other = rig
        .domain()
        .query_view(
            &other,
            &QueryView {
                query_id: "q-other".into(),
                page_cursor_id: None,
            },
            &q_other,
        )
        .unwrap();
    let cursor_other = page_other.page.change_cursor_id.unwrap();
    let sub_other = rig
        .domain()
        .subscribe_view(
            &other,
            &SubscribeView {
                query_id: "q-other".into(),
                change_cursor_id: cursor_other,
                request_id: "other".into(),
            },
        )
        .unwrap();

    // 撤权：QueryView 入口也走 precheck_reader，关闭同主体订阅但不影响他人。
    rig.access.allowed = false;
    let q1_action = QueryView {
        query_id: "q1".into(),
        page_cursor_id: None,
    };
    assert_failure(
        rig.domain()
            .query_view(&rig.reader.clone(), &q1_action, &q1),
        "denied",
    );
    assert_eq!(
        rig.subscription_state(&sub1.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_eq!(
        rig.subscription_state(&sub_other.id).unwrap().as_deref(),
        Some("live"),
        "其他主体订阅不因撤权关闭"
    );

    // 过期：RebuildView 入口也走 precheck_reader，拒绝零快照且关闭同主体订阅。
    let mut rig2 = Rig::new();
    ingest_one(
        &mut rig2,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    rig2.access.expires_at = 10;
    rig2.now = 0;
    let c = rig2
        .query(&q1, None)
        .unwrap()
        .page
        .change_cursor_id
        .unwrap();
    let s = rig2.subscribe("q1", &c, "s").unwrap();
    let other2 = Reader::new(ARCHIVE, "other", "local", "design", "review");
    let page_o2 = rig2
        .domain()
        .query_view(
            &other2,
            &QueryView {
                query_id: "q-other".into(),
                page_cursor_id: None,
            },
            &q_other,
        )
        .unwrap();
    let so2 = rig2
        .domain()
        .subscribe_view(
            &other2,
            &SubscribeView {
                query_id: "q-other".into(),
                change_cursor_id: page_o2.page.change_cursor_id.unwrap(),
                request_id: "o2".into(),
            },
        )
        .unwrap();
    rig2.now = 10; // 等于期限即失效
    let calls_before = rig2.snap.projection_calls.get();
    assert_failure(rig2.rebuild("q1"), "denied");
    assert_eq!(
        rig2.snap.projection_calls.get(),
        calls_before,
        "撤权/过期零快照调用"
    );
    assert_eq!(
        rig2.subscription_state(&s.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_eq!(
        rig2.subscription_state(&so2.id).unwrap().as_deref(),
        Some("live")
    );
}
