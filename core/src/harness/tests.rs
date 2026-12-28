//! Tests use fixed clocks, local SQLite and a scripted read-only port.
mod binding;
mod bound_replay;
mod catalog;
mod clock;
mod directory;
mod discovery;
mod locality;
mod observation;
mod pagination;
mod preview;
mod refresh;
mod replay;
use crate::harness::refresh::scope_key;
use crate::harness::store::registry;
use crate::harness::{
    CatalogPage, CatalogRequest, ChatPin, ChatTargetPin, HarnessPort, InspectRequest,
    NativeObservation, ReadGrantInput, RefreshOutcome, RoutePreview, ScopeFacts, ScopeSnapshot,
    SubscribeRequest, MODE_NEW, MODE_RESUME,
};
use crate::Core;
use handoff::api::harness::{Harness, PreviewSessionRoute, RefreshHarnessCapabilities, Session};
use handoff::api::{code, ApiError};

const NOW: &str = "2026-12-25T00:00:00Z";
const EXPIRES: &str = "2027-01-01T00:00:00Z";
const PAST: &str = "2026-12-24T00:00:00Z";

#[derive(Default)]
struct MockPort {
    catalog_calls: usize,
    before_catalog_reply: Option<Box<dyn FnOnce()>>,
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
        if let Some(change) = self.before_catalog_reply.take() {
            change();
        }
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
    let row = registry::ScopeRow {
        id: scope.scope_id.clone(),
        chat_id: scope.chat_id.clone(),
        harness_id: scope.harness_id.clone(),
        selection: scope.selection,
        generation: scope.generation,
        location_id: scope.location_id.clone(),
        facts: serde_json::to_string(facts).unwrap(),
    };
    CatalogPage {
        scope_key: scope_key(&row),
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

fn refresh(scope: &ScopeSnapshot, id: &str) -> RefreshHarnessCapabilities {
    RefreshHarnessCapabilities {
        request_id: id.into(),
        harness_id: scope.harness_id.clone(),
        scope_id: scope.scope_id.clone(),
        selection: scope.selection,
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

    fn refresh(&mut self, port: &mut MockPort, id: &str) -> Result<RefreshOutcome, ApiError> {
        self.core
            .harness_refresh_capabilities(port, NOW, &refresh(&self.scope, id))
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
