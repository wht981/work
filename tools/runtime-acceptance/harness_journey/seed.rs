#[test]
fn h6_build_old_database() {
    let (db, p, id, _) = windows::regrant();
    assert_eq!(p.subscriptions.len(), 1);
    assert!(p.closed.is_empty());
    assert_eq!(
        db.count(
            "SELECT count(*) FROM harness_subscription WHERE state='active' AND handle='handle-1'"
        ),
        1
    );
    assert_eq!(db.count("SELECT count(*) FROM harness_read_log WHERE action='SubscribeNativeSession' AND json_type(outcome,'$.observationBasis') IS NULL"), 1);
    assert_eq!(
        db.count("SELECT count(*) FROM harness_read_grant WHERE id='read' AND revoked=1"),
        1
    );
    assert_eq!(
        db.count("SELECT count(*) FROM harness_read_grant WHERE id='replacement' AND revoked=0"),
        1
    );
    let root = std::path::PathBuf::from(std::env::var_os("H8_DATABASE").unwrap());
    std::fs::copy(&db.0, root.join("old.db")).unwrap();
    std::fs::write(root.join("original-id"), id).unwrap();
}
