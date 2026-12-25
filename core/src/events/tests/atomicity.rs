use super::{query, task_event, task_row, Failure, IngestOutcome, Rig, ARCHIVE};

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
