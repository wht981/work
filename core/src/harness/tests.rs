//! Module tests for the harness domain. All external effects are counted
//! on a scripted mock port; rejection paths assert zero port calls and
//! zero state changes. Timestamps are fixed UTC ISO-8601 strings.
use super::store;
use super::*;
use crate::Core;
use handoff::api::code;

const NOW: &str = "2026-12-25T00:00:00Z";
const EXPIRES: &str = "2027-01-01T00:00:00Z";
const PAST: &str = "2026-12-24T00:00:00Z";

#[derive(Default)]
struct MockPort {
    catalog_calls: usize,
    inspect_calls: usize,
    subscribe_calls: usize,
    unsubscribed: Vec<String>,
    page: Option<CatalogPage>,
    observation: Option<NativeObservation>,
    handle: Option<String>,
}

impl HarnessPort for MockPort {
    fn read_catalog(&mut self, _request: &CatalogRequest) -> Option<CatalogPage> {
        self.catalog_calls += 1;
        self.page.clone()
    }
    fn inspect(&mut self, _request: &InspectRequest) -> Option<NativeObservation> {
        self.inspect_calls += 1;
        self.observation.clone()
    }
    fn subscribe(&mut self, _request: &SubscribeRequest) -> Option<String> {
        self.subscribe_calls += 1;
        self.handle.clone()
    }
    fn unsubscribe(&mut self, handle: &str) {
        self.unsubscribed.push(handle.to_string());
    }
}

fn harness(id: &str, source: &str, account: &str, profile: &str) -> Harness {
    Harness {
        id: id.to_string(),
        revision: 0,
        display_name: "前端".to_string(),
        source_id: source.to_string(),
        account_id: account.to_string(),
        profile_id: profile.to_string(),
        client_version: "c1".to_string(),
        protocol_version: "v1".to_string(),
    }
}

fn grant(id: &str, source: &str, account: &str, profile: &str, expires: &str) -> ReadGrantInput {
    ReadGrantInput {
        id: id.to_string(),
        source_id: source.to_string(),
        account_id: account.to_string(),
        profile_id: profile.to_string(),
        expires_at: expires.to_string(),
    }
}

fn facts_full() -> ScopeFacts {
    ScopeFacts {
        host_id: "host1".to_string(),
        root_id: "root1".to_string(),
        directory_id: "dir1".to_string(),
        online: true,
        compatible: true,
        bounded: true,
        can_create_independent: true,
        inspect_side_effect_free: true,
        subscribe_side_effect_free: true,
        disclose_ok: true,
        source_read_ok: true,
        fork_independent_ok: true,
    }
}

/// A catalog page answering the frozen scope of `scope`, as the mock port
/// would echo it. The scope key must match the stored facts exactly.
fn page(scope: &ScopeSnapshot, facts: &ScopeFacts, generation: i64, revision: i64) -> CatalogPage {
    let row = store::ScopeRow {
        id: scope.scope_id.clone(),
        chat_id: scope.chat_id.clone(),
        harness_id: scope.harness_id.clone(),
        selection: scope.selection,
        generation: scope.generation,
        location_id: scope.location_id.clone(),
        facts: serde_json::to_string(facts).unwrap(),
    };
    CatalogPage {
        scope_key: super::scope_key(&row),
        generation,
        revision,
        complete: true,
        missing: None,
        model_ids: vec!["m7".to_string()],
        actions: vec![
            "inspect".to_string(),
            "subscribe".to_string(),
            "resume".to_string(),
            "new".to_string(),
            "fork".to_string(),
            "send".to_string(),
        ],
        evidence_id: "ev-1".to_string(),
        observed_at: NOW.to_string(),
        expires_at: EXPIRES.to_string(),
    }
}

struct World {
    core: Core,
    scope: ScopeSnapshot,
}

/// Registered harness A (vendorA/account1/profile1), live grant, one
/// selection for chat W and an accepted catalog at revision 1.
fn fresh() -> World {
    let mut core = Core::memory().unwrap();
    core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
        .unwrap();
    core.harness_register_read_grant(&grant("g1", "vendorA", "account1", "profile1", EXPIRES))
        .unwrap();
    let scope = core
        .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    let mut port = MockPort {
        page: Some(page(&scope, &facts_full(), 1, 1)),
        ..Default::default()
    };
    let outcome = core
        .harness_refresh_capabilities(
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
    assert_eq!(outcome.capabilities.revision, 1);
    assert_eq!(port.catalog_calls, 1);
    World { core, scope }
}

impl World {
    fn bind_session(&mut self, chat: &str, thread: &str) -> Session {
        let intent = self
            .core
            .harness_register_intent(chat, "A", MODE_NEW, None, None, &self.scope.scope_id, None)
            .unwrap();
        self.core
            .harness_bind_session(&intent, thread, "run-1", true)
            .unwrap()
    }

    fn preview(&mut self, req: &PreviewSessionRoute) -> Result<RoutePreview, ApiError> {
        self.core.harness_preview_route(NOW, req)
    }

    fn resume_req(&self, session: &str) -> PreviewSessionRoute {
        PreviewSessionRoute {
            chat_id: "W".to_string(),
            harness_id: "A".to_string(),
            selection: self.scope.selection,
            mode: MODE_RESUME.to_string(),
            scope_id: self.scope.scope_id.clone(),
            model_id: Some("m7".to_string()),
            session_id: Some(session.to_string()),
            source_session_id: None,
            cutoff_id: None,
            material_ids: vec![],
        }
    }

    /// Select a scope for another chat on harness A and accept its catalog.
    fn scope_for(&mut self, chat: &str, facts: &ScopeFacts, revision: i64) -> ScopeSnapshot {
        let scope = self
            .core
            .harness_select_scope(chat, "A", Some("loc1".to_string()), facts.clone())
            .unwrap();
        let request_id = format!("r-{chat}-{}", scope.selection);
        let mut port = MockPort {
            page: Some(page(&scope, facts, 1, revision)),
            ..Default::default()
        };
        self.core
            .harness_refresh_capabilities(
                &mut port,
                NOW,
                &RefreshHarnessCapabilities {
                    request_id,
                    harness_id: "A".to_string(),
                    scope_id: scope.scope_id.clone(),
                    selection: scope.selection,
                },
            )
            .unwrap();
        scope
    }
}

fn err_code(result: Result<impl std::fmt::Debug, ApiError>) -> String {
    result.err().map(|e| e.code).unwrap_or_default()
}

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
fn selected_route_resolves_only_by_route_in_same_chat() {
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let route = world
        .preview(&world.resume_req(&session.id))
        .unwrap()
        .route
        .unwrap();
    let other_scope = world.scope_for("other", &facts_full(), 2);
    let other_route = world
        .core
        .harness_preview_route(
            NOW,
            &PreviewSessionRoute {
                chat_id: "other".to_string(),
                harness_id: "A".to_string(),
                selection: other_scope.selection,
                mode: MODE_NEW.to_string(),
                scope_id: other_scope.scope_id.clone(),
                model_id: Some("m7".to_string()),
                session_id: None,
                source_session_id: None,
                cutoff_id: None,
                material_ids: vec![],
            },
        )
        .unwrap()
        .route
        .unwrap();
    let chat = ChatPin {
        id: "W".to_string(),
        revision: 1,
        target_revision: 1,
        target_id: Some("t".to_string()),
        location_id: Some("loc1".to_string()),
        source_chat_id: None,
        cutoff_message_id: None,
        cutoff_revision: None,
    };
    let target = ChatTargetPin {
        id: "t".to_string(),
        chat_id: "W".to_string(),
        route_id: route.id.clone(),
        options_id: None,
        bot_id: None,
        bot_config_version: None,
        location_id: Some("loc1".to_string()),
    };
    let resolved = world.core.harness_resolve_target(&chat, &target).unwrap();
    assert_eq!(resolved.harness_id, "A");
    // Wrong-owner route, missing route, wrong chat, old target id and an
    // unpaired bot reference all stop; resolution never calls out.
    for edit in [
        ChatTargetPin {
            route_id: other_route.id.clone(),
            ..target.clone()
        },
        ChatTargetPin {
            route_id: "missing".to_string(),
            ..target.clone()
        },
        ChatTargetPin {
            chat_id: "other".to_string(),
            ..target.clone()
        },
        ChatTargetPin {
            id: "old".to_string(),
            ..target.clone()
        },
        ChatTargetPin {
            bot_id: Some("b".to_string()),
            bot_config_version: None,
            ..target.clone()
        },
    ] {
        let result = world.core.harness_resolve_target(&chat, &edit);
        let code = result.err().map(|e| e.code).unwrap_or_default();
        assert!(
            code == code::TARGET_MISMATCH || code == code::INVALID,
            "{edit:?} -> {code}"
        );
    }
}

#[test]
fn resolve_rejects_old_generation_and_location_drift() {
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let route = world
        .preview(&world.resume_req(&session.id))
        .unwrap()
        .route
        .unwrap();
    let chat = ChatPin {
        id: "W".to_string(),
        revision: 1,
        target_revision: 1,
        target_id: Some("t".to_string()),
        location_id: Some("loc1".to_string()),
        source_chat_id: None,
        cutoff_message_id: None,
        cutoff_revision: None,
    };
    let target = ChatTargetPin {
        id: "t".to_string(),
        chat_id: "W".to_string(),
        route_id: route.id.clone(),
        options_id: None,
        bot_id: None,
        bot_config_version: None,
        location_id: Some("loc1".to_string()),
    };
    // Location drift between chat and the frozen route scope is refused.
    let drifted = ChatPin {
        location_id: Some("loc2".to_string()),
        ..chat.clone()
    };
    assert_eq!(
        err_code(world.core.harness_resolve_target(&drifted, &target)),
        code::TARGET_MISMATCH
    );
    // A generation change turns the old route handle stale.
    world
        .core
        .harness_advance_generation("A", None, NOW)
        .unwrap();
    assert_eq!(
        err_code(world.core.harness_resolve_target(&chat, &target)),
        code::REVISION_MISMATCH
    );
}

#[test]
fn preview_resume_ready_persists_immutable_route() {
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let req = world.resume_req(&session.id);
    let preview = world.preview(&req).unwrap();
    assert_eq!(preview.verdict, "ready");
    let route = preview.route.unwrap();
    assert_eq!(route.mode, MODE_RESUME);
    assert_eq!(route.chat_id, "W");
    assert_eq!(route.session_id.as_deref(), Some(session.id.as_str()));
    assert_eq!(route.selection, 1);
    assert!(preview.allowed.iter().any(|a| a == "resume"));
    assert!(route
        .differences
        .iter()
        .any(|d| d.starts_with("history:continue")));
    // Preview grants no write right and stores no default target.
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
    assert!(view.limitations.iter().all(|l| !l.contains("写入未结束")));
}

#[test]
fn preview_rejects_invalid_mode_field_combinations() {
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let base = world.resume_req(&session.id);
    for edit in [
        PreviewSessionRoute {
            mode: MODE_NEW.to_string(),
            session_id: Some(session.id.clone()),
            ..base.clone()
        },
        PreviewSessionRoute {
            mode: MODE_NEW.to_string(),
            session_id: None,
            source_session_id: Some("s".to_string()),
            ..base.clone()
        },
        PreviewSessionRoute {
            mode: MODE_RESUME.to_string(),
            cutoff_id: Some("c".to_string()),
            ..base.clone()
        },
        PreviewSessionRoute {
            mode: "handoff".to_string(),
            ..base.clone()
        },
    ] {
        assert_eq!(err_code(world.preview(&edit)), code::INVALID, "{edit:?}");
    }
    // resume without sessionId and fork without the source pair are target errors.
    let missing = PreviewSessionRoute {
        session_id: None,
        ..base.clone()
    };
    assert_eq!(err_code(world.preview(&missing)), code::TARGET_MISSING);
    let fork = PreviewSessionRoute {
        mode: MODE_FORK.to_string(),
        session_id: None,
        source_session_id: Some(session.id.clone()),
        cutoff_id: None,
        ..base.clone()
    };
    assert_eq!(err_code(world.preview(&fork)), code::TARGET_MISSING);
}

#[test]
fn preview_stale_after_reselection_or_generation_change() {
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let req = world.resume_req(&session.id);
    // Re-selecting bumps the selection sequence; the old basis is stale.
    let new_scope = world
        .core
        .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    assert_eq!(new_scope.selection, 2);
    assert_eq!(err_code(world.preview(&req)), code::REVISION_MISMATCH);
    // An old-generation scope is stale even with the latest selection.
    let mut world2 = fresh();
    let s2 = world2.bind_session("W", "a7");
    let req2 = world2.resume_req(&s2.id);
    world2
        .core
        .harness_advance_generation("A", None, NOW)
        .unwrap();
    assert_eq!(err_code(world2.preview(&req2)), code::REVISION_MISMATCH);
}

#[test]
fn preview_capability_gaps_are_observable() {
    // No catalog at all: unsupported, never guessed.
    let mut core = Core::memory().unwrap();
    core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
        .unwrap();
    core.harness_register_read_grant(&grant("g1", "vendorA", "account1", "profile1", EXPIRES))
        .unwrap();
    let scope = core
        .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    let req = PreviewSessionRoute {
        chat_id: "W".to_string(),
        harness_id: "A".to_string(),
        selection: scope.selection,
        mode: MODE_NEW.to_string(),
        scope_id: scope.scope_id.clone(),
        model_id: Some("m7".to_string()),
        session_id: None,
        source_session_id: None,
        cutoff_id: None,
        material_ids: vec![],
    };
    assert_eq!(
        err_code(core.harness_preview_route(NOW, &req)),
        code::CAPABILITY_MISSING
    );
    // An incomplete catalog cannot back a preview either.
    let mut port = MockPort {
        page: Some(CatalogPage {
            complete: false,
            missing: Some("第二页缺失".to_string()),
            ..page(&scope, &facts_full(), 1, 1)
        }),
        ..Default::default()
    };
    let outcome = core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r1".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope.scope_id.clone(),
                selection: 1,
            },
        )
        .unwrap();
    assert_eq!(outcome.missing.as_deref(), Some("第二页缺失"));
    assert!(!outcome.capabilities.complete);
    assert_eq!(
        err_code(core.harness_preview_route(NOW, &req)),
        code::CAPABILITY_MISSING
    );
}

#[test]
fn preview_expired_catalog_and_unknown_model() {
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let req = world.resume_req(&session.id);
    assert_eq!(
        err_code(
            world
                .core
                .harness_preview_route("2027-02-01T00:00:00Z", &req)
        ),
        code::AUTHORIZATION_EXPIRED
    );
    // A same-named model from another environment is not inherited.
    let mut m9 = world.resume_req(&session.id);
    m9.model_id = Some("m9".to_string());
    assert_eq!(err_code(world.preview(&m9)), code::CAPABILITY_MISSING);
    // An absent model degrades observably and persists no route.
    let mut none_model = world.resume_req(&session.id);
    none_model.model_id = None;
    let degraded = world.preview(&none_model).unwrap();
    assert_eq!(degraded.verdict, "degraded");
    assert_eq!(degraded.missing, vec!["modelId".to_string()]);
    assert!(degraded.route.is_none());
    assert!(degraded.allowed.iter().any(|a| a == "resume"));
}

#[test]
fn preview_resume_owner_conflict_busy_and_states() {
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let other_scope = world.scope_for("other", &facts_full(), 2);
    // Another chat's preview at the same session is an owner conflict.
    let conflict_req = PreviewSessionRoute {
        chat_id: "other".to_string(),
        harness_id: "A".to_string(),
        selection: other_scope.selection,
        mode: MODE_RESUME.to_string(),
        scope_id: other_scope.scope_id.clone(),
        model_id: Some("m7".to_string()),
        session_id: Some(session.id.clone()),
        source_session_id: None,
        cutoff_id: None,
        material_ids: vec![],
    };
    assert_eq!(
        err_code(world.core.harness_preview_route(NOW, &conflict_req)),
        code::SESSION_UNAVAILABLE
    );
    // A held write lock reports busy; clearing restores the preview.
    world
        .core
        .harness_note_writer(&session.id, "r-busy")
        .unwrap();
    let req = world.resume_req(&session.id);
    assert_eq!(err_code(world.preview(&req)), code::WRITE_LOCK_HELD);
    world.core.harness_clear_writer(&session.id).unwrap();
    let req = world.resume_req(&session.id);
    assert!(world.preview(&req).is_ok());
    // Unavailable and conflict sessions cannot be resumed.
    world
        .core
        .harness_note_availability(&session.id, AvailabilitySignal::Lost, false)
        .unwrap();
    let req = world.resume_req(&session.id);
    assert_eq!(err_code(world.preview(&req)), code::SESSION_UNAVAILABLE);
    world
        .core
        .harness_note_availability(&session.id, AvailabilitySignal::Contradictory, false)
        .unwrap();
    let req = world.resume_req(&session.id);
    assert_eq!(err_code(world.preview(&req)), code::SESSION_UNAVAILABLE);
}

#[test]
fn preview_fork_requires_pair_facts_and_new_chat() {
    let mut world = fresh();
    let source = world.bind_session("W", "a7");
    let child_scope = world.scope_for("child", &facts_full(), 2);
    let fork_req = |scope: &ScopeSnapshot, cutoff: Option<String>| PreviewSessionRoute {
        chat_id: "child".to_string(),
        harness_id: "A".to_string(),
        selection: scope.selection,
        mode: MODE_FORK.to_string(),
        scope_id: scope.scope_id.clone(),
        model_id: Some("m7".to_string()),
        session_id: None,
        source_session_id: Some(source.id.clone()),
        cutoff_id: cutoff,
        material_ids: vec![],
    };
    let ready = world
        .core
        .harness_preview_route(NOW, &fork_req(&child_scope, Some("cut1".to_string())))
        .unwrap();
    let route = ready.route.unwrap();
    assert_eq!(route.mode, MODE_FORK);
    assert_eq!(route.source_session_id.as_deref(), Some(source.id.as_str()));
    assert_eq!(route.cutoff_id.as_deref(), Some("cut1"));
    assert!(route.differences.iter().any(|d| d == "history:prefix:cut1"));
    // Forking into the same chat is refused.
    let same_chat = PreviewSessionRoute {
        chat_id: "W".to_string(),
        selection: world.scope.selection,
        scope_id: world.scope.scope_id.clone(),
        ..fork_req(&child_scope, Some("cut1".to_string()))
    };
    assert_eq!(
        err_code(world.core.harness_preview_route(NOW, &same_chat)),
        code::TARGET_MISMATCH
    );
    // Without verified independence the fork stops even with a catalog.
    let weak_scope = world.scope_for(
        "child",
        &ScopeFacts {
            fork_independent_ok: false,
            ..facts_full()
        },
        3,
    );
    assert_eq!(
        err_code(
            world
                .core
                .harness_preview_route(NOW, &fork_req(&weak_scope, Some("cut1".to_string())))
        ),
        code::CAPABILITY_MISSING
    );
    // Materials need a disclosure permit.
    let mute_scope = world.scope_for(
        "child",
        &ScopeFacts {
            disclose_ok: false,
            ..facts_full()
        },
        4,
    );
    let with_materials = PreviewSessionRoute {
        material_ids: vec!["mat1".to_string()],
        ..fork_req(&mute_scope, Some("cut1".to_string()))
    };
    assert_eq!(
        err_code(world.core.harness_preview_route(NOW, &with_materials)),
        code::CAPABILITY_MISSING
    );
}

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
        store::read_log_insert(
            &tx,
            &store::ReadLogRow {
                request_id: "r-pending".to_string(),
                action: "RefreshHarnessCapabilities".to_string(),
                params: super::fingerprint(&pending_req).unwrap(),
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
    let caps = store::caps_current(&world.core.db, "A", &world.scope.scope_id)
        .unwrap()
        .unwrap();
    assert_eq!(caps.revision, 2);
}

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
        store::caps_current(&world.core.db, "A", &new_scope.scope_id)
            .unwrap()
            .is_none()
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
        store::intent(&world.core.db, &intent)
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

#[test]
fn rfc3339_parsing_strict_and_fail_closed() {
    use super::time::parse_rfc3339_millis as p;
    // The same instant written with different offsets compares equal.
    assert_eq!(p("2026-12-25T08:00:00+08:00"), p("2026-12-25T00:00:00Z"));
    // Offsets can push the local date across a day boundary.
    assert_eq!(p("2026-12-26T01:00:00+02:00"), p("2026-12-25T23:00:00Z"));
    // Fractional seconds truncate to milliseconds.
    assert_eq!(
        p("2026-12-25T00:00:00.5Z"),
        p("2026-12-25T00:00:00Z").map(|v| v + 500)
    );
    assert_eq!(p("2026-12-25T00:00:00.5009Z"), p("2026-12-25T00:00:00.5Z"));
    // Leap years and month lengths are validated.
    assert!(p("2024-02-29T00:00:00Z").is_some());
    assert_eq!(p("2026-02-29T00:00:00Z"), None);
    assert_eq!(p("2026-02-30T00:00:00Z"), None);
    assert_eq!(p("2026-13-01T00:00:00Z"), None);
    assert_eq!(p("2026-12-25T24:00:00Z"), None);
    assert_eq!(p("2026-12-25T00:00:60Z"), None);
    assert_eq!(p("2026-12-25T00:00:00+99:99"), None);
    assert_eq!(p("2026-12-25T00:00:00+08:60"), None);
    // Malformed input, a missing offset and trailing garbage fail closed.
    assert_eq!(p("not-a-time"), None);
    assert_eq!(p(""), None);
    assert_eq!(p("2026-12-25T00:00:00"), None);
    assert_eq!(p("2026-12-25 00:00:00Z"), None);
    assert_eq!(p("2026-12-25T00:00:00Zjunk"), None);
}

/// A world whose accepted catalog expires at the given instant.
fn world_with_catalog_expiry(expiry: &str) -> World {
    let mut core = Core::memory().unwrap();
    core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
        .unwrap();
    core.harness_register_read_grant(&grant("g1", "vendorA", "account1", "profile1", EXPIRES))
        .unwrap();
    let scope = core
        .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    let mut port = MockPort {
        page: Some(CatalogPage {
            expires_at: expiry.to_string(),
            ..page(&scope, &facts_full(), 1, 1)
        }),
        ..Default::default()
    };
    core.harness_refresh_capabilities(
        &mut port,
        NOW,
        &RefreshHarnessCapabilities {
            request_id: "r-catalog".to_string(),
            harness_id: "A".to_string(),
            scope_id: scope.scope_id.clone(),
            selection: scope.selection,
        },
    )
    .unwrap();
    World { core, scope }
}

fn new_req(scope: &ScopeSnapshot, model: Option<&str>) -> PreviewSessionRoute {
    PreviewSessionRoute {
        chat_id: "W".to_string(),
        harness_id: "A".to_string(),
        selection: scope.selection,
        mode: MODE_NEW.to_string(),
        scope_id: scope.scope_id.clone(),
        model_id: model.map(str::to_string),
        session_id: None,
        source_session_id: None,
        cutoff_id: None,
        material_ids: vec![],
    }
}

#[test]
fn refresh_time_gate_compares_instants_not_text() {
    // Review probe P1: the grant deadline "+08:00" is the same instant as
    // 00:00Z; five hours later the grant is long expired even though the
    // text still compares as later.
    let mut core = Core::memory().unwrap();
    core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
        .unwrap();
    core.harness_register_read_grant(&grant(
        "g1",
        "vendorA",
        "account1",
        "profile1",
        "2026-12-25T08:00:00+08:00",
    ))
    .unwrap();
    let scope = core
        .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    let req = RefreshHarnessCapabilities {
        request_id: "r-tz".to_string(),
        harness_id: "A".to_string(),
        scope_id: scope.scope_id.clone(),
        selection: scope.selection,
    };
    let mut port = MockPort {
        page: Some(page(&scope, &facts_full(), 1, 1)),
        ..Default::default()
    };
    assert_eq!(
        err_code(core.harness_refresh_capabilities(&mut port, "2026-12-25T05:00:00Z", &req)),
        code::AUTHORIZATION_EXPIRED
    );
    assert_eq!(port.catalog_calls, 0, "过期读权下禁止外调");
    // At the exact deadline the grant is already expired.
    assert_eq!(
        err_code(core.harness_refresh_capabilities(&mut port, "2026-12-25T08:00:00+08:00", &req)),
        code::AUTHORIZATION_EXPIRED
    );
    assert_eq!(port.catalog_calls, 0, "截止时刻起即过期");
    // Thirty minutes before the deadline the same request is admitted.
    assert!(core
        .harness_refresh_capabilities(&mut port, "2026-12-24T23:30:00Z", &req)
        .is_ok());
    assert_eq!(port.catalog_calls, 1);
}

#[test]
fn preview_time_gate_handles_fractional_seconds() {
    // Review probe P2: half a second past the deadline is expired even
    // though the text compares as earlier (`.` sorts before `Z`).
    let mut world = world_with_catalog_expiry("2026-12-25T01:00:00Z");
    let req = new_req(&world.scope, Some("m7"));
    assert_eq!(
        err_code(
            world
                .core
                .harness_preview_route("2026-12-25T01:00:00.5Z", &req)
        ),
        code::AUTHORIZATION_EXPIRED
    );
    // The refusal persisted nothing: the next route is still the first.
    let ready = world
        .core
        .harness_preview_route("2026-12-25T00:30:00Z", &req)
        .unwrap();
    assert_eq!(ready.route.map(|r| r.id).as_deref(), Some("hroute-1"));
    // The deadline instant itself is already expired (截止时刻前生效).
    let mut world = world_with_catalog_expiry("2026-12-25T01:00:00Z");
    let req = new_req(&world.scope, Some("m7"));
    assert_eq!(
        err_code(
            world
                .core
                .harness_preview_route("2026-12-25T01:00:00Z", &req)
        ),
        code::AUTHORIZATION_EXPIRED
    );
    // Review probe P3: a deadline with fractional seconds stays valid up
    // to the real instant; no false refusal.
    let mut world = world_with_catalog_expiry("2026-12-25T01:00:00.5Z");
    let req = new_req(&world.scope, Some("m7"));
    let ok = world
        .core
        .harness_preview_route("2026-12-25T01:00:00Z", &req)
        .unwrap();
    assert_eq!(ok.verdict, "ready");
}

#[test]
fn unparseable_times_fail_closed_everywhere() {
    let mut core = Core::memory().unwrap();
    // Grant registration rejects an unparseable deadline.
    assert_eq!(
        err_code(
            core.harness_register_read_grant(&grant(
                "g1", "vendorA", "account1", "profile1", "明年"
            ))
        ),
        code::INVALID
    );
    core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
        .unwrap();
    core.harness_register_read_grant(&grant("g1", "vendorA", "account1", "profile1", EXPIRES))
        .unwrap();
    let scope = core
        .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    // An unparseable caller `now` refuses the refresh before any port call.
    let req = RefreshHarnessCapabilities {
        request_id: "r-bad-now".to_string(),
        harness_id: "A".to_string(),
        scope_id: scope.scope_id.clone(),
        selection: scope.selection,
    };
    let mut port = MockPort {
        page: Some(page(&scope, &facts_full(), 1, 1)),
        ..Default::default()
    };
    assert_eq!(
        err_code(core.harness_refresh_capabilities(&mut port, "现在", &req)),
        code::INVALID
    );
    assert_eq!(port.catalog_calls, 0);
    assert!(core
        .harness_refresh_capabilities(&mut port, NOW, &req)
        .is_ok());
    // An unparseable subscribe deadline refuses before dedup and any call.
    let mut world = fresh();
    let session = world.bind_session("W", "a7");
    let bad_until = SubscribeNativeSession {
        request_id: "r-bad-until".to_string(),
        session_id: session.id.clone(),
        scope_id: world.scope.scope_id.clone(),
        until: "later".to_string(),
    };
    let mut port = MockPort::default();
    assert_eq!(
        err_code(
            world
                .core
                .harness_subscribe_session(&mut port, NOW, &bad_until)
        ),
        code::INVALID
    );
    assert_eq!(port.subscribe_calls, 0);
    // Poll and sweep reject an unparseable caller `now`.
    assert_eq!(
        err_code(
            world
                .core
                .harness_poll_subscription(&mut port, "hsub-1", "soon")
        ),
        code::INVALID
    );
    assert_eq!(
        err_code(world.core.harness_sweep("soon", None)),
        code::INVALID
    );
    // A catalog page with an unparseable deadline is dropped; the accepted
    // catalog stays and the recorded failure replays without a new call.
    let mut world = fresh();
    let mut port = MockPort {
        page: Some(CatalogPage {
            expires_at: "unknown".to_string(),
            revision: 2,
            ..page(&world.scope, &facts_full(), 1, 2)
        }),
        ..Default::default()
    };
    let req = RefreshHarnessCapabilities {
        request_id: "r-bad-page".to_string(),
        harness_id: "A".to_string(),
        scope_id: world.scope.scope_id.clone(),
        selection: world.scope.selection,
    };
    assert_eq!(
        err_code(
            world
                .core
                .harness_refresh_capabilities(&mut port, NOW, &req)
        ),
        code::INVALID
    );
    assert_eq!(port.catalog_calls, 1, "读取合法，坏响应被丢弃");
    let req_new = new_req(&world.scope, Some("m7"));
    assert!(
        world.core.harness_preview_route(NOW, &req_new).is_ok(),
        "修订 1 的目录保持不变"
    );
    assert_eq!(
        err_code(
            world
                .core
                .harness_refresh_capabilities(&mut port, NOW, &req)
        ),
        code::INVALID
    );
    assert_eq!(port.catalog_calls, 1, "失败结果重放不重复外调");
}

#[test]
fn malformed_time_samples_fail_closed_at_every_entry() {
    let bad = [
        "2026-02-30T00:00:00Z",
        "2026-12-25T00:00:00+99:99",
        "2026-12-25T24:00:00Z",
        "2026-12-25T00:00:60Z",
        "not-a-time",
        "",
    ];
    for (i, sample) in bad.iter().enumerate() {
        let mut core = Core::memory().unwrap();
        assert_eq!(
            err_code(core.harness_register_read_grant(&grant(
                "g-bad", "vendorA", "account1", "profile1", sample
            ))),
            code::INVALID,
            "grant 有效期样本 {sample:?}"
        );
        let mut world = fresh();
        let session = world.bind_session("W", "a7");
        let read = ReadHarness {
            chat_id: "W".to_string(),
            harness_id: None,
            session_id: None,
        };
        assert_eq!(
            err_code(world.core.harness_read(sample, &read)),
            code::INVALID
        );
        let preview = new_req(&world.scope, Some("m7"));
        assert_eq!(
            err_code(world.core.harness_preview_route(sample, &preview)),
            code::INVALID
        );
        let mut port = MockPort {
            page: Some(page(&world.scope, &facts_full(), 1, 2)),
            observation: Some(NativeObservation {
                native_thread: "a7".to_string(),
                reachable: true,
                history: vec![],
                verified_at: NOW.to_string(),
            }),
            handle: Some("h".to_string()),
            ..Default::default()
        };
        let refresh = RefreshHarnessCapabilities {
            request_id: format!("r-r-{i}"),
            harness_id: "A".to_string(),
            scope_id: world.scope.scope_id.clone(),
            selection: world.scope.selection,
        };
        assert_eq!(
            err_code(
                world
                    .core
                    .harness_refresh_capabilities(&mut port, sample, &refresh)
            ),
            code::INVALID
        );
        let inspect = InspectNativeSession {
            request_id: format!("r-i-{i}"),
            session_id: session.id.clone(),
            scope_id: world.scope.scope_id.clone(),
        };
        assert_eq!(
            err_code(
                world
                    .core
                    .harness_inspect_session(&mut port, sample, &inspect)
            ),
            code::INVALID
        );
        let subscribe = SubscribeNativeSession {
            request_id: format!("r-s-{i}"),
            session_id: session.id.clone(),
            scope_id: world.scope.scope_id.clone(),
            until: EXPIRES.to_string(),
        };
        assert_eq!(
            err_code(
                world
                    .core
                    .harness_subscribe_session(&mut port, sample, &subscribe)
            ),
            code::INVALID
        );
        let bad_until = SubscribeNativeSession {
            request_id: format!("r-u-{i}"),
            until: sample.to_string(),
            ..subscribe.clone()
        };
        assert_eq!(
            err_code(
                world
                    .core
                    .harness_subscribe_session(&mut port, NOW, &bad_until)
            ),
            code::INVALID
        );
        assert_eq!(
            err_code(
                world
                    .core
                    .harness_poll_subscription(&mut port, "hsub-1", sample)
            ),
            code::INVALID
        );
        assert_eq!(
            err_code(world.core.harness_sweep(sample, Some(&mut port))),
            code::INVALID
        );
        assert_eq!(
            (port.catalog_calls, port.inspect_calls, port.subscribe_calls),
            (0, 0, 0),
            "非法时间样本 {sample:?} 必须零外部调用"
        );
        assert!(port.unsubscribed.is_empty());

        // A catalog page carrying a malformed deadline is dropped and never
        // replaces the already accepted catalog.
        let mut bad_port = MockPort {
            page: Some(CatalogPage {
                expires_at: sample.to_string(),
                revision: 2,
                ..page(&world.scope, &facts_full(), 1, 2)
            }),
            ..Default::default()
        };
        let bad_refresh = RefreshHarnessCapabilities {
            request_id: format!("r-bad-page-{i}"),
            ..refresh.clone()
        };
        assert_eq!(
            err_code(
                world
                    .core
                    .harness_refresh_capabilities(&mut bad_port, NOW, &bad_refresh)
            ),
            code::INVALID
        );
        assert_eq!(bad_port.catalog_calls, 1);
        let still = world.core.harness_preview_route(NOW, &preview).unwrap();
        assert_eq!(still.verdict, "ready", "坏目录页 {sample:?} 不得污染目录");
        assert_eq!(
            err_code(
                world
                    .core
                    .harness_refresh_capabilities(&mut bad_port, NOW, &bad_refresh)
            ),
            code::INVALID
        );
        assert_eq!(bad_port.catalog_calls, 1, "失败结果重放不重复外调");
    }
}

#[test]
fn refresh_merges_supplementary_pages_within_scope() {
    // Review probe P4: page 1 (incomplete, mA) and page 2 (complete, mB)
    // of one scope's series merge into one catalog holding both.
    let mut core = Core::memory().unwrap();
    core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
        .unwrap();
    core.harness_register_read_grant(&grant("g1", "vendorA", "account1", "profile1", EXPIRES))
        .unwrap();
    let scope = core
        .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    let mut first = page(&scope, &facts_full(), 1, 1);
    first.complete = false;
    first.missing = Some("第二页缺失".to_string());
    first.model_ids = vec!["mA".to_string()];
    let mut port = MockPort {
        page: Some(first),
        ..Default::default()
    };
    let outcome = core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-p1".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope.scope_id.clone(),
                selection: scope.selection,
            },
        )
        .unwrap();
    assert!(!outcome.capabilities.complete);
    assert_eq!(outcome.capabilities.model_ids, vec!["mA".to_string()]);
    // While incomplete the catalog backs no preview (fail-closed kept).
    assert_eq!(
        err_code(core.harness_preview_route(NOW, &new_req(&scope, Some("mA")))),
        code::CAPABILITY_MISSING
    );
    let mut second = page(&scope, &facts_full(), 1, 2);
    second.model_ids = vec!["mB".to_string()];
    let mut port = MockPort {
        page: Some(second),
        ..Default::default()
    };
    let outcome = core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-p2".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope.scope_id.clone(),
                selection: scope.selection,
            },
        )
        .unwrap();
    assert!(outcome.capabilities.complete);
    assert_eq!(
        outcome.capabilities.model_ids,
        vec!["mA".to_string(), "mB".to_string()],
        "补页与首页在范围内合并"
    );
    // A model carried by the first page backs a preview after the merge.
    let preview = core
        .harness_preview_route(NOW, &new_req(&scope, Some("mA")))
        .unwrap();
    assert_eq!(preview.verdict, "ready");
}

#[test]
fn refresh_new_series_replaces_complete_catalog() {
    // A page arriving over a complete catalog starts a new series and
    // replaces it wholesale, so withdrawn capabilities do not survive.
    let mut world = fresh();
    let mut replacement = page(&world.scope, &facts_full(), 1, 2);
    replacement.model_ids = vec!["mB".to_string()];
    let mut port = MockPort {
        page: Some(replacement),
        ..Default::default()
    };
    let outcome = world
        .core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-new-series".to_string(),
                harness_id: "A".to_string(),
                scope_id: world.scope.scope_id.clone(),
                selection: world.scope.selection,
            },
        )
        .unwrap();
    assert_eq!(outcome.capabilities.model_ids, vec!["mB".to_string()]);
    assert_eq!(
        err_code(
            world
                .core
                .harness_preview_route(NOW, &new_req(&world.scope, Some("m7")))
        ),
        code::CAPABILITY_MISSING
    );
    assert!(world
        .core
        .harness_preview_route(NOW, &new_req(&world.scope, Some("mB")))
        .is_ok());
}

#[test]
fn refresh_multi_page_merges_only_same_scope_and_revision_chain() {
    let mut core = Core::memory().unwrap();
    core.harness_register(&harness("A", "vendorA", "account1", "profile1"), None)
        .unwrap();
    core.harness_register_read_grant(&grant("g1", "vendorA", "account1", "profile1", EXPIRES))
        .unwrap();
    let scope1 = core
        .harness_select_scope("W", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    let mut first = page(&scope1, &facts_full(), 1, 1);
    first.complete = false;
    first.missing = Some("待补页".to_string());
    first.model_ids = vec!["mA".to_string()];
    let mut port = MockPort {
        page: Some(first),
        ..Default::default()
    };
    core.harness_refresh_capabilities(
        &mut port,
        NOW,
        &RefreshHarnessCapabilities {
            request_id: "r-s1-p1".to_string(),
            harness_id: "A".to_string(),
            scope_id: scope1.scope_id.clone(),
            selection: scope1.selection,
        },
    )
    .unwrap();

    // A different refresh operation (another chat's selection/scope) stays
    // isolated: its complete page neither inherits mA nor completes scope1.
    let scope2 = core
        .harness_select_scope("V", "A", Some("loc1".to_string()), facts_full())
        .unwrap();
    assert_ne!(scope2.scope_id, scope1.scope_id);
    let mut other = page(&scope2, &facts_full(), 1, 2);
    other.model_ids = vec!["mB".to_string()];
    let mut port = MockPort {
        page: Some(other.clone()),
        ..Default::default()
    };
    let outcome = core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-s2-p1".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope2.scope_id.clone(),
                selection: scope2.selection,
            },
        )
        .unwrap();
    assert_eq!(outcome.capabilities.model_ids, vec!["mB".to_string()]);
    let scope1_caps = store::caps_current(&core.db, "A", &scope1.scope_id)
        .unwrap()
        .unwrap();
    assert_eq!(scope1_caps.model_ids, vec!["mA".to_string()]);
    assert!(!scope1_caps.complete);

    // A page from another scope drifting into scope1 is dropped, as is an
    // old revision; neither pollutes the open series.
    let mut drifted = other.clone();
    drifted.revision = 3;
    drifted.model_ids = vec!["mDrift".to_string()];
    let mut port = MockPort {
        page: Some(drifted),
        ..Default::default()
    };
    assert_eq!(
        err_code(core.harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-s1-drift".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope1.scope_id.clone(),
                selection: scope1.selection,
            },
        )),
        code::REVISION_MISMATCH
    );
    let mut port = MockPort {
        page: Some(page(&scope1, &facts_full(), 1, 0)),
        ..Default::default()
    };
    assert_eq!(
        err_code(core.harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-s1-old".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope1.scope_id.clone(),
                selection: scope1.selection,
            },
        )),
        code::REVISION_MISMATCH
    );
    let mut port = MockPort {
        page: Some(CatalogPage {
            complete: false,
            model_ids: vec!["mOld".to_string()],
            ..page(&scope1, &facts_full(), 1, 1)
        }),
        ..Default::default()
    };
    let replay = core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-s1-same-rev".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope1.scope_id.clone(),
                selection: scope1.selection,
            },
        )
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.capabilities.model_ids, vec!["mA".to_string()]);
    let scope1_caps = store::caps_current(&core.db, "A", &scope1.scope_id)
        .unwrap()
        .unwrap();
    assert_eq!(scope1_caps.model_ids, vec!["mA".to_string()]);
    assert!(!scope1_caps.complete);

    // Only the higher revision of the same scope completes and merges the
    // open series, keeping both pages' capabilities.
    let mut second = page(&scope1, &facts_full(), 1, 2);
    second.model_ids = vec!["mB".to_string()];
    let mut port = MockPort {
        page: Some(second),
        ..Default::default()
    };
    let outcome = core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-s1-p2".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope1.scope_id.clone(),
                selection: scope1.selection,
            },
        )
        .unwrap();
    assert!(outcome.capabilities.complete);
    assert_eq!(
        outcome.capabilities.model_ids,
        vec!["mA".to_string(), "mB".to_string()]
    );
    assert!(core
        .harness_preview_route(NOW, &new_req(&scope1, Some("mA")))
        .is_ok());
    assert!(core
        .harness_preview_route(NOW, &new_req(&scope1, Some("mB")))
        .is_ok());

    // A further refresh operation over the complete catalog replaces it
    // wholesale: old capabilities do not survive the new series.
    let mut third = page(&scope1, &facts_full(), 1, 3);
    third.model_ids = vec!["mC".to_string()];
    let mut port = MockPort {
        page: Some(third),
        ..Default::default()
    };
    let outcome = core
        .harness_refresh_capabilities(
            &mut port,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: "r-s1-p3".to_string(),
                harness_id: "A".to_string(),
                scope_id: scope1.scope_id.clone(),
                selection: scope1.selection,
            },
        )
        .unwrap();
    assert_eq!(outcome.capabilities.model_ids, vec!["mC".to_string()]);
    assert_eq!(
        err_code(core.harness_preview_route(NOW, &new_req(&scope1, Some("mA")))),
        code::CAPABILITY_MISSING
    );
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

mod locality;
