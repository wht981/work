use super::{err_code, facts_full, fresh, grant, harness, EXPIRES, NOW};
use crate::harness::MODE_NEW;
use crate::Core;
use handoff::api::code;
use handoff::api::harness::{PreviewSessionRoute, ReadHarness};

#[test]
fn register_revision_checks_and_no_rekeying() {
    let mut core = Core::memory().unwrap();
    let first = core
        .harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
        .unwrap();
    assert_eq!(first.revision, 1);
    // Same values again: idempotent, revision unchanged.
    let again = core
        .harness_register(&harness("A", "vendorA", "account1", "profile1"), Some(1))
        .unwrap();
    assert_eq!(again.revision, 1);
    // Version change with the matching expectation bumps the revision.
    let mut newer = harness("A", "vendorA", "account1", "profile1");
    newer.client_version = "c2".to_string();
    let bumped = core.harness_register(&newer, Some(1)).unwrap();
    assert_eq!(bumped.revision, 2);
    // A stale expectation is rejected without a state change.
    assert_eq!(
        err_code(core.harness_register(&newer, Some(1))),
        code::REVISION_MISMATCH
    );
    assert_eq!(
        core.harness_register(&newer, None).unwrap().revision,
        2,
        "same values stay idempotent at revision 2"
    );
    // Re-keying an existing id to another account is refused.
    let moved = harness("A", "vendorA", "other", "profile1");
    assert_eq!(
        err_code(core.harness_register(&moved, None)),
        code::TARGET_MISMATCH
    );
}

#[test]
fn read_hidden_without_grant_and_zero_external() {
    let mut core = Core::memory().unwrap();
    core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
        .unwrap();
    let req = ReadHarness {
        chat_id: "W".to_string(),
        harness_id: Some("A".to_string()),
        session_id: None,
    };
    assert_eq!(err_code(core.harness_read(NOW, &req)), code::NOT_PERMITTED);
    // Revoked grant stays hidden for the local read.
    core.harness_register_read_grant(&grant("g1", "vendorA", "account1", "profile1", EXPIRES))
        .unwrap();
    core.harness_revoke_read_grant("g1").unwrap();
    assert_eq!(err_code(core.harness_read(NOW, &req)), code::NOT_PERMITTED);
}

#[test]
fn read_returns_sessions_and_expiry_limitations() {
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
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
    assert_eq!(view.sessions[0].id, session.id);
    assert_eq!(view.harnesses.len(), 1);
    assert_eq!(view.capabilities.len(), 1);
    assert!(view.limitations.is_empty(), "{:?}", view.limitations);
    // The other chat sees nothing of this session.
    let other = world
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
    assert!(other.sessions.is_empty());
    // Narrowing at a session of another chat is ambiguous, never revealing.
    let narrowed = world.core.harness_read(
        NOW,
        &ReadHarness {
            chat_id: "other".to_string(),
            harness_id: None,
            session_id: Some(session.id.clone()),
        },
    );
    assert_eq!(err_code(narrowed), code::TARGET_MISMATCH);
    // An expired catalog stays viewable with its timestamp and a limitation.
    world
        .core
        .harness_register_read_grant(&grant(
            "g-long",
            "vendorA",
            "account1",
            "profile1",
            "2028-01-01T00:00:00Z",
        ))
        .unwrap();
    let expired_view = world
        .core
        .harness_read(
            "2027-02-01T00:00:00Z",
            &ReadHarness {
                chat_id: "W".to_string(),
                harness_id: None,
                session_id: None,
            },
        )
        .unwrap();
    assert!(expired_view.limitations.iter().any(|l| l.contains(EXPIRES)));
}

#[test]
fn read_alias_registration_is_ambiguous() {
    let mut world = fresh();
    world
        .core
        .harness_register(&harness("A2", "vendorA", "account1", "profile1"), None)
        .unwrap();
    let result = world.core.harness_read(
        NOW,
        &ReadHarness {
            chat_id: "W".to_string(),
            harness_id: Some("A2".to_string()),
            session_id: None,
        },
    );
    assert_eq!(err_code(result), code::TARGET_MISMATCH);
    // The canonical registration still resolves.
    let ok = world.core.harness_read(
        NOW,
        &ReadHarness {
            chat_id: "W".to_string(),
            harness_id: Some("A".to_string()),
            session_id: None,
        },
    );
    assert!(ok.is_ok());
}

#[test]
fn same_name_environments_do_not_inherit_snapshots_or_grants() {
    let mut world = fresh();
    // Second environment with the same display name on another vendor.
    world
        .core
        .harness_register(&harness("B", "vendorB", "account1", "profile1"), None)
        .unwrap();
    let scope_b = world
        .core
        .harness_select_scope("W", "B", Some("loc1".to_string()), facts_full())
        .unwrap();
    let req = PreviewSessionRoute {
        chat_id: "W".to_string(),
        harness_id: "B".to_string(),
        selection: scope_b.selection,
        mode: MODE_NEW.to_string(),
        scope_id: scope_b.scope_id.clone(),
        model_id: Some("m7".to_string()),
        session_id: None,
        source_session_id: None,
        cutoff_id: None,
        material_ids: vec![],
    };
    // B is hidden: A's grant does not cover it.
    assert_eq!(
        err_code(world.core.harness_preview_route(NOW, &req)),
        code::NOT_PERMITTED
    );
    // With its own grant, B still has no catalog: A's snapshot is not inherited.
    world
        .core
        .harness_register_read_grant(&grant("g-b", "vendorB", "account1", "profile1", EXPIRES))
        .unwrap();
    assert_eq!(
        err_code(world.core.harness_preview_route(NOW, &req)),
        code::CAPABILITY_MISSING
    );
}
