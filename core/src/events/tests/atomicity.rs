use super::{
    assert_failure, ingest_one, query, task_event, task_row, Failure, IngestOutcome, Rig, ARCHIVE,
};

fn cursor_state(rig: &Rig) -> (i64, i64, i64, i64) {
    (
        rig.table_count("events_cursors"),
        rig.table_count("events_subscription_progress"),
        rig.table_count("events_batches"),
        rig.db
            .query_row(
                "SELECT value FROM events_meta WHERE key='cursor_seq'",
                [],
                |r| r.get(0),
            )
            .unwrap(),
    )
}

fn assert_no_partial_ingest(rig: &Rig) {
    for table in [
        "events_seen",
        "events_txns",
        "events_current",
        "events_projection",
        "events_query_snapshots",
        "events_log",
        "events_quarantine",
    ] {
        assert_eq!(rig.table_count(table), 0, "{table}");
    }
}

#[test]
fn failed_second_seen_write_and_failed_progress_roll_back_then_retry_once() {
    let mut rig = Rig::new();
    let q = query("q", "progress", 10);
    rig.query(&q, None).unwrap();
    let start = rig.rebuild("q").unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q", &start, "open").unwrap();
    let initial = cursor_state(&rig);
    let mut events = Vec::new();
    for id in ["a", "b"] {
        let mut row = task_row(1, "2026-12-25T00:00:01Z", id);
        row.row_id = format!("Task:{id}");
        row.source_id = id.into();
        rig.snap
            .set_rows(ARCHIVE, "project", "local", id, vec![row]);
        events.push(task_event("local", id, 1));
    }
    rig.db
        .execute_batch(
            "CREATE TEMP TRIGGER stop_seen BEFORE INSERT ON events_seen
        WHEN (SELECT count(*) FROM events_seen)=1
        BEGIN SELECT RAISE(ABORT,'stop_seen'); END;",
        )
        .unwrap();
    assert!(
        matches!(rig.ingest(events.clone()), Err(Failure::Unavailable(s)) if s.contains("stop_seen"))
    );
    assert_no_partial_ingest(&rig);
    let empty = rig.read(&sub.id, &start).unwrap();
    assert!(empty.changes.is_empty());
    assert_eq!(empty.batch.next_cursor_id, start);
    assert_eq!(cursor_state(&rig), initial);
    rig.db.execute_batch("DROP TRIGGER stop_seen").unwrap();
    let applied = rig.ingest(events.clone()).unwrap();
    assert!(
        matches!(&applied[..], [IngestOutcome::Applied{txn:a,..},IngestOutcome::Applied{txn:b,..}] if a == b && *a > 0)
    );
    assert_eq!(
        rig.ingest(events).unwrap(),
        vec![IngestOutcome::Replayed; 2]
    );
    assert_eq!(rig.log_count(), 2);
    assert_eq!(rig.table_count("events_seen"), 2);
    assert_eq!(rig.table_count("events_query_snapshots"), 2);

    rig.db
        .execute_batch(
            "CREATE TEMP TRIGGER stop_progress BEFORE INSERT ON events_subscription_progress
        WHEN (SELECT count(*) FROM events_batches)=1
        BEGIN SELECT RAISE(ABORT,'stop_progress'); END;",
        )
        .unwrap();
    assert!(
        matches!(rig.read(&sub.id,&start), Err(Failure::Unavailable(s)) if s.contains("stop_progress"))
    );
    assert_eq!(cursor_state(&rig), initial);
    rig.db.execute_batch("DROP TRIGGER stop_progress").unwrap();
    let first = rig.read(&sub.id, &start).unwrap();
    assert_eq!(first.changes.len(), 2);
    assert_eq!(first.rows.len(), 2);
    assert_eq!(first.rows[0].summary, "a");
    assert_eq!(first.rows[1].summary, "b");
    assert_eq!(rig.read(&sub.id, &start).unwrap(), first);
    assert_eq!(
        cursor_state(&rig),
        (initial.0 + 1, initial.1 + 1, 1, initial.3 + 1)
    );
}

#[test]
fn failed_next_progress_preserves_prior_batch_and_committed_dedup() {
    let mut rig = Rig::new();
    let q = query("q", "progress", 10);
    let start = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q", &start, "open").unwrap();
    let a = task_event("local", "a", 1);
    let b = task_event("local", "b", 2);
    ingest_one(&mut rig, &a, task_row(1, "2026-12-25T00:00:01Z", "A"));
    let first = rig.read(&sub.id, &start).unwrap();
    assert_eq!(first.rows[0].summary, "A");
    let from = &first.batch.next_cursor_id;
    let before = cursor_state(&rig);
    ingest_one(&mut rig, &b, task_row(2, "2026-12-25T00:00:02Z", "B"));
    assert_eq!(cursor_state(&rig), before, "摄入不替读者推进进度");

    // 第二批缓存和新进度都写入后令语句失败。旧批次和已提交的事件必须保留。
    rig.db
        .execute_batch(
            "CREATE TEMP TRIGGER abort_next AFTER INSERT ON events_subscription_progress
         WHEN (SELECT count(*) FROM events_batches)=2
         BEGIN SELECT RAISE(ABORT,'abort_next'); END;",
        )
        .unwrap();
    assert!(
        matches!(rig.read(&sub.id, from), Err(Failure::Unavailable(s)) if s.contains("abort_next"))
    );
    assert_eq!(cursor_state(&rig), before);
    assert_eq!(rig.read(&sub.id, &start).unwrap(), first);
    assert_eq!(
        rig.ingest(vec![a, b]).unwrap(),
        vec![IngestOutcome::Replayed; 2]
    );
    assert_eq!(rig.log_count(), 2);
    assert_eq!(rig.table_count("events_seen"), 2);
    assert_eq!(rig.query(&q, None).unwrap().rows[0].summary, "B");

    rig.db.execute_batch("DROP TRIGGER abort_next").unwrap();
    let second = rig.read(&sub.id, from).unwrap();
    assert_eq!(second.rows.len(), 1);
    assert_eq!(second.rows[0].summary, "B");
    assert_eq!(rig.read(&sub.id, from).unwrap(), second);
    let end = &second.batch.next_cursor_id;
    assert!(rig.read(&sub.id, end).unwrap().changes.is_empty());
    assert_eq!(rig.table_count("events_batches"), 2);
    assert_eq!(
        rig.table_count("events_subscription_progress"),
        before.1 + 1
    );
}

#[test]
fn generic_batch_snapshot_failure_rolls_back_projection_cursor_and_dedupe() {
    let mut rig = Rig::new();
    let q = query("q1", "progress", 10);
    let before = rig.query(&q, None).unwrap();
    let before_cursor = before.page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q1", &before_cursor, "open").unwrap();
    // 同批第一条有完整快照，第二条快照缺失：整批失败，不写投影/日志/去重。
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "good",
        vec![task_row(1, "2026-12-25T00:00:01Z", "好")],
    );
    rig.snap
        .set_rows(ARCHIVE, "project", "local", "bad", vec![]);
    let good = task_event("local", "good", 1);
    let bad = task_event("local", "bad", 1);
    assert_failure(rig.ingest(vec![good, bad]), "reset");
    assert_eq!(rig.log_count(), 0);
    assert_eq!(rig.projection_ids().len(), 0);
    assert_eq!(rig.table_count("events_seen"), 0);
    assert_eq!(rig.table_count("events_quarantine"), 0);
    assert!(rig.query(&q, None).unwrap().rows.is_empty());
    // 上方订阅游标未被推进；重试成功后只交付成功事件。
    let empty = rig.read(&sub.id, &before_cursor).unwrap();
    assert!(empty.changes.is_empty());
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "good",
        vec![task_row(1, "2026-12-25T00:00:01Z", "好")],
    );
    let out = rig.ingest(vec![task_event("local", "good", 1)]).unwrap();
    assert!(matches!(out[0], IngestOutcome::Applied { .. }));
    let batch = rig.read(&sub.id, &before_cursor).unwrap();
    assert_eq!(batch.changes.len(), 1);
    assert_eq!(batch.rows[0].summary, "好");
}
