//! Additional W2 probe for the SessionChoice API introduced after #241.
//! Load as a sibling of preview.rs in a W2 export (see continuity_journey.rs).
use super::{environment::*, fixture::*};
use handoff::api::harness::PreviewSessionRoute;
use records::harness::SessionChoice;
use std::path::Path;

#[test]
fn choice_is_local_and_confirmation_consumes_only_the_current_preview() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut p = Probe::default();
    register(&mut core);
    let (req, caps) = bound(&mut core, &mut p, "private-thread");
    let fresh = PreviewSessionRoute {
        mode: "new".into(),
        session_id: None,
        ..req.clone()
    };
    let allowed = [(SOURCE, Path::new(HOST))];
    let host = client(&caps);
    let mut left = SessionChoice::default();
    let mut right = SessionChoice::default();
    let inspect =
        rusqlite::Connection::open_with_flags(&db.0, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let version = || {
        inspect
            .query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    let before = version();
    let cancelled = core
        .harness_preview_session(NOW, &mut left, &req, &allowed, &host)
        .unwrap();
    let selected = core
        .harness_preview_session(NOW, &mut right, &req, &allowed, &host)
        .unwrap();
    assert_eq!(selected.request(), &req);
    assert!(!selected.basis().executable);
    assert!(selected
        .differences()
        .iter()
        .all(|d| !d.contains("private-thread")));
    assert!(left.cancel(&selected).is_err());
    left.cancel(&cancelled).unwrap();
    assert!(core
        .harness_confirm_session(NOW, &mut left, &cancelled, &allowed, &host)
        .is_err());
    let old = core
        .harness_preview_session(NOW, &mut left, &req, &allowed, &host)
        .unwrap();
    let new = core
        .harness_preview_session(NOW, &mut left, &fresh, &allowed, &host)
        .unwrap();
    assert!(core
        .harness_confirm_session(NOW, &mut left, &old, &allowed, &host)
        .is_err());
    assert!(core
        .harness_confirm_session(EXP, &mut left, &new, &allowed, &host)
        .is_err());
    assert_eq!(version(), before);
    let confirmed = core
        .harness_confirm_session(NOW, &mut right, &selected, &allowed, &host)
        .unwrap();
    assert_eq!(confirmed.route().session_id, req.session_id);
    assert!(core
        .harness_confirm_session(NOW, &mut right, &selected, &allowed, &host)
        .is_err());
    assert!(p.inspections.is_empty() && p.subscriptions.is_empty());
}
