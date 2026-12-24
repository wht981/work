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
                params: serde_json::to_string(&pending_req).unwrap(),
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
    world.core.harness_sweep("2026-12-25T02:00:00Z").unwrap();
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
    assert_eq!(world.core.harness_sweep(after).unwrap(), 1);
    assert_eq!(world.core.harness_sweep(after).unwrap(), 0);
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
