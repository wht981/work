use super::{query, task_event, task_row, IngestOutcome, Rig, ARCHIVE};

#[test]
fn duplicate_in_same_batch_and_after_source_advance_keeps_first_projection() {
    let mut rig = Rig::new();
    let event = task_event("local", "a", 1);
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "a",
        vec![task_row(1, "2026-12-25T00:00:01Z", "A")],
    );
    let pair = vec![event.clone(), event];
    let result = rig.ingest(pair.clone()).unwrap();
    assert!(matches!(result[0], IngestOutcome::Applied { txn, .. } if txn > 0));
    assert_eq!(result[1], IngestOutcome::Replayed);
    rig.snap.set_rows(
        ARCHIVE,
        "project",
        "local",
        "a",
        vec![task_row(2, "2026-12-25T00:00:02Z", "B")],
    );
    assert_eq!(rig.ingest(pair).unwrap(), vec![IngestOutcome::Replayed; 2]);
    assert_eq!(rig.snap.row_calls.get(), 4);
    assert_eq!(rig.log_count(), 1);
    assert_eq!(rig.table_count("events_seen"), 1);
    assert!(rig.quarantine_entries().unwrap().is_empty());
    let page = rig.query(&query("q", "progress", 10), None).unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].summary, "A");
    assert_eq!(page.rows[0].revision, 1);
}
