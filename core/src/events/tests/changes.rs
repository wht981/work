use super::{
    assert_failure, ingest_one, json, query, task_event, task_row, with_test_anchor_scope,
    with_test_link_scope, IncomingEvent, IngestOutcome, LinkFact, PairRead, Rig, RowFact, ARCHIVE,
};

#[test]
fn read_view_changes_returns_full_txn_and_replays_same_batch() {
    let mut rig = Rig::new();
    let q = query("q1", "progress", 10);
    let page = rig.query(&q, None).unwrap();
    let cursor = page.page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    // 空批不推进游标。
    let empty = rig.read(&sub.id, &cursor).unwrap();
    assert_eq!(empty.batch.next_cursor_id, cursor);
    assert!(empty.changes.is_empty());
    assert!(!empty.batch.more);
    // 同一 ingest 批次多行属于同一事务，整批一次交付。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "batch",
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
    rig.ingest(vec![task_event("local", "batch", 1)]).unwrap();
    let batch = rig.read(&sub.id, &cursor).unwrap();
    assert_eq!(batch.changes.len(), 2);
    assert_eq!(batch.rows.len(), 2);
    assert!(!batch.batch.more);
    assert_eq!(batch.batch.change_ids.len(), 2);
    for change in &batch.changes {
        if change.op == "upsert" {
            assert_eq!(change.value_id.as_deref(), Some(change.row_id.as_str()));
            assert!(batch.rows.iter().any(|r| r.id == change.row_id));
        }
    }
    // 同一游标重放返回完全相同的批次（幂等，不重复生成游标/变更）。
    let replay = rig.read(&sub.id, &cursor).unwrap();
    assert_eq!(replay, batch);
    // 从 next 继续取，空批不倒退游标。
    let next = batch.batch.next_cursor_id.clone();
    let after = rig.read(&sub.id, &next).unwrap();
    assert!(after.changes.is_empty());
    assert_eq!(after.batch.next_cursor_id, next);
    // 两步事务：more 为真，按 next 继续取到第二事务。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "one",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:c",
            "Task",
            "c",
            1,
            "2026-12-25T00:00:03Z",
            "C",
        ))],
    );
    rig.ingest(vec![task_event("local", "one", 1)]).unwrap();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "two",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:d",
            "Task",
            "d",
            1,
            "2026-12-25T00:00:04Z",
            "D",
        ))],
    );
    rig.ingest(vec![task_event("local", "two", 1)]).unwrap();
    let multi = rig.read(&sub.id, &next).unwrap();
    assert_eq!(multi.changes.len(), 1);
    assert_eq!(multi.changes[0].row_id, "Task:c");
    assert!(multi.batch.more);
    let second = rig.read(&sub.id, &multi.batch.next_cursor_id).unwrap();
    assert_eq!(second.changes.len(), 1);
    assert_eq!(second.changes[0].row_id, "Task:d");
    assert!(!second.batch.more);
}

#[test]
fn cursor_from_another_subscription_is_reset_and_filtered_removal_emits_remove() {
    let mut rig = Rig::new();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "seed",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:t1",
            "Task",
            "t1",
            1,
            "2026-12-25T00:00:01Z",
            "关键任务",
        ))],
    );
    rig.ingest(vec![task_event("local", "seed", 1)]).unwrap();
    let mut q = query("q1", "search", 10);
    q.term = Some("关键".into());
    let page = rig.query(&q, None).unwrap();
    let cursor = page.page.change_cursor_id.unwrap();
    let sub1 = rig.subscribe("q1", &cursor, "s1").unwrap();
    let sub2 = rig.subscribe("q1", &cursor, "s2").unwrap();
    // 更新摘要不再匹配搜索：普通筛选退出，发 remove（不带正文）。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "upd",
        vec![with_test_anchor_scope(RowFact::new(
            "Task:t1",
            "Task",
            "t1",
            2,
            "2026-12-25T00:00:02Z",
            "无关内容",
        ))],
    );
    rig.ingest(vec![task_event("local", "upd", 2)]).unwrap();
    let batch = rig.read(&sub1.id, &cursor).unwrap();
    assert_eq!(batch.changes.len(), 1);
    assert_eq!(batch.changes[0].op, "remove");
    assert!(batch.changes[0].value_id.is_none());
    assert!(batch.rows.is_empty());
    // 另一个订阅用自己的进度；直接拿先返回的 next 游标也不行（非本订阅进度）。
    assert_failure(rig.read(&sub2.id, &batch.batch.next_cursor_id), "reset");
}

#[test]
fn hidden_row_update_does_not_emit_remove_or_upsert_that_leaks_existence() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "e1", 1),
        task_row(1, "2026-12-25T00:00:01Z", "公开旧值"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.access.hidden.insert("Task:t1".into());
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "e2",
        vec![task_row(2, "2026-12-25T00:00:02Z", "隐藏新值")],
    );
    rig.ingest(vec![task_event("local", "e2", 2)]).unwrap();
    let batch = rig.read(&sub.id, &cursor).unwrap();
    assert!(
        batch.changes.is_empty(),
        "隐藏对象变化不得通过 remove/upsert 泄露"
    );
    assert!(batch.rows.is_empty());
    assert!(rig.query(&q, None).unwrap().rows.is_empty());
}

#[test]
fn link_transfer_two_ends_same_txn_delivered_together_after_authorization() {
    let mut rig = Rig::new();
    let link = |target: &str, mark: &str, rev| {
        with_test_link_scope(LinkFact {
            task_id: "T".into(),
            target_kind: "Chat".into(),
            target_id: target.into(),
            mark: mark.into(),
            revision: rev,
            updated_at: "2026-12-25T00:00:01Z".into(),
            provenance: vec![],
            anchor_ids: Vec::new(),
            scope_id: None,
        })
    };
    rig.snap.set_link(
        "T",
        "Chat",
        "a",
        PairRead::Present(link("a", "assigned", 1)),
    );
    rig.snap
        .set_link("T", "Chat", "b", PairRead::Present(link("b", "related", 1)));
    let seed_a = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "a1", "revision": 1, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "seed-a", "at": "2026-12-25T00:00:01Z"}),
    );
    let seed_b = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "b1", "revision": 1, "taskId": "T", "targetKind": "Chat", "targetId": "b", "changeId": "seed-b", "at": "2026-12-25T00:00:01Z"}),
    );
    rig.ingest(vec![seed_a, seed_b]).unwrap();
    let q = query("links", "links", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("links", &cursor, "open").unwrap();
    // 转移：两条通知共用 changeId，但各自按 eventId 去重，同一事务两行一起交付。
    rig.snap
        .set_link("T", "Chat", "a", PairRead::Present(link("a", "related", 2)));
    rig.snap.set_link(
        "T",
        "Chat",
        "b",
        PairRead::Present(link("b", "assigned", 2)),
    );
    let a2 = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "a2", "revision": 2, "taskId": "T", "targetKind": "Chat", "targetId": "a", "changeId": "transfer", "at": "2026-12-25T00:00:02Z"}),
    );
    let b2 = IncomingEvent::new(
        ARCHIVE,
        "project",
        "local",
        "TaskLinkChanged",
        json!({"eventId": "b2", "revision": 2, "taskId": "T", "targetKind": "Chat", "targetId": "b", "changeId": "transfer", "at": "2026-12-25T00:00:02Z"}),
    );
    let out = rig.ingest(vec![a2, b2]).unwrap();
    assert_eq!(out.len(), 2);
    assert!(out
        .iter()
        .all(|o| matches!(o, IngestOutcome::Applied { .. })));
    let batch = rig.read(&sub.id, &cursor).unwrap();
    assert_eq!(batch.changes.len(), 2);
    assert_eq!(batch.rows.len(), 2);
    assert!(!batch.batch.more, "同一事务不拆成多批");
    let marks: Vec<_> = batch
        .rows
        .iter()
        .map(|r| (r.id.clone(), r.summary.clone()))
        .collect();
    assert!(marks
        .iter()
        .any(|(id, m)| id.contains("|a") && m == "related"));
    assert!(marks
        .iter()
        .any(|(id, m)| id.contains("|b") && m == "assigned"));
}

#[test]
fn b1_cached_batch_replay_filters_rows_hidden_after_batch_formed() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        with_test_anchor_scope(RowFact::new(
            "Task:a",
            "Task",
            "a",
            1,
            "2026-12-25T00:00:01Z",
            "A 旧值",
        )),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "open").unwrap();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "upd",
        vec![
            with_test_anchor_scope(RowFact::new(
                "Task:a",
                "Task",
                "a",
                2,
                "2026-12-25T00:00:02Z",
                "A 秘密新值",
            )),
            with_test_anchor_scope(RowFact::new(
                "Task:b",
                "Task",
                "b",
                1,
                "2026-12-25T00:00:02Z",
                "B 可见值",
            )),
        ],
    );
    rig.ingest(vec![task_event("local", "upd", 2)]).unwrap();
    let first = rig.read(&sub.id, &cursor).unwrap();
    assert_eq!(first.changes.len(), 2);
    assert_eq!(first.rows.len(), 2);
    // 先形成批次，再隐藏其中对象；重放旧游标不得返回隐藏行/正文。
    rig.access.hidden.insert("Task:a".into());
    let replay = rig.read(&sub.id, &cursor).unwrap();
    assert_eq!(replay.changes.len(), 1);
    assert_eq!(replay.changes[0].row_id, "Task:b");
    assert_eq!(replay.rows.len(), 1);
    assert_eq!(replay.rows[0].id, "Task:b");
    assert!(!format!("{:?}", replay).contains("A 秘密新值"));
    assert_eq!(replay.batch.change_ids.len(), 1);
}

#[test]
fn n1_cross_subscription_cursor_cannot_open_new_subscription() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub1 = rig.subscribe("q1", &cursor, "s1").unwrap();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "next",
        vec![task_row(2, "2026-12-25T00:00:02Z", "B")],
    );
    rig.ingest(vec![task_event("local", "next", 2)]).unwrap();
    let batch = rig.read(&sub1.id, &cursor).unwrap();
    let next_cursor = batch.batch.next_cursor_id.clone();
    // 原订阅内可继续读取与重放。
    assert_eq!(rig.read(&sub1.id, &cursor).unwrap(), batch);
    assert!(rig.read(&sub1.id, &next_cursor).unwrap().changes.is_empty());
    // 订阅产生的进度游标不可拿去另开新订阅。
    assert_failure(rig.subscribe("q1", &next_cursor, "s2"), "reset");
}
