use super::{environment::*, fixture::*, ports::Wire};
use handoff::api::{code, harness::PreviewSessionRoute};
use std::path::Path;

#[test]
fn w8_s02_normal() {
    let db = Scratch::new();
    let mut core = db.open();
    register(&mut core);
    let mut p = Probe::default();
    let (resume, caps) = bound(&mut core, &mut p, "thread-A");
    let fresh = PreviewSessionRoute {
        mode: "new".into(),
        session_id: None,
        ..resume.clone()
    };
    let mut wire = Wire::default();
    let sibling = create(&core, &user("local"), &mut wire, "destination");
    let (dest, other) = select(&mut core, &mut p, &sibling.id);
    let fork = PreviewSessionRoute {
        mode: "fork".into(),
        source_session_id: resume.session_id.clone(),
        cutoff_id: Some("until-turn-5".into()),
        ..dest
    };
    let allowed = [(SOURCE, Path::new(HOST))];
    for (req, cap, history) in [
        (&fresh, &caps, "history:fresh"),
        (&resume, &caps, "history:continue:"),
        (&fork, &other, "history:prefix:until-turn-5"),
    ] {
        let view = core
            .harness_preview_model(NOW, req, &allowed, &client(cap))
            .unwrap();
        let route = view.route();
        assert_eq!(route.mode, req.mode);
        assert_eq!(route.session_id, req.session_id);
        assert_eq!(route.source_session_id, req.source_session_id);
        assert_eq!(route.cutoff_id, req.cutoff_id);
        assert!(route.differences.iter().any(|s| s.starts_with(history)));
        assert!(
            !core
                .harness_check_model(NOW, &view, &allowed, &client(cap), None)
                .unwrap()
                .executable
        );
    }
    assert!(page(&core, &user("local"), &sibling.id, 5, None)
        .messages
        .is_empty());
    assert_eq!(p.catalogs, 2);
    assert!(p.inspections.is_empty() && p.subscriptions.is_empty());
    assert_eq!(wire.counts(), [0; 4]);
}

#[test]
fn w8_s02_reject() {
    let db = Scratch::new();
    let mut core = db.open();
    register(&mut core);
    let mut p = Probe::default();
    let (req, caps) = bound(&mut core, &mut p, "thread-A");
    let allowed = [(SOURCE, Path::new(HOST))];
    let selected = core
        .harness_preview_model(NOW, &req, &allowed, &client(&caps))
        .unwrap();
    for change in [
        "profile",
        "account",
        "source",
        "generation",
        "offline",
        "expired",
    ] {
        let mut obs = client(&caps);
        match change {
            "profile" => obs.profile_id = "other",
            "account" => obs.account_id = Some("other"),
            "source" => obs.source_id = "other",
            "generation" => obs.generation += 1,
            "offline" => obs.online = false,
            _ => {}
        }
        let when = if change == "expired" { EXP } else { NOW };
        assert!(
            core.harness_check_model(when, &selected, &allowed, &obs, None)
                .is_err(),
            "{change}"
        );
    }
    let id = req.session_id.as_deref().unwrap();
    core.harness_note_writer(id, "other-window").unwrap();
    assert_eq!(
        core.harness_preview_route(NOW, &req).unwrap_err().code,
        code::WRITE_LOCK_HELD
    );
    let old = core.harness_check_model(NOW, &selected, &allowed, &client(&caps), None);
    core.harness_clear_writer(id).unwrap();
    select(&mut core, &mut p, &req.chat_id);
    assert!(core
        .harness_check_model(NOW, &selected, &allowed, &client(&caps), None)
        .is_err());
    assert!(p.inspections.is_empty() && p.subscriptions.is_empty());
    assert!(
        old.is_err(),
        "selection survived another window taking the writer"
    );
}
