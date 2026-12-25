//! Public entry points, synthetic catalogs and the Core's private in-memory database.
use super::{err_code, facts_full, fresh, new_req, NOW};
use crate::harness::{HarnessEvent, MODE_NEW};
use handoff::api::code;
use handoff::api::harness::ReadHarness;

#[test]
fn new_requires_host_independence_even_when_catalog_advertises_it() {
    let mut world = fresh();
    let mut facts = facts_full();
    facts.can_create_independent = false;
    let scope = world.scope_for("W", &facts, 2);
    let known = world.bind_session("W", "existing");
    let before = world.core.db.total_changes();
    for model in [Some("m7"), None] {
        assert_eq!(
            err_code(world.preview(&new_req(&scope, model))),
            code::CAPABILITY_MISSING
        );
    }
    assert_eq!(world.core.db.total_changes(), before);
    let mut resume = world.resume_req(&known.id);
    resume.scope_id = scope.scope_id;
    resume.selection = scope.selection;
    let view = world.preview(&resume).unwrap();
    assert_eq!(view.verdict, "ready");
    assert!(view.allowed.iter().all(|action| action != MODE_NEW));
    assert_eq!(
        view.route.unwrap().session_id.as_deref(),
        Some(known.id.as_str())
    );
}

#[test]
fn binding_rejects_wrong_run_and_retries_after_event_rollback() {
    let mut world = fresh();
    let core = &mut world.core;
    let intent = core
        .harness_register_intent(
            "W",
            "A",
            MODE_NEW,
            None,
            None,
            &world.scope.scope_id,
            Some("owner"),
        )
        .unwrap();
    let initial = core.db.total_changes();
    assert_eq!(
        err_code(core.harness_bind_session(&intent, "thread", "other", true)),
        code::TARGET_MISMATCH
    );
    assert_eq!(core.db.total_changes(), initial);

    let list = ReadHarness {
        chat_id: "W".into(),
        harness_id: None,
        session_id: None,
    };
    let before = core.harness_events().unwrap();
    core.db
        .execute_batch(
            "CREATE TEMP TRIGGER stop_binding BEFORE INSERT ON harness_event
        WHEN NEW.kind='SessionBound' BEGIN SELECT RAISE(ABORT, 'stop_binding'); END;",
        )
        .unwrap();
    let err = core
        .harness_bind_session(&intent, "thread", "owner", true)
        .unwrap_err();
    assert!(err.reason.contains("stop_binding"));
    assert!(core.harness_read(NOW, &list).unwrap().sessions.is_empty());
    assert_eq!(core.harness_events().unwrap(), before);
    core.db.execute_batch("DROP TRIGGER stop_binding").unwrap();

    let session = core
        .harness_bind_session(&intent, "thread", "owner", true)
        .unwrap();
    let saved = core.db.total_changes();
    assert_eq!(
        err_code(core.harness_bind_session(&intent, "thread", "other", true)),
        code::REQUEST_MISMATCH
    );
    assert_eq!(
        core.harness_bind_session(&intent, "thread", "owner", true)
            .unwrap(),
        session
    );
    assert_eq!(core.db.total_changes(), saved);
    assert_eq!(core.harness_read(NOW, &list).unwrap().sessions, [session]);
    let events = core.harness_events().unwrap();
    assert_eq!(events.len(), before.len() + 1);
    assert!(matches!(events.last(), Some(HarnessEvent::SessionBound(e)) if e.run_id == "owner"));
}
