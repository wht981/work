use super::{
    assert_failure, query, task_event, with_test_anchor_scope, QueryView, Reader, Rig, RowFact,
    ARCHIVE,
};

#[test]
fn paging_snapshot_ties_and_gap_before_subscribe() {
    let mut rig = Rig::new();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "d",
        vec![with_test_anchor_scope(RowFact::new(
            "Decision:d",
            "Task",
            "d",
            1,
            "2026-12-25T00:00:01Z",
            "决定",
        ))],
    );
    rig.ingest(vec![task_event("local", "d", 1)]).unwrap();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "u",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:u",
            "Task",
            "u",
            1,
            "2026-12-25T00:00:02Z",
            "待核",
        ))],
    );
    rig.ingest(vec![task_event("local", "u", 1)]).unwrap();
    let q = query("q1", "progress", 1);
    let first = rig.query(&q, None).unwrap();
    assert_eq!(first.rows.len(), 1);
    assert_eq!(first.rows[0].id, "Task:u");
    let page_cursor = first.page.page_cursor_id.clone().unwrap();
    assert!(first.page.change_cursor_id.is_none());
    let as_of = first.page.as_of.clone();
    // 翻页期间提交新记录：第二页仍属原快照。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "late",
        vec![with_test_anchor_scope(RowFact::new(
            "Delivery:late",
            "Task",
            "late",
            1,
            "2026-12-25T00:00:09Z",
            "迟到 B",
        ))],
    );
    rig.ingest(vec![task_event("local", "late", 1)]).unwrap();
    let second = rig.query(&q, Some(&page_cursor)).unwrap();
    assert_eq!(second.page.as_of, as_of);
    assert_eq!(second.rows.len(), 1);
    assert_eq!(second.rows[0].id, "Decision:d");
    let change_cursor = second.page.change_cursor_id.clone().unwrap();
    assert!(second.page.page_cursor_id.is_none());
    // 页游标不能直接开订阅。
    assert_failure(rig.subscribe("q1", &page_cursor, "bad"), "reset");
    let sub = rig.subscribe("q1", &change_cursor, "open").unwrap();
    let batch = rig.read(&sub.id, &change_cursor).unwrap();
    assert_eq!(batch.changes.len(), 1);
    assert_eq!(batch.changes[0].row_id, "Delivery:late");
    assert_eq!(batch.rows[0].id, "Delivery:late");
    assert!(batch.rows.iter().any(|r| r.summary == "迟到 B"));
    assert_eq!(batch.changes[0].value_id.as_deref(), Some("Delivery:late"));
}

#[test]
fn cursor_binding_rejects_wrong_query_limit_reader_and_kind() {
    let mut rig = Rig::new();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "d",
        vec![
            with_test_anchor_scope(RowFact::new(
                "Task:a",
                "Task",
                "a",
                1,
                "2026-12-25T00:00:01Z",
                "A",
            )),
            with_test_anchor_scope(RowFact::new(
                "Task:b",
                "Task",
                "b",
                1,
                "2026-12-25T00:00:02Z",
                "B",
            )),
        ],
    );
    rig.ingest(vec![task_event("local", "d", 1)]).unwrap();
    let q = query("q1", "progress", 1);
    let first = rig.query(&q, None).unwrap();
    let page_cursor = first.page.page_cursor_id.unwrap();
    // 同 queryId 换条件 → conflict。
    let mut q_changed = q.clone();
    q_changed.limit = 2;
    assert_failure(rig.query(&q_changed, Some(&page_cursor)), "conflict");
    // 新 queryId 使用别查询的页游标 → reset。
    let q2 = query("q2", "progress", 1);
    assert_failure(rig.query(&q2, Some(&page_cursor)), "reset");
    // 页游标用于 change 期望用途错误 → reset。
    let q3 = query("q3", "progress", 2);
    let last = rig.query(&q3, None).unwrap();
    let change_cursor = last.page.change_cursor_id.unwrap();
    assert_failure(rig.query(&q3, Some(&change_cursor)), "reset");
    // 其他主体使用游标 → reset（不泄露）。
    let mut other = Rig::new();
    let _ = &mut other;
    let other_reader = Reader::new(ARCHIVE, "other", "local", "design", "review");
    let action = QueryView {
        query_id: "q1".into(),
        page_cursor_id: Some(page_cursor),
    };
    assert_failure(
        rig.domain().query_view(&other_reader, &action, &q),
        "denied",
    );
}

#[test]
fn query_id_immutable_and_owner_bound() {
    let mut rig = Rig::new();
    let q = query("q1", "progress", 10);
    rig.query(&q, None).unwrap();
    let mut changed = q.clone();
    changed.anchor_id = "other-anchor".into();
    assert_failure(rig.query(&changed, None), "conflict");
    let other_reader = Reader::new(ARCHIVE, "other", "local", "design", "review");
    let action = QueryView {
        query_id: "q1".into(),
        page_cursor_id: None,
    };
    assert_failure(
        rig.domain().query_view(&other_reader, &action, &q),
        "denied",
    );
}

#[test]
fn b1_page_continuation_filters_rows_hidden_after_snapshot() {
    let mut rig = Rig::new();
    let rows = vec![
        with_test_anchor_scope(RowFact::new(
            "Task:r1",
            "Task",
            "r1",
            1,
            "2026-12-25T00:00:03Z",
            "R1 正文",
        )),
        with_test_anchor_scope(RowFact::new(
            "Task:r2",
            "Task",
            "r2",
            1,
            "2026-12-25T00:00:02Z",
            "R2 正文",
        )),
        with_test_anchor_scope(RowFact::new(
            "Task:r3",
            "Task",
            "r3",
            1,
            "2026-12-25T00:00:01Z",
            "R3 正文",
        )),
    ];
    rig.snap.set_rows(ARCHIVE, "project", "local", "seed", rows);
    rig.ingest(vec![task_event("local", "seed", 1)]).unwrap();
    let q = query("q1", "progress", 1);
    let first = rig.query(&q, None).unwrap();
    assert_eq!(first.rows.len(), 1);
    assert_eq!(first.rows[0].id, "Task:r1");
    let page_cursor = first.page.page_cursor_id.clone().unwrap();
    // 首屏之后隐藏下一页对象：续页不得返回被隐藏行或其正文。
    rig.access.hidden.insert("Task:r2".into());
    let second = rig.query(&q, Some(&page_cursor)).unwrap();
    assert!(second.rows.iter().all(|r| r.id != "Task:r2"));
    assert!(!format!("{:?}", second).contains("R2 正文"));
    assert!(second.page.page_cursor_id.is_some(), "后续仍有未取页");
    // 同一页剩余可见行仍可读（下一页返回 r3）。
    let third = rig
        .query(&q, second.page.page_cursor_id.as_deref())
        .unwrap();
    assert_eq!(third.rows.len(), 1);
    assert_eq!(third.rows[0].id, "Task:r3");
    assert!(third.page.change_cursor_id.is_some());
    // 新查询才看到隐藏后的新视图（不含 r2）。
    let fresh = rig.query(&q, None).unwrap();
    assert_eq!(fresh.rows.len(), 1);
    assert_eq!(fresh.rows[0].id, "Task:r1");
    // 授权修订变化仍走 reset 路径，而不是静默过滤。
    rig.access.revision += 1;
    assert_failure(rig.query(&q, Some(&page_cursor)), "reset");
}
