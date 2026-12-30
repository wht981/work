use environment::{bound, register, Probe, SOURCE};
use fixture::{Scratch, EXP, NOW};
use handoff::api::harness::SubscribeNativeSession;
use records::harness::ReadGrantInput;

fn verify_stopped(db: &Scratch, core: &mut records::Core, p: &mut Probe, id: &str) {
    let subscribed = p.subscriptions.len();
    let first = core.harness_poll_subscription(p, id, NOW).unwrap();
    let released = p.closed.len();
    let second = core.harness_poll_subscription(p, id, NOW).unwrap();
    assert_eq!(p.subscriptions.len(), subscribed);
    assert!(p.inspections.is_empty());
    assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 0);
    assert_eq!(
        (first.as_str(), released, second.as_str(), p.closed.len()),
        ("stopped", 1, "stopped", 1)
    );
    assert_eq!(p.closed, ["handle-1"]);
    assert_eq!(
        db.count(
            "SELECT count(*) FROM harness_subscription WHERE state='stopped' AND handle IS NULL"
        ),
        1
    );
}

#[test]
fn h6_previous_database() {
    let root = std::path::PathBuf::from(std::env::var_os("H8_DATABASE").unwrap());
    let db = Scratch::new();
    std::fs::copy(root.join("old.db"), &db.0).unwrap();
    let id = std::fs::read_to_string(root.join("original-id")).unwrap();
    assert_eq!(db.count("SELECT count(*) FROM harness_read_log WHERE action='SubscribeNativeSession' AND json_type(outcome,'$.observationBasis') IS NULL"), 1);
    verify_stopped(&db, &mut db.open(), &mut Probe::default(), &id);
}

#[test]
fn h6_before_first_poll() {
    before_first_poll(false);
}

#[test]
fn h6_before_first_poll_reopened() {
    before_first_poll(true);
}

fn before_first_poll(reopen: bool) {
    let db = Scratch::new();
    let mut core = db.open();
    let mut p = Probe::default();
    register(&mut core);
    let (r, _) = bound(&mut core, &mut p, "shared");
    let req = SubscribeNativeSession {
        request_id: "raw".into(),
        session_id: r.session_id.unwrap(),
        scope_id: r.scope_id,
        until: EXP.into(),
    };
    let sub = core.harness_subscribe_session(&mut p, NOW, &req).unwrap();
    assert_eq!(p.subscriptions.len(), 1);
    assert!(p.closed.is_empty());
    core.harness_revoke_read_grant("read").unwrap();
    core.harness_register_read_grant(&ReadGrantInput {
        id: "replacement".into(),
        source_id: SOURCE.into(),
        account_id: "account-local".into(),
        profile_id: "profile-local".into(),
        expires_at: EXP.into(),
    })
    .unwrap();
    if reopen {
        drop(core);
        core = db.open();
    }
    verify_stopped(&db, &mut core, &mut p, &sub.subscription_id);
}
