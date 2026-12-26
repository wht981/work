use super::{err_code, facts_full, fresh, harness, NOW};
use crate::harness::store::sessions;
use crate::harness::{
    AvailabilitySignal, HarnessEvent, MODE_FORK, MODE_NEW, SESSION_BOUND, SESSION_CONFLICT,
    SESSION_UNAVAILABLE,
};
use handoff::api::code;
use handoff::api::harness::ReadHarness;

#[test]
fn bind_enforces_unique_native_key_under_racing_claims() {
    let mut world = fresh();
    let intent_w = world
        .core
        .harness_register_intent("W", "A", MODE_NEW, None, None, &world.scope.scope_id, None)
        .unwrap();
    let intent_other = world
        .core
        .harness_register_intent(
            "other",
            "A",
            MODE_NEW,
            None,
            None,
            &world.scope.scope_id,
            None,
        )
        .unwrap();
    // Both creation reports point at the same native thread; only the
    // first verified claim binds, the loser is isolated as a conflict.
    let bound = world
        .core
        .harness_bind_session(&intent_w, "shared", "run-1", true)
        .unwrap();
    assert_eq!(bound.chat_id, "W");
    assert_eq!(
        err_code(
            world
                .core
                .harness_bind_session(&intent_other, "shared", "run-2", true)
        ),
        code::SESSION_UNAVAILABLE
    );
    // Exactly one SessionBound event.
    let events = world.core.harness_events().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, HarnessEvent::SessionBound(_)))
            .count(),
        1
    );
    // The losing chat has no session; the winner keeps its identity.
    let view_other = world
        .core
        .harness_read(
            NOW,
            &ReadHarness {
                chat_id: "other".to_string(),
                harness_id: None,
                session_id: None,
            },
        )
        .unwrap();
    assert!(view_other.sessions.is_empty());
    let view_w = world
        .core
        .harness_read(
            NOW,
            &ReadHarness {
                chat_id: "W".to_string(),
                harness_id: None,
                session_id: None,
            },
        )
        .unwrap();
    assert_eq!(view_w.sessions.len(), 1);
    // Replayed identical evidence returns the recorded session.
    let replay = world
        .core
        .harness_bind_session(&intent_w, "shared", "run-1", true)
        .unwrap();
    assert_eq!(replay.id, bound.id);
    assert_eq!(
        world
            .core
            .harness_events()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, HarnessEvent::SessionBound(_)))
            .count(),
        1
    );
    // Same intent with a different native identity is a mismatch.
    assert_eq!(
        err_code(
            world
                .core
                .harness_bind_session(&intent_w, "other-thread", "run-1", true)
        ),
        code::REQUEST_MISMATCH
    );
}

#[test]
fn bind_rejects_alias_and_unproven_evidence() {
    let mut world = fresh();
    // Alias registration of the same (source, account, profile) key cannot
    // bind; independence is never assumed from a label.
    world
        .core
        .harness_register(&harness("A-alias", "vendorA", "account1", "profile1"), None)
        .unwrap();
    let alias_intent = world
        .core
        .harness_register_intent(
            "W",
            "A-alias",
            MODE_NEW,
            None,
            None,
            &world.scope.scope_id,
            None,
        )
        .unwrap();
    assert_eq!(
        err_code(
            world
                .core
                .harness_bind_session(&alias_intent, "x1", "run-1", true)
        ),
        code::SESSION_UNAVAILABLE
    );
    assert!(world
        .core
        .harness_events()
        .unwrap()
        .iter()
        .all(|e| !matches!(e, HarnessEvent::SessionBound(_))));
    // Unproven evidence binds nothing and changes nothing.
    let intent = world
        .core
        .harness_register_intent("W", "A", MODE_NEW, None, None, &world.scope.scope_id, None)
        .unwrap();
    assert_eq!(
        err_code(
            world
                .core
                .harness_bind_session(&intent, "x2", "run-2", false)
        ),
        code::TARGET_MISMATCH
    );
    assert!(world
        .core
        .harness_read(
            NOW,
            &ReadHarness {
                chat_id: "W".to_string(),
                harness_id: None,
                session_id: None,
            },
        )
        .unwrap()
        .sessions
        .is_empty());
    assert_eq!(
        sessions::intent(&world.core.db, &intent)
            .unwrap()
            .unwrap()
            .state,
        "pending"
    );
}

#[test]
fn availability_lifecycle_events_and_recovery() {
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let lost = world
        .core
        .harness_note_availability(&session.id, AvailabilitySignal::Lost, false)
        .unwrap();
    assert_eq!(lost.state, SESSION_UNAVAILABLE);
    assert_eq!(lost.revision, 2);
    // Recovery needs verifiable evidence of the same identity and scope.
    assert_eq!(
        err_code(world.core.harness_note_availability(
            &session.id,
            AvailabilitySignal::Recovered,
            false
        )),
        code::TARGET_MISMATCH
    );
    let back = world
        .core
        .harness_note_availability(&session.id, AvailabilitySignal::Recovered, true)
        .unwrap();
    assert_eq!(back.state, SESSION_BOUND);
    // Contradictory evidence isolates the session; recovery from conflict
    // is refused until a human re-marks it.
    world
        .core
        .harness_note_availability(&session.id, AvailabilitySignal::Contradictory, false)
        .unwrap();
    assert_eq!(
        err_code(world.core.harness_note_availability(
            &session.id,
            AvailabilitySignal::Recovered,
            true
        )),
        code::SESSION_UNAVAILABLE
    );
    let remark = world
        .core
        .harness_note_availability(&session.id, AvailabilitySignal::Lost, false)
        .unwrap();
    assert_eq!(remark.state, SESSION_UNAVAILABLE);
    let events: Vec<_> = world
        .core
        .harness_events()
        .unwrap()
        .into_iter()
        .filter_map(|e| match e {
            HarnessEvent::AvailabilityChanged(c) => Some((c.revision, c.state)),
            _ => None,
        })
        .collect();
    assert_eq!(
        events,
        vec![
            (2, SESSION_UNAVAILABLE.to_string()),
            (3, SESSION_BOUND.to_string()),
            (4, SESSION_CONFLICT.to_string()),
            (5, SESSION_UNAVAILABLE.to_string()),
        ]
    );
}

#[test]
fn fork_binding_keeps_source_and_records_pairs() {
    let mut world = fresh();
    let source = world.bind_session("W", "a7");
    let child_scope = world.scope_for("child", &facts_full(), 2);
    let intent = world
        .core
        .harness_register_intent(
            "child",
            "A",
            MODE_FORK,
            Some(&source.id),
            Some("cut1"),
            &child_scope.scope_id,
            None,
        )
        .unwrap();
    let forked = world
        .core
        .harness_bind_session(&intent, "a8", "run-9", true)
        .unwrap();
    assert_eq!(forked.chat_id, "child");
    assert_eq!(
        forked.source_session_id.as_deref(),
        Some(source.id.as_str())
    );
    assert_eq!(forked.cutoff_id.as_deref(), Some("cut1"));
    // The source session stays with its original chat.
    let view = world
        .core
        .harness_read(
            NOW,
            &ReadHarness {
                chat_id: "W".to_string(),
                harness_id: None,
                session_id: None,
            },
        )
        .unwrap();
    assert_eq!(view.sessions.len(), 1);
    assert_eq!(view.sessions[0].id, source.id);
    // Intent field validation is enforced at registration.
    assert!(world
        .core
        .harness_register_intent(
            "child",
            "A",
            MODE_FORK,
            Some(&source.id),
            None,
            &child_scope.scope_id,
            None
        )
        .is_err());
    assert!(world
        .core
        .harness_register_intent(
            "child",
            "A",
            MODE_NEW,
            Some(&source.id),
            None,
            &child_scope.scope_id,
            None
        )
        .is_err());
}
