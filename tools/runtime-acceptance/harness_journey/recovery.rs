#[test]
fn h6_recovery() {
    use handoff::api::harness::InspectNativeSession;
    use records::harness::{AvailabilitySignal, InspectRequest, NativeKey};
    let db = Scratch::new();
    let mut core = db.open();
    let mut p = Probe::default();
    register(&mut core);
    let (r, _) = bound(&mut core, &mut p, "same");
    let req = InspectNativeSession {
        request_id: "check".into(),
        session_id: r.session_id.unwrap(),
        scope_id: r.scope_id,
    };
    core.harness_note_availability(&req.session_id, AvailabilitySignal::Lost, false)
        .unwrap();
    let endpoint = InspectRequest {
        key: NativeKey {
            source_id: SOURCE.into(),
            account_id: "account-local".into(),
            profile_id: "profile-local".into(),
            native_thread: "same".into(),
        },
        generation: 1,
    };
    let mut other = endpoint.clone();
    other.key.profile_id = "other".into();
    assert!(core
        .harness_reconcile_session(&mut p, NOW, &req, &other)
        .is_err());
    assert!(p.inspections.is_empty());
    for replay in [false, true] {
        let view = core
            .harness_reconcile_session(&mut p, NOW, &req, &endpoint)
            .unwrap();
        assert_eq!(view.replayed, replay);
        assert_eq!(view.session.state, "unavailable");
    }
    drop(core);
    let mut core = db.open();
    assert!(core.harness_recover_session(NOW, &req, &other).is_err());
    assert_eq!(
        core.harness_recover_session(NOW, &req, &endpoint)
            .unwrap()
            .state,
        "bound"
    );
    assert!(core.harness_recover_session(NOW, &req, &endpoint).is_err());
    assert_eq!(p.inspections, [endpoint]);
    assert!(p.subscriptions.is_empty());
    assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 0);
}
