use super::{ingest_one, query, task_event, task_row, Failure, Rig};

#[test]
fn expired_subscription_cursor_resets_on_cache_hit_and_direct_read() {
    let mut rig = Rig::new();
    let q = query("q", "progress", 10);
    let start = rig.query(&q, None).unwrap().page.change_cursor_id.unwrap();
    let sub = rig.subscribe("q", &start, "open").unwrap();
    rig.cursor_ttl = 5;
    ingest_one(
        &mut rig,
        &task_event("local", "e", 1),
        task_row(1, "2026-12-25T00:00:01Z", "A"),
    );
    let batch = rig.read(&sub.id, &start).unwrap();
    let next = &batch.batch.next_cursor_id;
    assert_ne!(next, &start);
    rig.now = 4;
    assert_eq!(rig.read(&sub.id, &start).unwrap(), batch);
    rig.now = 5;
    for cursor in [&start, next] {
        assert_eq!(
            rig.read(&sub.id, cursor),
            Err(Failure::Reset("游标已过期".into()))
        );
    }
    assert_eq!(
        rig.subscription_state(&sub.id).unwrap().as_deref(),
        Some("live")
    );
    assert_eq!(rig.table_count("events_batches"), 1);
    assert_eq!(rig.table_count("events_subscription_progress"), 2);
    assert_eq!(
        rig.subscribe("q", next, "other"),
        Err(Failure::Reset("游标已过期".into()))
    );
    rig.access.allowed = false;
    assert_eq!(rig.read(&sub.id, next), Err(Failure::Denied));
}
