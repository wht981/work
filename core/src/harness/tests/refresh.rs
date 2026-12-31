use super::{err_code, facts_full, fresh, grant, harness, page, MockPort, EXPIRES, NOW, PAST};
use crate::harness::journal::fingerprint;
use crate::harness::store::{reads, registry};
use crate::harness::{HarnessEvent, ScopeFacts};
use crate::Core;
use handoff::api::code;
use handoff::api::harness::RefreshHarnessCapabilities;

#[test]
fn refresh_emits_event_and_bumps_revision() {
    let mut world = fresh();
    let events = world.core.harness_events().unwrap();
    assert_eq!(events.len(), 1);
    match &events[0] {
        HarnessEvent::CapabilitiesChanged(e) => {
            assert_eq!(e.revision, 1);
            assert_eq!(e.reason, "refresh");
            assert_eq!(e.harness_id, "A");
        }
        other => panic!("unexpected {other:?}"),
    }
    let mut port = MockPort {
        page: Some(page(&world.scope, &facts_full(), 1, 2)),
        ..Default::default()
    };
    let outcome = world
        .core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r2".to_string(),
                harness_id: "A".to_string(),
                scope_id: world.scope.scope_id.clone(),
                selection: 1,
            },
        )
        .unwrap();
    assert_eq!(outcome.capabilities.revision, 2);
    assert_eq!(world.core.harness_events().unwrap().len(), 2);
}

#[test]
fn refresh_zero_call_without_live_grant() {
    let mut core = Core::memory().unwrap();
    core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
        .unwrap();
    let scope = core
        .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    let req = RefreshHarnessCapabilities {
        request_id: "r1".to_string(),
        harness_id: "A".to_string(),
        scope_id: scope.scope_id.clone(),
        selection: 1,
    };
    let mut port = MockPort::default();
    // No grant at all: hidden.
    assert_eq!(
        err_code(core.harness_refresh_capabilities(&mut port, NOW, &req)),
        code::NOT_PERMITTED
    );
    // Expired grant.
    core.harness_register_read_grant(&grant("g1", "vendorA", "account1", "profile1", PAST))
        .unwrap();
    assert_eq!(
        err_code(core.harness_refresh_capabilities(&mut port, NOW, &req)),
        code::AUTHORIZATION_EXPIRED
    );
    // Revoked grant.
    core.harness_register_read_grant(&grant("g2", "vendorA", "account1", "profile1", EXPIRES))
        .unwrap();
    core.harness_revoke_read_grant("g2").unwrap();
    assert_eq!(
        err_code(core.harness_refresh_capabilities(&mut port, NOW, &req)),
        code::AUTHORIZATION_WITHDRAWN
    );
    assert_eq!(port.catalog_calls, 0);
}

#[test]
fn refresh_offline_paths() {
    // Offline scope facts: no port call.
    let mut core = Core::memory().unwrap();
    core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
        .unwrap();
    core.harness_register_read_grant(&grant("g1", "vendorA", "account1", "profile1", EXPIRES))
        .unwrap();
    let offline_scope = core
        .harness_select_scope(
            "W",
            "A",
            Some("loc1".to_string()),
            ScopeFacts {
                online: false,
                ..facts_full()
            },
        )
        .unwrap();
    let req = RefreshHarnessCapabilities {
        request_id: "r1".to_string(),
        harness_id: "A".to_string(),
        scope_id: offline_scope.scope_id.clone(),
        selection: 1,
    };
    let mut port = MockPort::default();
    assert_eq!(
        err_code(core.harness_refresh_capabilities(&mut port, NOW, &req)),
        code::TEMPORARILY_UNAVAILABLE
    );
    assert_eq!(port.catalog_calls, 0);
    // Port unreachable: the call happened, the failure is recorded, and
    // the replay serves the recorded failure without a new call.
    let scope = core
        .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    let req = RefreshHarnessCapabilities {
        request_id: "r2".to_string(),
        harness_id: "A".to_string(),
        scope_id: scope.scope_id.clone(),
        selection: 2,
    };
    assert_eq!(
        err_code(core.harness_refresh_capabilities(&mut port, NOW, &req)),
        code::TEMPORARILY_UNAVAILABLE
    );
    assert_eq!(port.catalog_calls, 1);
    assert_eq!(
        err_code(core.harness_refresh_capabilities(&mut port, NOW, &req)),
        code::TEMPORARILY_UNAVAILABLE
    );
    assert_eq!(port.catalog_calls, 1);
}

#[test]
fn refresh_dedup_replay_pending_and_request_conflict() {
    let mut world = fresh();
    let req = RefreshHarnessCapabilities {
        request_id: "r-dup".to_string(),
        harness_id: "A".to_string(),
        scope_id: world.scope.scope_id.clone(),
        selection: 1,
    };
    let mut port = MockPort {
        page: Some(page(&world.scope, &facts_full(), 1, 2)),
        ..Default::default()
    };
    let first = world
        .core
        .harness_refresh_capabilities(&mut port, NOW, &req)
        .unwrap();
    assert!(!first.replayed);
    let second = world
        .core
        .harness_refresh_capabilities(&mut port, NOW, &req)
        .unwrap();
    assert!(second.replayed);
    assert_eq!(port.catalog_calls, 1);
    // Same requestId with different parameters is a conflict even when
    // the parameters would also be stale.
    let drifted = RefreshHarnessCapabilities {
        selection: 99,
        ..req.clone()
    };
    assert_eq!(
        err_code(
            world
                .core
                .harness_refresh_capabilities(&mut port, NOW, &drifted)
        ),
        code::REQUEST_MISMATCH
    );
    assert_eq!(port.catalog_calls, 1);
    // A pending record (crashed between register and finish) blocks repeats.
    let pending_req = RefreshHarnessCapabilities {
        request_id: "r-pending".to_string(),
        harness_id: "A".to_string(),
        scope_id: world.scope.scope_id.clone(),
        selection: 1,
    };
    {
        let tx = world.core.db.transaction().unwrap();
        reads::read_log_insert(
            &tx,
            &reads::ReadLogRow {
                request_id: "r-pending".to_string(),
                action: "RefreshHarnessCapabilities".to_string(),
                params: fingerprint(&pending_req).unwrap(),
                outcome: "pending".to_string(),
            },
        )
        .unwrap();
        tx.commit().unwrap();
    }
    assert_eq!(
        err_code(
            world
                .core
                .harness_refresh_capabilities(&mut port, NOW, &pending_req)
        ),
        code::OUTCOME_UNCERTAIN
    );
    assert_eq!(port.catalog_calls, 1);
}

#[test]
fn refresh_drops_late_drifted_or_older_responses() {
    let mut world = fresh();
    // Drifted scope identity: dropped, catalog and events unchanged.
    let mut drifted = page(&world.scope, &facts_full(), 1, 2);
    drifted.scope_key = "stale-selection".to_string();
    let mut port = MockPort {
        page: Some(drifted),
        ..Default::default()
    };
    let req = RefreshHarnessCapabilities {
        request_id: "r-late".to_string(),
        harness_id: "A".to_string(),
        scope_id: world.scope.scope_id.clone(),
        selection: 1,
    };
    assert_eq!(
        err_code(
            world
                .core
                .harness_refresh_capabilities(&mut port, NOW, &req)
        ),
        code::REVISION_MISMATCH
    );
    assert_eq!(port.catalog_calls, 1);
    assert_eq!(world.core.harness_events().unwrap().len(), 1);
    // Wrong generation: dropped as well.
    let mut wrong_gen = page(&world.scope, &facts_full(), 99, 2);
    wrong_gen.generation = 99;
    let mut port = MockPort {
        page: Some(wrong_gen),
        ..Default::default()
    };
    assert_eq!(
        err_code(world.core.harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-gen".to_string(),
                ..req.clone()
            },
        )),
        code::REVISION_MISMATCH
    );
    assert_eq!(world.core.harness_events().unwrap().len(), 1);
    // Older revision never rolls back the accepted revision 2.
    let mut port = MockPort {
        page: Some(page(&world.scope, &facts_full(), 1, 2)),
        ..Default::default()
    };
    world
        .core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-up".to_string(),
                harness_id: "A".to_string(),
                scope_id: world.scope.scope_id.clone(),
                selection: 1,
            },
        )
        .unwrap();
    let mut port = MockPort {
        page: Some(page(&world.scope, &facts_full(), 1, 1)),
        ..Default::default()
    };
    assert_eq!(
        err_code(world.core.harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-old".to_string(),
                harness_id: "A".to_string(),
                scope_id: world.scope.scope_id.clone(),
                selection: 1,
            },
        )),
        code::REVISION_MISMATCH
    );
    assert_eq!(world.core.harness_events().unwrap().len(), 2);
    let caps = registry::caps_current(&world.core.db, "A", &world.scope.scope_id)
        .unwrap()
        .unwrap();
    assert_eq!(caps.revision, 2);
}

#[test]
fn generation_advance_invalidates_old_basis() {
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let generation = world
        .core
        .harness_advance_generation("A", None, NOW)
        .unwrap();
    assert_eq!(generation, 2);
    // A generation event marks the old snapshot invalid.
    assert!(world
        .core
        .harness_events()
        .unwrap()
        .iter()
        .any(|e| matches!(
            e,
            HarnessEvent::CapabilitiesChanged(c) if c.reason == "generation"
        )));
    // Old scope preview and refresh are stale with zero external effect.
    let stale_req = world.resume_req(&session.id);
    assert_eq!(err_code(world.preview(&stale_req)), code::REVISION_MISMATCH);
    let mut port = MockPort::default();
    let req = RefreshHarnessCapabilities {
        request_id: "r-old".to_string(),
        harness_id: "A".to_string(),
        scope_id: world.scope.scope_id.clone(),
        selection: 1,
    };
    assert_eq!(
        err_code(
            world
                .core
                .harness_refresh_capabilities(&mut port, NOW, &req)
        ),
        code::REVISION_MISMATCH
    );
    assert_eq!(port.catalog_calls, 0);
    // A late catalog from the old generation never re-lights the old state.
    let new_scope = world
        .core
        .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    let late = page(&new_scope, &facts_full(), 1, 5);
    let mut port = MockPort {
        page: Some(late),
        ..Default::default()
    };
    assert_eq!(
        err_code(world.core.harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-late".to_string(),
                harness_id: "A".to_string(),
                scope_id: new_scope.scope_id.clone(),
                selection: new_scope.selection,
            },
        )),
        code::REVISION_MISMATCH
    );
    // No catalog was accepted from the late response.
    assert!(
        registry::caps_current(&world.core.db, "A", &new_scope.scope_id)
            .unwrap()
            .is_none()
    );
}

mod validity;
