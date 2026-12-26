use super::{err_code, facts_full, fresh, grant, harness, page, MockPort, EXPIRES, NOW};
use crate::harness::{HarnessEvent, NativeObservation, MODE_NEW};
use crate::Core;
use handoff::api::code;
use handoff::api::harness::{
    InspectNativeSession, ReadHarness, RefreshHarnessCapabilities, SubscribeNativeSession,
};

#[test]
fn persistence_reopen_keeps_dedup_events_and_bindings() {
    let path = std::env::temp_dir().join(format!(
        "work-harness-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let scope_id;
    let subscription_id;
    {
        let mut core = Core::open(&path).unwrap();
        core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
            .unwrap();
        core.harness_register_read_grant(&grant("g1", "vendorA", "account1", "profile1", EXPIRES))
            .unwrap();
        let scope = core
            .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
            .unwrap();
        scope_id = scope.scope_id.clone();
        let mut port = MockPort {
            page: Some(page(&scope, &facts_full(), 1, 1)),
            handle: Some("h1".to_string()),
            ..Default::default()
        };
        core.harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-catalog".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope.scope_id.clone(),
                selection: 1,
            },
        )
        .unwrap();
        let intent = core
            .harness_register_intent("W", "A", MODE_NEW, None, None, &scope.scope_id, None)
            .unwrap();
        let session = core
            .harness_bind_session(&intent, "a7", "run-1", true)
            .unwrap();
        let view = core
            .harness_subscribe_session(
                &mut port,
                NOW,
                &SubscribeNativeSession {
                    request_id: "r-sub".to_string(),
                    session_id: session.id.clone(),
                    scope_id: scope.scope_id.clone(),
                    until: EXPIRES.to_string(),
                },
            )
            .unwrap();
        subscription_id = view.subscription_id;
    }
    {
        let mut core = Core::open(&path).unwrap();
        let mut port = MockPort::default();
        // Replay of the catalog read: zero port calls across the reopen.
        let outcome = core
            .harness_refresh_capabilities(
                &mut port,
                NOW,
                &RefreshHarnessCapabilities {
                    request_id: "r-catalog".to_string(),
                    harness_id: "A".to_string(),
                    scope_id: scope_id.clone(),
                    selection: 1,
                },
            )
            .unwrap();
        assert!(outcome.replayed);
        assert_eq!(port.catalog_calls, 0);
        // Bindings and events survived.
        let view = core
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
        assert!(core
            .harness_events()
            .unwrap()
            .iter()
            .any(|e| matches!(e, HarnessEvent::SessionBound(_))));
        assert_eq!(
            core.harness_poll_subscription(&mut port, &subscription_id, NOW)
                .unwrap(),
            "active"
        );
        // The requestId conflict rule survived too.
        let drifted = RefreshHarnessCapabilities {
            request_id: "r-catalog".to_string(),
            harness_id: "A".to_string(),
            scope_id: scope_id.clone(),
            selection: 7,
        };
        assert_eq!(
            err_code(core.harness_refresh_capabilities(&mut port, NOW, &drifted)),
            code::REQUEST_MISMATCH
        );
    }
    let _ = std::fs::remove_file(path);
}

#[test]
fn dedup_fingerprint_ignores_field_order() {
    // The same logical request parsed from JSON documents with different
    // field order fingerprints identically: replay, never mismatch.
    let mut world = fresh();
    let scope_id = world.scope.scope_id.clone();
    let a: RefreshHarnessCapabilities = serde_json::from_str(&format!(
        r#"{{"requestId":"r-fp","harnessId":"A","scopeId":"{scope_id}","selection":1}}"#
    ))
    .unwrap();
    let b: RefreshHarnessCapabilities = serde_json::from_str(&format!(
        r#"{{"selection":1,"scopeId":"{scope_id}","harnessId":"A","requestId":"r-fp"}}"#
    ))
    .unwrap();
    let mut port = MockPort {
        page: Some(page(&world.scope, &facts_full(), 1, 2)),
        ..Default::default()
    };
    let first = world
        .core
        .harness_refresh_capabilities(&mut port, NOW, &a)
        .unwrap();
    assert!(!first.replayed);
    let second = world
        .core
        .harness_refresh_capabilities(&mut port, NOW, &b)
        .unwrap();
    assert!(second.replayed, "字段顺序不同的同一请求按重放处理");
    assert_eq!(port.catalog_calls, 1);
    // Same canonicalization for inspect.
    let session = world.bind_session("W", "a7");
    let ia: InspectNativeSession = serde_json::from_str(&format!(
        r#"{{"requestId":"r-fpi","sessionId":"{}","scopeId":"{scope_id}"}}"#,
        session.id
    ))
    .unwrap();
    let ib: InspectNativeSession = serde_json::from_str(&format!(
        r#"{{"scopeId":"{scope_id}","sessionId":"{}","requestId":"r-fpi"}}"#,
        session.id
    ))
    .unwrap();
    let mut port = MockPort {
        observation: Some(NativeObservation {
            native_thread: "a7".to_string(),
            reachable: true,
            history: vec![],
            verified_at: NOW.to_string(),
        }),
        ..Default::default()
    };
    world
        .core
        .harness_inspect_session(&mut port, NOW, &ia)
        .unwrap();
    let replay = world
        .core
        .harness_inspect_session(&mut port, NOW, &ib)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(port.inspect_calls, 1);
    // Subscribe uses the same canonical fingerprint: field order differs,
    // the logical request is a replay rather than a conflict.
    let sa: SubscribeNativeSession = serde_json::from_str(&format!(
        r#"{{"requestId":"r-fps","sessionId":"{}","scopeId":"{scope_id}","until":"2026-12-25T01:00:00Z"}}"#,
        session.id
    ))
    .unwrap();
    let sb: SubscribeNativeSession = serde_json::from_str(&format!(
        r#"{{"until":"2026-12-25T01:00:00Z","scopeId":"{scope_id}","sessionId":"{}","requestId":"r-fps"}}"#,
        session.id
    ))
    .unwrap();
    let mut port = MockPort {
        handle: Some("h-fp".to_string()),
        ..Default::default()
    };
    let first = world
        .core
        .harness_subscribe_session(&mut port, NOW, &sa)
        .unwrap();
    assert!(!first.replayed);
    let replay = world
        .core
        .harness_subscribe_session(&mut port, NOW, &sb)
        .unwrap();
    assert!(replay.replayed, "订阅字段顺序不同仍按重放处理");
    assert_eq!(port.subscribe_calls, 1);
    // Same requestId with a different deadline is still a mismatch.
    let conflict: SubscribeNativeSession = serde_json::from_str(&format!(
        r#"{{"requestId":"r-fps","sessionId":"{}","scopeId":"{scope_id}","until":"2026-12-25T02:00:00Z"}}"#,
        session.id
    ))
    .unwrap();
    assert_eq!(
        err_code(
            world
                .core
                .harness_subscribe_session(&mut port, NOW, &conflict)
        ),
        code::REQUEST_MISMATCH
    );
    assert_eq!(port.subscribe_calls, 1);
}
