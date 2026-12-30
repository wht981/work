use super::{
    err_code, facts_full, fresh, grant, harness, new_req, page, refresh, MockPort, World, EXPIRES,
    NOW,
};
use crate::harness::{CatalogPage, ChatPin, ChatTargetPin, ScopeSnapshot};
use handoff::api::code;
use handoff::api::harness::{InspectNativeSession, ReadHarness, SubscribeNativeSession};

fn query() -> ReadHarness {
    ReadHarness {
        chat_id: "W".into(),
        harness_id: None,
        session_id: None,
    }
}

pub(super) fn select_b(world: &mut World, account: &str, profile: &str) -> ScopeSnapshot {
    let core = &mut world.core;
    core.harness_register(&harness("B", "vendorA", account, profile), None)
        .unwrap();
    core.harness_register_read_grant(&grant("gb", "vendorA", account, profile, EXPIRES))
        .unwrap();
    let b = core
        .harness_select_scope("W", "B", Some("loc1".into()), facts_full())
        .unwrap();
    let mut port = MockPort {
        page: Some(page(&b, &facts_full(), 1, 1)),
        ..Default::default()
    };
    core.harness_refresh_capabilities(&mut port, NOW, &refresh(&b, "b"))
        .unwrap();
    b
}

#[test]
fn same_model_before_binding_is_scoped_by_chat_and_profile() {
    let mut w = fresh();
    w.scope_for("elsewhere", &facts_full(), 90);
    let b = select_b(&mut w, "account1", "profile2");
    let view = w.core.harness_read(NOW, &query()).unwrap();
    assert!(view.sessions.is_empty());
    assert_eq!(view.harnesses.len(), 2);
    assert_eq!(view.capabilities.len(), 2);
    for (scope, profile) in [(&w.scope, "profile1"), (&b, "profile2")] {
        let env = view
            .harnesses
            .iter()
            .find(|h| h.id == scope.harness_id)
            .unwrap();
        assert_eq!(env.profile_id, profile);
        let caps = view
            .capabilities
            .iter()
            .find(|c| c.harness_id == env.id)
            .unwrap();
        assert_eq!(caps.scope_id, scope.scope_id);
        assert_eq!(caps.revision, 1);
        assert_eq!(caps.model_ids, ["m7"]);
    }
    w.core.harness_revoke_read_grant("gb").unwrap();
    let visible = w.core.harness_read(NOW, &query()).unwrap();
    assert_eq!(visible.harnesses.len(), 1);
    assert_eq!(visible.capabilities.len(), 1);
    assert_eq!(visible.harnesses[0].id, "A");
}

pub(super) fn pins(route_id: String) -> (ChatPin, ChatTargetPin) {
    let chat = ChatPin {
        id: "W".into(),
        revision: 1,
        target_revision: 1,
        target_id: Some("t".into()),
        location_id: Some("loc1".into()),
        source_chat_id: None,
        cutoff_message_id: None,
        cutoff_revision: None,
    };
    let target = ChatTargetPin {
        id: "t".into(),
        chat_id: "W".into(),
        route_id,
        location_id: Some("loc1".into()),
        options_id: None,
        bot_id: None,
        bot_config_version: None,
    };
    (chat, target)
}

#[test]
fn account_switch_invalidates_route_even_after_switching_back() {
    let mut w = fresh();
    let s = w.bind_session("W", "thread");
    let req = w.resume_req(&s.id);
    let (chat, target) = pins(w.preview(&req).unwrap().route.unwrap().id);
    assert!(w.core.harness_resolve_target(&chat, &target).is_ok());
    let b = select_b(&mut w, "account2", "profile1");
    assert_eq!(
        err_code(w.core.harness_resolve_target(&chat, &target)),
        code::REVISION_MISMATCH
    );
    let old = ReadHarness {
        harness_id: Some("A".into()),
        session_id: Some(s.id.clone()),
        ..query()
    };
    assert_eq!(w.core.harness_read(NOW, &old).unwrap().sessions, [s]);
    let wrong = ReadHarness {
        harness_id: Some("B".into()),
        ..old.clone()
    };
    assert_eq!(
        err_code(w.core.harness_read(NOW, &wrong)),
        code::TARGET_MISMATCH
    );
    let mut switched = req.clone();
    switched.harness_id = b.harness_id;
    switched.selection = b.selection;
    switched.scope_id = b.scope_id;
    assert_eq!(err_code(w.preview(&switched)), code::TARGET_MISMATCH);
    w.scope_for("W", &facts_full(), 1);
    assert_eq!(
        err_code(w.core.harness_resolve_target(&chat, &target)),
        code::REVISION_MISMATCH
    );
    w.core.harness_revoke_read_grant("g1").unwrap();
    assert_eq!(
        err_code(w.core.harness_read(NOW, &old)),
        code::NOT_PERMITTED
    );
}

#[test]
fn old_and_foreign_scopes_never_probe_or_keep_subscriptions() {
    let mut w = fresh();
    let s = w.bind_session("W", "thread");
    let mut port = MockPort {
        handle: Some("handle".into()),
        ..Default::default()
    };
    let sub = SubscribeNativeSession {
        request_id: "s".into(),
        session_id: s.id.clone(),
        scope_id: w.scope.scope_id.clone(),
        until: EXPIRES.into(),
    };
    let handle = w
        .core
        .harness_subscribe_session(&mut port, NOW, &sub)
        .unwrap();
    let other = w.scope_for("other", &facts_full(), 2);
    select_b(&mut w, "account2", "profile1");
    for scope in [&w.scope, &other] {
        let req = InspectNativeSession {
            request_id: format!("i-{}", scope.scope_id),
            session_id: s.id.clone(),
            scope_id: scope.scope_id.clone(),
        };
        assert!(w
            .core
            .harness_inspect_session(&mut port, NOW, &req)
            .is_err());
        let again = SubscribeNativeSession {
            request_id: format!("s-{}", scope.scope_id),
            scope_id: scope.scope_id.clone(),
            ..sub.clone()
        };
        assert!(w
            .core
            .harness_subscribe_session(&mut port, NOW, &again)
            .is_err());
    }
    assert_eq!((port.inspect_calls, port.subscribe_calls), (0, 1));
    for _ in 0..2 {
        assert_eq!(
            w.core
                .harness_poll_subscription(&mut port, &handle.subscription_id, NOW)
                .unwrap(),
            "stopped"
        );
    }
    assert_eq!(port.unsubscribed, ["handle"]);
}

#[test]
fn offline_catalog_is_timestamped_and_cannot_back_a_route() {
    let mut w = fresh();
    let preview = new_req(&w.scope, Some("m7"));
    let (chat, target) = pins(w.preview(&preview).unwrap().route.unwrap().id);
    let mut port = MockPort::default();
    let req = refresh(&w.scope, "offline");
    for _ in 0..2 {
        assert_eq!(
            err_code(w.core.harness_refresh_capabilities(&mut port, NOW, &req)),
            code::TEMPORARILY_UNAVAILABLE
        );
    }
    assert_eq!(port.catalog_calls, 1);
    assert!(w.preview(&preview).is_err());
    assert!(w.core.harness_resolve_target(&chat, &target).is_err());
    let view = w.core.harness_read(NOW, &query()).unwrap();
    assert_eq!(view.capabilities[0].observed_at, NOW);
    assert!(!view.limitations.is_empty());
    port.page = Some(page(&w.scope, &facts_full(), 1, 2));
    w.core
        .harness_refresh_capabilities(&mut port, NOW, &refresh(&w.scope, "recover"))
        .unwrap();
    assert!(w.preview(&preview).is_ok());
    assert!(w.core.harness_resolve_target(&chat, &target).is_err());
}

#[test]
fn same_revision_conflicts_cannot_revalidate_the_last_good_catalog() {
    let mut w = fresh();
    let preview = new_req(&w.scope, Some("m7"));
    let (chat, pin) = pins(w.preview(&preview).unwrap().route.unwrap().id);
    let good = page(&w.scope, &facts_full(), 1, 1);
    let mut port = MockPort {
        page: Some(good.clone()),
        ..Default::default()
    };
    let confirmed = w.refresh(&mut port, "unchanged").unwrap();
    assert_eq!(confirmed.capabilities.id, "hcaps-1");
    assert!(w.core.harness_resolve_target(&chat, &pin).is_ok());
    for (i, changed) in [
        CatalogPage {
            evidence_id: "different".into(),
            ..good.clone()
        },
        CatalogPage {
            model_ids: vec!["other".into()],
            ..good.clone()
        },
        CatalogPage {
            observed_at: super::PAST.into(),
            ..good.clone()
        },
        CatalogPage {
            expires_at: "2026-12-25T00:01:00Z".into(),
            ..good.clone()
        },
    ]
    .into_iter()
    .enumerate()
    {
        port.page = Some(changed);
        let id = format!("conflict-{i}");
        for _ in 0..2 {
            assert_eq!(err_code(w.refresh(&mut port, &id)), code::REVISION_MISMATCH);
        }
        assert!(w.refresh(&mut port, "unchanged").unwrap().replayed);
        assert_eq!(port.catalog_calls, 2 + i);
        assert!(w.preview(&preview).is_err());
        assert!(w.core.harness_resolve_target(&chat, &pin).is_err());
        let view = w.core.harness_read(NOW, &query()).unwrap();
        assert_eq!(
            view.capabilities.as_slice(),
            std::slice::from_ref(&confirmed.capabilities)
        );
        assert!(!view.limitations.is_empty());
        assert_eq!(w.core.harness_events().unwrap().len(), 1);
    }
}

#[test]
fn supplementary_pages_intersect_observation_and_expiry_as_instants() {
    let mut w = fresh();
    let start = "2026-12-25T07:59:59.500+08:00";
    let end = "2026-12-25T00:00:01Z";
    let mut port = MockPort {
        page: Some(CatalogPage {
            complete: false,
            observed_at: start.into(),
            expires_at: end.into(),
            ..page(&w.scope, &facts_full(), 1, 2)
        }),
        ..Default::default()
    };
    w.refresh(&mut port, "first").unwrap();
    port.page = Some(CatalogPage {
        observed_at: "2026-12-25T08:59:59+09:00".into(),
        model_ids: vec!["other-model".into()],
        actions: vec!["inspect".into()],
        ..page(&w.scope, &facts_full(), 1, 3)
    });
    let caps = w.refresh(&mut port, "last").unwrap().capabilities;
    assert_eq!(caps.observed_at, start);
    assert_eq!(caps.expires_at, end);
    let req = new_req(&w.scope, Some("m7"));
    assert!(w
        .core
        .harness_preview_route("2026-12-24T23:59:59.499Z", &req)
        .is_err());
    assert!(w.core.harness_preview_route(start, &req).is_ok());
    assert!(w.core.harness_preview_route(end, &req).is_err());
}

#[test]
fn touching_page_windows_do_not_complete_the_catalog() {
    let mut w = fresh();
    let split = "2026-12-25T00:00:01Z";
    let mut port = MockPort {
        page: Some(CatalogPage {
            complete: false,
            expires_at: split.into(),
            ..page(&w.scope, &facts_full(), 1, 2)
        }),
        ..Default::default()
    };
    let first = w.refresh(&mut port, "first").unwrap();
    let mut conflicting = port.page.take().unwrap();
    conflicting.model_ids = vec!["other-model".into()];
    port.page = Some(CatalogPage {
        observed_at: split.into(),
        ..page(&w.scope, &facts_full(), 1, 3)
    });
    assert_eq!(
        err_code(w.refresh(&mut port, "disjoint")),
        code::REVISION_MISMATCH
    );
    port.page = Some(conflicting);
    let partial = w.refresh(&mut port, "partial-conflict").unwrap();
    assert_eq!(partial.missing.as_deref(), Some(code::REVISION_MISMATCH));
    assert_eq!(partial.capabilities, first.capabilities);
    assert!(w.preview(&new_req(&w.scope, Some("m7"))).is_err());
    let view = w.core.harness_read(split, &query()).unwrap();
    assert_eq!(view.capabilities[0].revision, 2);
    assert!(!view.capabilities[0].complete);
    assert_eq!(w.core.harness_events().unwrap().len(), 2);
}

#[test]
fn forged_pages_never_persist_payload_or_replace_good_catalog() {
    let mut w = fresh();
    let preview = new_req(&w.scope, Some("m7"));
    let (chat, target) = pins(w.preview(&preview).unwrap().route.unwrap().id);
    let good = page(&w.scope, &facts_full(), 1, 2);
    let sample = "Bearer private-fixture";
    let invalid = [
        CatalogPage {
            evidence_id: "".into(),
            ..good.clone()
        },
        CatalogPage {
            observed_at: "unknown".into(),
            ..good.clone()
        },
        CatalogPage {
            observed_at: EXPIRES.into(),
            ..good.clone()
        },
        CatalogPage {
            model_ids: vec![sample.into()],
            ..good.clone()
        },
        CatalogPage {
            evidence_id: sample.into(),
            ..good.clone()
        },
        CatalogPage {
            actions: vec![sample.into()],
            ..good.clone()
        },
        CatalogPage {
            complete: false,
            missing: Some(sample.into()),
            ..good
        },
    ];
    for (i, bad) in invalid.into_iter().enumerate() {
        let mut port = MockPort {
            page: Some(bad),
            ..Default::default()
        };
        let req = refresh(&w.scope, &format!("forged-{i}"));
        let result = w.core.harness_refresh_capabilities(&mut port, NOW, &req);
        assert!(result.is_err(), "sample {i}");
        assert!(!format!("{result:?}").contains(sample));
        assert_eq!(w.core.harness_events().unwrap().len(), 1);
        assert!(w.core.harness_resolve_target(&chat, &target).is_err());
        let log = crate::harness::store::reads::read_log(&w.core.db, &req.request_id)
            .unwrap()
            .unwrap();
        assert!(!log.outcome.contains(sample));
    }
    let view = w.core.harness_read(NOW, &query()).unwrap();
    assert_eq!(view.capabilities[0].revision, 1);
    assert!(!format!("{view:?}").contains(sample));
}

#[test]
fn supplemental_pages_and_expiry_are_isolated_by_scope() {
    let mut w = fresh();
    let deadline = "2026-12-25T00:00:01Z";
    let first = CatalogPage {
        complete: false,
        expires_at: deadline.into(),
        ..page(&w.scope, &facts_full(), 1, 2)
    };
    let mut port = MockPort {
        page: Some(first),
        ..Default::default()
    };
    w.core
        .harness_refresh_capabilities(&mut port, NOW, &refresh(&w.scope, "first"))
        .unwrap();
    port.page = Some(page(&w.scope, &facts_full(), 1, 3));
    let result = w
        .core
        .harness_refresh_capabilities(&mut port, NOW, &refresh(&w.scope, "last"))
        .unwrap();
    assert_eq!(result.capabilities.expires_at, deadline);
    let other = w.scope_for("other", &facts_full(), 99);
    assert_eq!(w.core.harness_sweep(deadline, None).unwrap(), 1);
    assert_eq!(w.core.harness_sweep(deadline, None).unwrap(), 0);
    let mut req = new_req(&w.scope, Some("m7"));
    assert_eq!(
        err_code(w.core.harness_preview_route(deadline, &req)),
        code::AUTHORIZATION_EXPIRED
    );
    req.chat_id = other.chat_id;
    req.selection = other.selection;
    req.scope_id = other.scope_id;
    assert!(w.core.harness_preview_route(deadline, &req).is_ok());
}

#[test]
fn upgraded_client_stops_delivery_and_defers_handle_release_once() {
    let mut w = fresh();
    let s = w.bind_session("W", "thread");
    let mut port = MockPort {
        handle: Some("held".into()),
        ..Default::default()
    };
    let sub = SubscribeNativeSession {
        request_id: "listen".into(),
        session_id: s.id,
        scope_id: w.scope.scope_id,
        until: EXPIRES.into(),
    };
    let handle = w
        .core
        .harness_subscribe_session(&mut port, NOW, &sub)
        .unwrap();
    let mut upgraded = harness("A", "vendorA", "account1", "profile1");
    upgraded.client_version = "c2".into();
    w.core.harness_register(&upgraded, Some(1)).unwrap();
    assert_eq!(
        w.core
            .harness_poll_subscription(&mut port, &handle.subscription_id, NOW)
            .unwrap(),
        "stopped"
    );
    for _ in 0..2 {
        w.core.harness_sweep(NOW, Some(&mut port)).unwrap();
    }
    assert_eq!(port.unsubscribed, ["held"]);
    assert_eq!(port.subscribe_calls, 1);
}

#[test]
fn generation_change_during_read_discards_reply_without_replaying_the_probe() {
    let w = fresh();
    let path = std::env::temp_dir().join(format!(
        "work154-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    w.core.db.backup(rusqlite::MAIN_DB, &path, None).unwrap();
    let mut core = crate::Core::open(&path).unwrap();
    let mut changed = crate::Core::open(&path).unwrap();
    let mut port = MockPort {
        page: Some(page(&w.scope, &facts_full(), 1, 2)),
        // Simulate a host event between the two committed phases.
        before_catalog_reply: Some(Box::new(move || {
            changed.harness_advance_generation("A", None, NOW).unwrap();
        })),
        ..Default::default()
    };
    let req = refresh(&w.scope, "late");
    for _ in 0..2 {
        assert_eq!(
            err_code(core.harness_refresh_capabilities(&mut port, NOW, &req)),
            code::REVISION_MISMATCH
        );
    }
    assert_eq!(port.catalog_calls, 1);
    let view = core.harness_read(NOW, &query()).unwrap();
    assert_eq!(view.capabilities[0].revision, 1);
    assert!(view.limitations.iter().any(|l| l.contains("旧代次")));
    drop(core);
    std::fs::remove_file(path).unwrap();
}

mod evidence;
