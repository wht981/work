use super::{err_code, facts_full, fresh, grant, MockPort, EXPIRES, NOW, PAST};
use crate::harness::{HarnessEvent, NativeObservation, ScopeFacts};
use handoff::api::code;
use handoff::api::harness::{InspectNativeSession, SubscribeNativeSession};

#[test]
fn inspect_requires_side_effect_free_and_grant() {
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let req = InspectNativeSession {
        request_id: "r-inspect".to_string(),
        session_id: session.id.clone(),
        scope_id: world.scope.scope_id.clone(),
    };
    let mut port = MockPort {
        observation: Some(NativeObservation {
            native_thread: "a7".to_string(),
            reachable: true,
            history: vec!["m1".to_string()],
            verified_at: NOW.to_string(),
        }),
        ..Default::default()
    };
    let view = world
        .core
        .harness_inspect_session(&mut port, NOW, &req)
        .unwrap();
    assert!(view.reachable);
    assert_eq!(view.verified_at, NOW);
    assert_eq!(port.inspect_calls, 1);
    // Replay serves the recorded observation without a new call.
    let replay = world
        .core
        .harness_inspect_session(&mut port, NOW, &req)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(port.inspect_calls, 1);
    // Identity mismatch from the native side is isolated, revealing nothing.
    let mut port = MockPort {
        observation: Some(NativeObservation {
            native_thread: "different".to_string(),
            reachable: true,
            history: vec![],
            verified_at: NOW.to_string(),
        }),
        ..Default::default()
    };
    let req2 = InspectNativeSession {
        request_id: "r-inspect2".to_string(),
        ..req.clone()
    };
    assert_eq!(
        err_code(world.core.harness_inspect_session(&mut port, NOW, &req2)),
        code::NOT_PERMITTED
    );
    // Without proven side-effect-freedom there is no probe at all.
    let no_proof = ScopeFacts {
        inspect_side_effect_free: false,
        ..facts_full()
    };
    let scope = world.scope_for("W", &no_proof, 2);
    let mut port = MockPort::default();
    let req3 = InspectNativeSession {
        request_id: "r-inspect3".to_string(),
        session_id: session.id.clone(),
        scope_id: scope.scope_id.clone(),
    };
    assert_eq!(
        err_code(world.core.harness_inspect_session(&mut port, NOW, &req3)),
        code::CAPABILITY_MISSING
    );
    assert_eq!(port.inspect_calls, 0);
    // Revoked read grant: zero probes.
    world.core.harness_revoke_read_grant("g1").unwrap();
    assert_eq!(
        err_code(world.core.harness_inspect_session(&mut port, NOW, &req3)),
        code::AUTHORIZATION_WITHDRAWN
    );
    assert_eq!(port.inspect_calls, 0);
}

#[test]
fn subscribe_deadline_replay_and_cancel() {
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    // The effective deadline is the earliest of until, grants and catalog.
    world
        .core
        .harness_register_read_grant(&grant(
            "g-short",
            "vendorA",
            "account1",
            "profile1",
            "2026-12-26T00:00:00Z",
        ))
        .unwrap();
    let req = SubscribeNativeSession {
        request_id: "r-sub".to_string(),
        session_id: session.id.clone(),
        scope_id: world.scope.scope_id.clone(),
        until: EXPIRES.to_string(),
    };
    let mut port = MockPort {
        handle: Some("native-handle-1".to_string()),
        ..Default::default()
    };
    let view = world
        .core
        .harness_subscribe_session(&mut port, NOW, &req)
        .unwrap();
    assert_eq!(view.until, "2026-12-26T00:00:00Z");
    assert_eq!(port.subscribe_calls, 1);
    // Replay neither re-subscribes nor extends the deadline.
    let replay = world
        .core
        .harness_subscribe_session(&mut port, NOW, &req)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.subscription_id, view.subscription_id);
    assert_eq!(port.subscribe_calls, 1);
    // Poll revalidates identity, grant and deadline.
    assert_eq!(
        world
            .core
            .harness_poll_subscription(&mut port, &view.subscription_id, NOW)
            .unwrap(),
        "active"
    );
    // Cancel stops local delivery and releases the resource exactly once.
    assert!(world
        .core
        .harness_cancel_subscription(&mut port, &view.subscription_id)
        .unwrap());
    assert_eq!(port.unsubscribed, vec!["native-handle-1".to_string()]);
    assert!(!world
        .core
        .harness_cancel_subscription(&mut port, &view.subscription_id)
        .unwrap());
    assert_eq!(port.unsubscribed.len(), 1);
    assert_eq!(
        world
            .core
            .harness_poll_subscription(&mut port, &view.subscription_id, NOW)
            .unwrap(),
        "cancelled"
    );
}

#[test]
fn subscribe_refused_without_side_effect_free_or_live_deadline() {
    // Subscription that would wake or cannot be scoped: refused, no call.
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let no_proof = ScopeFacts {
        subscribe_side_effect_free: false,
        ..facts_full()
    };
    let scope = world.scope_for("W", &no_proof, 2);
    let req = SubscribeNativeSession {
        request_id: "r-sub".to_string(),
        session_id: session.id.clone(),
        scope_id: scope.scope_id.clone(),
        until: EXPIRES.to_string(),
    };
    let mut port = MockPort::default();
    assert_eq!(
        err_code(world.core.harness_subscribe_session(&mut port, NOW, &req)),
        code::CAPABILITY_MISSING
    );
    assert_eq!(port.subscribe_calls, 0);
    // A deadline already in the past refuses without any call.
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let past_req = SubscribeNativeSession {
        request_id: "r-sub2".to_string(),
        session_id: session.id.clone(),
        scope_id: world.scope.scope_id.clone(),
        until: PAST.to_string(),
    };
    let mut port = MockPort::default();
    assert_eq!(
        err_code(
            world
                .core
                .harness_subscribe_session(&mut port, NOW, &past_req)
        ),
        code::AUTHORIZATION_EXPIRED
    );
    assert_eq!(port.subscribe_calls, 0);
}

#[test]
fn subscription_stops_on_revoke_expiry_and_generation() {
    // Revocation stops delivery without auto-resubscribing.
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let req = SubscribeNativeSession {
        request_id: "r-sub".to_string(),
        session_id: session.id.clone(),
        scope_id: world.scope.scope_id.clone(),
        until: EXPIRES.to_string(),
    };
    let mut port = MockPort {
        handle: Some("h1".to_string()),
        ..Default::default()
    };
    let view = world
        .core
        .harness_subscribe_session(&mut port, NOW, &req)
        .unwrap();
    world.core.harness_revoke_read_grant("g1").unwrap();
    assert_eq!(
        world
            .core
            .harness_poll_subscription(&mut port, &view.subscription_id, NOW)
            .unwrap(),
        "stopped"
    );
    assert_eq!(port.unsubscribed, vec!["h1".to_string()]);
    // Generation change stops the old handle and releases it.
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let req = SubscribeNativeSession {
        request_id: "r-sub".to_string(),
        session_id: session.id.clone(),
        scope_id: world.scope.scope_id.clone(),
        until: EXPIRES.to_string(),
    };
    let mut port = MockPort {
        handle: Some("h2".to_string()),
        ..Default::default()
    };
    let view = world
        .core
        .harness_subscribe_session(&mut port, NOW, &req)
        .unwrap();
    world
        .core
        .harness_advance_generation("A", Some(&mut port), NOW)
        .unwrap();
    assert_eq!(port.unsubscribed, vec!["h2".to_string()]);
    assert_eq!(
        world
            .core
            .harness_poll_subscription(&mut port, &view.subscription_id, NOW)
            .unwrap(),
        "stopped"
    );
    // Sweep stops subscriptions past their deadline.
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let req = SubscribeNativeSession {
        request_id: "r-sub".to_string(),
        session_id: session.id.clone(),
        scope_id: world.scope.scope_id.clone(),
        until: "2026-12-25T01:00:00Z".to_string(),
    };
    let mut port = MockPort {
        handle: Some("h3".to_string()),
        ..Default::default()
    };
    let view = world
        .core
        .harness_subscribe_session(&mut port, NOW, &req)
        .unwrap();
    world
        .core
        .harness_sweep("2026-12-25T02:00:00Z", None)
        .unwrap();
    assert_eq!(
        world
            .core
            .harness_poll_subscription(&mut port, &view.subscription_id, "2026-12-25T02:00:00Z")
            .unwrap(),
        "stopped"
    );
}

#[test]
fn sweep_emits_expired_event_once() {
    let mut world = fresh();
    let after = "2027-02-01T00:00:00Z";
    assert_eq!(world.core.harness_sweep(after, None).unwrap(), 1);
    assert_eq!(world.core.harness_sweep(after, None).unwrap(), 0);
    assert!(world
        .core
        .harness_events()
        .unwrap()
        .iter()
        .any(|e| matches!(
            e,
            HarnessEvent::CapabilitiesChanged(c) if c.reason == "expired" && c.revision == 1
        )));
}

#[test]
fn sweep_releases_expired_handles_once() {
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let req = SubscribeNativeSession {
        request_id: "r-sub".to_string(),
        session_id: session.id.clone(),
        scope_id: world.scope.scope_id.clone(),
        until: "2026-12-25T01:00:00Z".to_string(),
    };
    let mut port = MockPort {
        handle: Some("h9".to_string()),
        ..Default::default()
    };
    let view = world
        .core
        .harness_subscribe_session(&mut port, NOW, &req)
        .unwrap();
    // A port-equipped sweep stops the expired subscription and releases
    // its external handle, symmetric with cancel/poll/generation advance.
    world
        .core
        .harness_sweep("2026-12-25T02:00:00Z", Some(&mut port))
        .unwrap();
    assert_eq!(port.unsubscribed, vec!["h9".to_string()]);
    // A second sweep finds nothing active: no double release.
    world
        .core
        .harness_sweep("2026-12-25T03:00:00Z", Some(&mut port))
        .unwrap();
    assert_eq!(port.unsubscribed.len(), 1);
    // Poll reports the terminal state without releasing again.
    assert_eq!(
        world
            .core
            .harness_poll_subscription(&mut port, &view.subscription_id, "2026-12-25T03:00:00Z")
            .unwrap(),
        "stopped"
    );
    assert_eq!(port.unsubscribed.len(), 1);
}

#[test]
fn sweep_without_port_defers_handle_release_once() {
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let req = SubscribeNativeSession {
        request_id: "r-sub-pending".to_string(),
        session_id: session.id.clone(),
        scope_id: world.scope.scope_id.clone(),
        until: "2026-12-25T01:00:00Z".to_string(),
    };
    let mut port = MockPort {
        handle: Some("h-pending".to_string()),
        ..Default::default()
    };
    let view = world
        .core
        .harness_subscribe_session(&mut port, NOW, &req)
        .unwrap();
    // Without a port the sweep stops delivery locally but keeps the
    // handle recorded for a later port-equipped sweep.
    world
        .core
        .harness_sweep("2026-12-25T02:00:00Z", None)
        .unwrap();
    assert!(port.unsubscribed.is_empty());
    assert_eq!(
        world
            .core
            .harness_poll_subscription(&mut port, &view.subscription_id, "2026-12-25T02:00:00Z")
            .unwrap(),
        "stopped"
    );
    assert!(port.unsubscribed.is_empty());
    // The next port-equipped sweep releases the pending handle once.
    world
        .core
        .harness_sweep("2026-12-25T02:00:00Z", Some(&mut port))
        .unwrap();
    assert_eq!(port.unsubscribed, vec!["h-pending".to_string()]);
    // Repeated sweeps and cancellation do not release it again.
    world
        .core
        .harness_sweep("2026-12-25T02:00:00Z", Some(&mut port))
        .unwrap();
    assert!(!world
        .core
        .harness_cancel_subscription(&mut port, &view.subscription_id)
        .unwrap());
    assert_eq!(port.unsubscribed.len(), 1);

    // A subscription released by poll or cancel is never released by a
    // later sweep either.
    let req2 = SubscribeNativeSession {
        request_id: "r-sub-cancel".to_string(),
        session_id: session.id.clone(),
        scope_id: world.scope.scope_id.clone(),
        until: "2026-12-25T03:00:00Z".to_string(),
    };
    let mut port2 = MockPort {
        handle: Some("h-cancel".to_string()),
        ..Default::default()
    };
    let view2 = world
        .core
        .harness_subscribe_session(&mut port2, "2026-12-25T02:00:00Z", &req2)
        .unwrap();
    assert!(world
        .core
        .harness_cancel_subscription(&mut port2, &view2.subscription_id)
        .unwrap());
    assert_eq!(port2.unsubscribed, vec!["h-cancel".to_string()]);
    world
        .core
        .harness_sweep("2026-12-25T04:00:00Z", Some(&mut port2))
        .unwrap();
    assert_eq!(port2.unsubscribed.len(), 1);
}

mod reconcile;
mod reopen;
