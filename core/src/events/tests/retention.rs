use super::{assert_failure, ingest_one, query, task_event, task_row, IngestOutcome, Rig, ARCHIVE};

#[test]
fn old_epoch_events_are_ignored_without_polluting_dedupe_or_projection() {
    let mut rig = Rig::new();
    let old = task_event("local", "old", 1).with_epoch(0);
    let out = rig.ingest(vec![old]).unwrap();
    assert_eq!(out, vec![IngestOutcome::IgnoredOldEpoch]);
    assert_eq!(rig.table_count("events_seen"), 0);
    assert_eq!(rig.projection_ids().len(), 0);
    assert_eq!(rig.snap.row_calls.get(), 0, "旧代事件不触发快照读取");
}

#[test]
fn epoch_rotation_closes_old_subscriptions_and_rejects_stale_cursors_and_events() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "u", 1),
        task_row(1, "2026-12-25T00:00:01Z", "未核清"),
    );
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "old").unwrap();
    let old_generation = rig.domain().generation().unwrap();
    let new_generation = rig.domain().rotate_epoch("connection").unwrap();
    assert_eq!(new_generation, old_generation + 1);
    // 旧代订阅 closed；旧游标重置；旧代事件被忽略。
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(rig.read(&sub.id, &cursor), "closed");
    assert_failure(rig.query(&q, Some(&cursor)), "reset");
    let ignored = rig
        .ingest(vec![
            task_event("local", "stale-gen", 2).with_epoch(old_generation)
        ])
        .unwrap();
    assert_eq!(ignored, vec![IngestOutcome::IgnoredOldEpoch]);
    let q = query("q1", "progress", 10);
    // 旧订阅请求号也不能复活。
    assert_failure(rig.subscribe("q1", &cursor, "old"), "closed");
    // 新代新快照/新请求号可用，旧代事件未污染状态。
    let fresh = rig.query(&q, None).unwrap();
    let fresh_cursor = fresh.page.change_cursor_id.unwrap();
    let fresh_sub = rig.subscribe("q1", &fresh_cursor, "new").unwrap();
    assert_eq!(
        rig.read(&fresh_sub.id, &fresh_cursor)
            .unwrap()
            .changes
            .len(),
        0
    );
    // 第二次服务代次切换。
    let gen2 = rig.domain().rotate_epoch("service").unwrap();
    assert_eq!(gen2, new_generation + 1);
    let changes = rig.domain().epoch_changes().unwrap();
    assert_eq!(
        changes.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(),
        vec!["connection", "service"]
    );
    assert_eq!(
        rig.subscription_state(&fresh_sub.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(rig.domain().rotate_epoch("bad"), "invalid");
}

#[test]
fn new_epoch_event_applies_after_rotation_and_old_subscription_stays_closed() {
    let mut rig = Rig::new();
    let q = query("q1", "progress", 10);
    let cursor = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &cursor, "old").unwrap();
    let gen = rig.domain().rotate_epoch("service").unwrap();
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "e1",
        vec![task_row(1, "2026-12-25T00:00:01Z", "新代")],
    );
    let out = rig
        .ingest(vec![task_event("local", "e1", 1).with_epoch(gen)])
        .unwrap();
    assert!(matches!(out[0], IngestOutcome::Applied { .. }));
    let fresh = rig.query(&q, None).unwrap();
    assert_eq!(fresh.rows.len(), 1);
    assert_eq!(fresh.rows[0].summary, "新代");
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("closed")
    );
    assert_failure(rig.read(&sub.id, &cursor), "closed");
}

#[test]
fn n2_prune_clears_logs_but_new_snapshot_cursors_and_subscriptions_work() {
    let mut rig = Rig::new();
    ingest_one(
        &mut rig,
        &task_event("local", "seed", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let q1 = query("q1", "progress", 10);
    let old_cursor = rig.query(&q1, None).unwrap().page.change_cursor_id.unwrap();
    let old_sub = rig.subscribe("q1", &old_cursor, "old").unwrap();
    // 清理所有旧日志与去重依据：floor = head + 1 = 2。
    let head = rig.log_count();
    assert_eq!(head, 1);
    rig.prune_before(head + 1).unwrap();
    assert_eq!(rig.table_count("events_log"), 0);
    // 旧游标按保留窗口 reset，旧订阅旧游标读取也 reset。
    assert_failure(rig.subscribe("q1", &old_cursor, "old-again"), "reset");
    assert_failure(rig.read(&old_sub.id, &old_cursor), "reset");

    // 清理后新建查询快照/订阅/补读可用，游标位置不低于保留下界。
    let new_q = query("q2", "progress", 10);
    let fresh = rig.query(&new_q, None).unwrap();
    let fresh_cursor = fresh.page.change_cursor_id.clone().unwrap();
    let fresh_sub = rig.subscribe("q2", &fresh_cursor, "fresh").unwrap();
    let empty = rig.read(&fresh_sub.id, &fresh_cursor).unwrap();
    assert!(empty.changes.is_empty());
    // 新事件 seq 必须大于清理后游标位置；新订阅正常补读到变化。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "next",
        vec![task_row(2, "2026-12-25T00:00:02Z", "B")],
    );
    let out = rig.ingest(vec![task_event("local", "next", 2)]).unwrap();
    assert!(matches!(out[0], IngestOutcome::Applied { .. }));
    let batch = rig.read(&fresh_sub.id, &fresh_cursor).unwrap();
    assert_eq!(batch.changes.len(), 1);
    assert_eq!(batch.rows[0].summary, "B");
    // 清理后的旧查询（未重建）新快照也可订阅。
    let fresh2 = rig.query(&q1, None).unwrap();
    let cursor2 = fresh2.page.change_cursor_id.unwrap();
    assert!(rig.subscribe("q1", &cursor2, "fresh-q1").is_ok());
}
