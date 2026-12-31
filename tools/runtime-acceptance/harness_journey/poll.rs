// Extra H6 prerequisite in the exported candidate. Mandatory even on the red baseline.
#[test]
fn h6_regrant_reject() {
    let (db, mut p, id, _) = windows::regrant();
    let mut core = db.open();
    for _ in 0..2 {
        assert_eq!(
            core.harness_poll_subscription(&mut p, &id, fixture::NOW)
                .unwrap(),
            "stopped"
        );
    }
    assert_eq!(p.closed, ["handle-1"]);
    assert_eq!(p.subscriptions.len(), 1);
    assert!(p.inspections.is_empty());
    assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 0);
}
