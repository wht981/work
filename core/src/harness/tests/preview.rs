use super::{err_code, facts_full, fresh, grant, harness, page, MockPort, EXPIRES, NOW};
use crate::harness::{
    AvailabilitySignal, CatalogPage, ScopeFacts, ScopeSnapshot, MODE_FORK, MODE_NEW, MODE_RESUME,
};
use crate::Core;
use handoff::api::code;
use handoff::api::harness::{PreviewSessionRoute, ReadHarness, RefreshHarnessCapabilities};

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
fn fork_refuses_other_profile_even_with_both_read_grants() {
    let mut w = fresh();
    w.scope = w.scope_for("source", &facts_full(), 1);
    let source = w.bind_session("source", "thread");
    let target = super::catalog::select_b(&mut w, "account1", "profile2");
    let req = PreviewSessionRoute {
        mode: MODE_FORK.into(),
        source_session_id: Some(source.id),
        cutoff_id: Some("cut1".into()),
        harness_id: target.harness_id.clone(),
        ..super::new_req(&target, Some("m7"))
    };
    assert_eq!(err_code(w.preview(&req)), code::TARGET_MISMATCH);
}

#[test]
fn fork_requires_disclosure_even_without_attached_materials() {
    let mut w = fresh();
    let source = w.bind_session("W", "thread");
    let mut facts = facts_full();
    facts.disclose_ok = false;
    let child = w.scope_for("child", &facts, 1);
    let req = PreviewSessionRoute {
        mode: MODE_FORK.into(),
        source_session_id: Some(source.id),
        cutoff_id: Some("cut1".into()),
        chat_id: child.chat_id.clone(),
        ..super::new_req(&child, Some("m7"))
    };
    assert_eq!(err_code(w.preview(&req)), code::CAPABILITY_MISSING);
}
