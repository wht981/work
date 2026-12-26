use super::{
    assert_failure, ingest_one, query, task_event, task_row, with_test_anchor_scope, EventsDomain,
    Reader, Rig, RowFact, ARCHIVE,
};

#[test]
fn query_validation_rejects_illegal_conditions() {
    let mut rig = Rig::new();
    let mut q = query("q1", "progress", 10);
    q.entry = "Nope".into();
    assert_failure(rig.query(&q, None), "invalid");
    let mut q = query("q1", "progress", 10);
    q.mode = "unknown".into();
    assert_failure(rig.query(&q, None), "invalid");
    for bad in [0, -1, 101] {
        let q = query("q1", "progress", bad);
        assert_failure(rig.query(&q, None), "invalid");
    }
    let mut q = query("q1", "search", 10);
    assert_failure(rig.query(&q, None), "invalid");
    q.term = Some("  ".into());
    assert_failure(rig.query(&q, None), "invalid");
    let mut q = query("q1", "progress", 10);
    q.term = Some("x".into());
    assert_failure(rig.query(&q, None), "invalid");
    let mut q = query("q1", "today", 10);
    assert_failure(rig.query(&q, None), "invalid");
    q.day = Some("2026-02-30".into());
    q.zone = Some("Asia/Shanghai".into());
    assert_failure(rig.query(&q, None), "invalid");
    q.day = Some("2024-02-29".into());
    assert!(rig.query(&q, None).is_ok(), "闰年合法公历日期");
    q.zone = Some("not a zone".into());
    assert_failure(rig.query(&q, None), "invalid");
    let mut q = query("q2", "today", 10);
    q.day = Some("2026-12-25".into());
    q.zone = Some("UTC".into());
    assert!(rig.query(&q, None).is_ok());
}

#[test]
fn query_orders_by_updated_desc_then_row_id_and_filters_entry_permission() {
    let mut rig = Rig::new();
    let rows = vec![
        with_test_anchor_scope(RowFact::new(
            "Task:b",
            "Task",
            "b",
            1,
            "2026-12-25T00:00:02Z",
            "同时间 B",
        )),
        with_test_anchor_scope(RowFact::new(
            "Task:a",
            "Task",
            "a",
            1,
            "2026-12-25T00:00:02Z",
            "同时间 A",
        )),
        with_test_anchor_scope(RowFact::new(
            "Task:c",
            "Task",
            "c",
            1,
            "2026-12-25T00:00:05Z",
            "最新 C",
        )),
    ];
    rig.snap.set_rows(ARCHIVE, "project", "local", "seed", rows);
    rig.ingest(vec![task_event("local", "seed", 1)]).unwrap();
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    let ids: Vec<_> = page.rows.iter().map(|r| r.id.clone()).collect();
    assert_eq!(ids, vec!["Task:c", "Task:a", "Task:b"]);
    // 隐藏行不出现在结果，也没有可区分的占位或错误细节。
    rig.access.hidden.insert("Task:c".into());
    let page = rig.query(&q, None).unwrap();
    let ids: Vec<_> = page.rows.iter().map(|r| r.id.clone()).collect();
    assert_eq!(ids, vec!["Task:a", "Task:b"]);
    // entry 过滤先于匹配/计数。
    let mut q_chat = query("q2", "progress", 10);
    q_chat.entry = "Chat".into();
    rig.access.hidden.clear();
    // 不满足 audience 的行不出现。
    let hidden_entry = with_test_anchor_scope(RowFact::new(
        "Task:h",
        "Task",
        "h",
        1,
        "2026-12-25T00:00:09Z",
        "仅 Chat",
    ))
    .with_audience(&["Chat"]);
    rig.snap
        .set_rows(ARCHIVE, "project", "local", "e-h", vec![hidden_entry]);
    rig.ingest(vec![task_event("local", "e-h", 1)]).unwrap();
    let page = rig.query(&q, None).unwrap();
    assert!(page.rows.iter().all(|r| r.id != "Task:h"));
    // 隐藏对象的历史变化不会通过重新授权/当前过滤泄露（无 remove 事件）。
    let sub = rig
        .subscribe(
            "q1",
            page.page.change_cursor_id.as_ref().unwrap(),
            "sub-hidden",
        )
        .unwrap();
    let _ = sub.id;
    rig.access.hidden.insert("Task:a".into());
    let batch = rig
        .read(&sub.id, page.page.change_cursor_id.as_ref().unwrap())
        .unwrap();
    assert!(batch.changes.is_empty(), "权限隐藏不产生暴露存在性的变化");
}

#[test]
fn search_hidden_summary_never_matches_and_private_text_not_leaked() {
    let mut rig = Rig::new();
    let hidden = task_row(1, "2026-12-25T00:00:01Z", "自动测试通过").hidden_summary();
    ingest_one(&mut rig, &task_event("local", "e1", 1), hidden);
    let mut q = query("q1", "search", 10);
    q.term = Some("自动测试".into());
    let page = rig.query(&q, None).unwrap();
    assert!(page.rows.is_empty(), "隐藏摘要不命中搜索");
    let mut q_all = query("q2", "progress", 10);
    let page = rig.query(&q_all, None).unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].summary, "");
    assert!(!format!("{:?}", page.rows).contains("自动测试"));
    // 公开后重新可见且可搜索。
    let public = task_row(2, "2026-12-25T00:00:02Z", "自动测试通过");
    ingest_one(&mut rig, &task_event("local", "e2", 2), public);
    let page = rig.query(&q, None).unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].revision, 2);
    q_all.limit = 10;
    assert!(rig.query(&q_all, None).unwrap().rows[0]
        .summary
        .contains("自动测试"));
}

#[test]
fn query_modes_today_links_unresolved_progress_members_filter_sources() {
    let mut rig = Rig::new();
    let mut task = with_test_anchor_scope(RowFact::new(
        "Task:due",
        "Task",
        "due",
        1,
        "2026-12-25T00:00:01Z",
        "待办",
    ));
    task.due_day = Some("2026-12-25".into());
    let run = with_test_anchor_scope(RowFact::new(
        "Run:r1",
        "Run",
        "r1",
        1,
        "2026-12-25T00:00:02Z",
        "未核清",
    ));
    let member = with_test_anchor_scope(RowFact::new(
        "Membership:m1",
        "Membership",
        "m1",
        1,
        "2026-12-25T00:00:03Z",
        "参与",
    ));
    rig.snap
        .set_rows(ARCHIVE, "project", "local", "rows", vec![task, run, member]);
    rig.ingest(vec![task_event("local", "rows", 1)]).unwrap();
    let mut q = query("today", "today", 10);
    q.day = Some("2026-12-25".into());
    q.zone = Some("UTC".into());
    let rows = rig.query(&q, None).unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "Task:due");
    let q = query("unresolved", "unresolved", 10);
    let rows = rig.query(&q, None).unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "Run:r1");
    let q = query("progress", "progress", 10);
    let rows = rig.query(&q, None).unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "Task:due");
    let q = query("members", "members", 10);
    let rows = rig.query(&q, None).unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "Membership:m1");
    let q = query("links", "links", 10);
    assert!(rig.query(&q, None).unwrap().rows.is_empty());
}

#[test]
fn n3_today_requires_day_match_even_with_today_mode_tag() {
    let mut rig = Rig::new();
    let mut wrong = with_test_anchor_scope(RowFact::new(
        "Task:wrong",
        "Task",
        "wrong",
        1,
        "2026-12-25T00:00:01Z",
        "错日",
    ))
    .with_modes(&["today"]);
    wrong.due_day = Some("2026-12-24".into());
    let mut right = with_test_anchor_scope(RowFact::new(
        "Task:right",
        "Task",
        "right",
        1,
        "2026-12-25T00:00:02Z",
        "当日",
    ));
    right.due_day = Some("2026-12-25".into());
    rig.snap
        .set_rows(ARCHIVE, "project", "local", "rows", vec![wrong, right]);
    rig.ingest(vec![task_event("local", "rows", 1)]).unwrap();
    let mut q = query("q1", "today", 10);
    q.day = Some("2026-12-25".into());
    q.zone = Some("UTC".into());
    let rows = rig.query(&q, None).unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "Task:right");
}

#[test]
fn view_visible_enforces_row_anchor_and_scope_bindings() {
    let rig = Rig::new();
    let mut domain = EventsDomain::new(&rig.db, &rig.access, &rig.snap);
    domain.set_now(100);
    let reader = Reader::new(ARCHIVE, "u", "local", "s", "p");
    let mut row = with_test_anchor_scope(RowFact::new(
        "rA",
        "Task",
        "tA",
        1,
        "2026-12-25T00:00:00Z",
        "A",
    ));
    row.anchor_id = Some("anchor-pA".into());
    row.scope_id = Some("scope-A".into());
    let mut q = query("qA", "progress", 10);
    q.anchor_id = "anchor-pA".into();
    q.scope_id = "scope-A".into();
    assert!(domain.view_visible(&reader, ARCHIVE, &q, &row));
    let mut q_cross_anchor = q.clone();
    q_cross_anchor.anchor_id = "anchor-ONLY-pB".into();
    assert!(!domain.view_visible(&reader, ARCHIVE, &q_cross_anchor, &row));
    let mut q_cross_scope = q.clone();
    q_cross_scope.scope_id = "scope-OTHER".into();
    assert!(!domain.view_visible(&reader, ARCHIVE, &q_cross_scope, &row));
    let mut none_anchor = row.clone();
    none_anchor.anchor_id = None;
    assert!(
        !domain.view_visible(&reader, ARCHIVE, &q, &none_anchor),
        "row.anchor_id=None must never wildcard a concrete query anchor"
    );
    let mut none_scope = row.clone();
    none_scope.scope_id = None;
    assert!(
        !domain.view_visible(&reader, ARCHIVE, &q, &none_scope),
        "row.scope_id=None must never wildcard a concrete query scope"
    );
    let mut both_none = row.clone();
    both_none.anchor_id = None;
    both_none.scope_id = None;
    assert!(!domain.view_visible(&reader, ARCHIVE, &q, &both_none));
}
