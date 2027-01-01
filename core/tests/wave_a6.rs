//! Only synthetic host observations. No file discovery, protocol or process.
#[path = "conversation_journey/baseline.rs"]
pub mod baseline;
#[path = "conversation_journey/fixture.rs"]
pub mod fixture;
#[path = "conversation_journey/ports.rs"]
pub mod ports;

use fixture::{Scratch, EXP, NOW};
use handoff::api::{
    code,
    execution::{ExecutionGrant, ExecutionScope},
    harness::{Harness, PreviewSessionRoute, RefreshHarnessCapabilities},
};
use records::{harness::*, Core};
use std::path::Path;

const END: &str = "2026-12-25T00:01:00Z";
const INSTALL: &str = "/fixture/first/client";
const SOURCES: [&str; 3] = ["codex", "opencode", "kimi-code"];

fn grant(source: &str, id: &str) -> ReadGrantInput {
    ReadGrantInput {
        id: id.into(),
        source_id: source.into(),
        account_id: "subject".into(),
        profile_id: "profile".into(),
        expires_at: EXP.into(),
    }
}

fn setup(db: &Scratch, source: &str) -> (Core, ScopeSnapshot) {
    let mut core = db.open();
    core.harness_register(
        &Harness {
            id: "env".into(),
            revision: 1,
            display_name: "same".into(),
            source_id: source.into(),
            account_id: "subject".into(),
            profile_id: "profile".into(),
            client_version: "1".into(),
            protocol_version: "1".into(),
        },
        None,
    )
    .unwrap();
    core.harness_register_read_grant(&grant(source, "read"))
        .unwrap();
    let scope = select(&mut core);
    (core, scope)
}

fn select(core: &mut Core) -> ScopeSnapshot {
    core.harness_select_scope(
        "chat",
        "env",
        None,
        ScopeFacts {
            online: true,
            compatible: true,
            bounded: true,
            can_create_independent: true,
            ..Default::default()
        },
    )
    .unwrap()
}

fn observe<'a>(source: &'a str, caps: Option<(&'a str, i64)>) -> ClientObservation<'a> {
    ClientObservation {
        source_id: source,
        executable: Some(Path::new(INSTALL)),
        client_version: "1",
        protocol_version: "1",
        account_id: Some("subject"),
        profile_id: "profile",
        generation: 1,
        online: true,
        verified_at: NOW,
        expires_at: EXP,
        model: caps.map(|(capabilities_id, revision)| ModelObservation {
            capabilities_id,
            revision,
            model_id: "shared",
            actions: &["new", "send", "inspect", "unlisted"],
        }),
    }
}

fn request(scope: &ScopeSnapshot) -> PreviewSessionRoute {
    PreviewSessionRoute {
        chat_id: scope.chat_id.clone(),
        harness_id: scope.harness_id.clone(),
        scope_id: scope.scope_id.clone(),
        selection: scope.selection,
        mode: "new".into(),
        model_id: Some("shared".into()),
        session_id: None,
        source_session_id: None,
        cutoff_id: None,
        material_ids: vec![],
    }
}

#[derive(Default)]
struct Pages {
    reads: Vec<CatalogRequest>,
    evidence: String,
    page: Option<(i64, bool, &'static str)>,
}

impl Pages {
    fn refresh(
        &mut self,
        core: &mut Core,
        scope: &ScopeSnapshot,
        id: &str,
    ) -> Result<RefreshOutcome, handoff::api::ApiError> {
        core.harness_refresh_capabilities(
            self,
            NOW,
            &RefreshHarnessCapabilities {
                request_id: id.into(),
                harness_id: scope.harness_id.clone(),
                scope_id: scope.scope_id.clone(),
                selection: scope.selection,
            },
        )
    }
}

impl HarnessPort for Pages {
    fn read_catalog(&mut self, req: &CatalogRequest) -> Option<CatalogPage> {
        self.reads.push(req.clone());
        let (revision, complete, model) = self.page?;
        Some(CatalogPage {
            scope_key: req.scope_key.clone(),
            generation: req.generation,
            revision,
            complete,
            missing: (!complete).then(|| "next".into()),
            model_ids: vec![model.into()],
            actions: vec!["new".into(), "send".into(), "inspect".into()],
            evidence_id: self.evidence.clone(),
            observed_at: NOW.into(),
            expires_at: if complete { EXP } else { END }.into(),
        })
    }
    fn inspect(&mut self, _: &InspectRequest) -> Option<NativeObservation> {
        panic!("unexpected inspection")
    }
    fn subscribe(&mut self, _: &SubscribeRequest) -> Option<String> {
        panic!("unexpected subscription")
    }
    fn unsubscribe(&mut self, _: &str) {
        panic!("unexpected release")
    }
}

fn no_dispatch(db: &Scratch) {
    assert_eq!(db.count("SELECT count(*) FROM dispatch_grant"), 0);
    assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 0);
}

// A separate synthetic authority is supplied only to the passive display.
// Without a positive control, an always-disabled view would pass rejection.
fn authority(route: &str) -> (ExecutionScope, ExecutionGrant) {
    let scope = ExecutionScope {
        id: "explicit".into(),
        revision: 1,
        actor_id: "owner".into(),
        origin_id: "chat".into(),
        action: "execute-chat".into(),
        account_id: "subject".into(),
        profile_id: "profile".into(),
        target_id: "message".into(),
        target_version: "1".into(),
        content_ref: "message@1".into(),
        route_ref: route.into(),
        capability_revision: 1,
        limits_ref: "once".into(),
        expires_at: EXP.into(),
    };
    let permit = ExecutionGrant {
        id: "allowed".into(),
        revision: 1,
        scope_id: scope.id.clone(),
        scope_revision: 1,
        authority_id: "owner".into(),
        permission: "execute".into(),
        expires_at: EXP.into(),
        revoked: false,
        spent_by: None,
    };
    (scope, permit)
}

#[test]
fn wave_a6_normal() {
    for source in SOURCES {
        let db = Scratch::new();
        let (mut core, scope) = setup(&db, source);
        let path = Path::new(INSTALL);
        let allowed = [(source, path)];
        let login = observe(source, None);
        let entries = ClientObservation::installation_candidates(
            &allowed,
            &[login.at_location(path, "file-1", "manifest")],
        );
        let mut pin = core
            .harness_pin_installation(NOW, &scope, &entries[0])
            .unwrap();
        let mut pages = Pages {
            evidence: pin.evidence_id().into(),
            page: Some((1, false, "shared")),
            ..Default::default()
        };
        let first = pages.refresh(&mut core, &scope, "start").unwrap();
        assert!(!first.capabilities.complete);
        assert!(core.harness_preview_route(NOW, &request(&scope)).is_err());
        pages.page = Some((2, true, "other"));
        let caps = pages
            .refresh(&mut core, &scope, "end")
            .unwrap()
            .capabilities;
        assert!(pages.refresh(&mut core, &scope, "end").unwrap().replayed);
        assert_eq!(pages.reads.len(), 2);
        assert_eq!(pages.reads[0], pages.reads[1]);
        let read = &pages.reads[0];
        assert_eq!(read.source_id, source);
        assert_eq!(read.account_id, "subject");
        assert_eq!(read.profile_id, "profile");
        assert_eq!(read.generation, scope.generation);
        assert_eq!(caps.model_ids, ["shared", "other"]);
        let model = observe(source, Some((&caps.id, 2)));
        let live = ClientObservation::installation_candidates(
            &allowed,
            &[model.at_location(path, "file-1", "manifest")],
        );
        let view = core
            .harness_discover_installation(NOW, &mut pin, &live[0], None)
            .unwrap();
        assert!(view.installed && view.authenticated && view.readable && !view.executable);
        assert_eq!(view.scope, scope);
        assert_eq!(view.expires_at, END);
        assert_eq!(view.model_id.as_deref(), Some("shared"));
        assert_eq!(view.actions, ["new", "send"]);
        assert!(core
            .harness_catalog_evidence(NOW, &scope, "shared", &allowed, &model)
            .is_err());
        assert_eq!(db.count("SELECT count(*) FROM harness_route"), 0);
        let route = core
            .harness_preview_route(NOW, &request(&scope))
            .unwrap()
            .route
            .unwrap();
        assert_eq!(route.capabilities_id, caps.id);
        assert_eq!(route.model_id, view.model_id);
        no_dispatch(&db);
    }
}

#[test]
fn wave_a6_reject() {
    for source in SOURCES {
        let db = Scratch::new();
        let (mut core, scope) = setup(&db, source);
        let mut pages = Pages {
            evidence: "host".into(),
            page: Some((1, true, "shared")),
            ..Default::default()
        };
        let caps = pages
            .refresh(&mut core, &scope, "full")
            .unwrap()
            .capabilities;
        let allowed = [(source, Path::new(INSTALL))];
        let model = || observe(source, Some((&caps.id, 1)));
        let chosen = core
            .harness_preview_model(NOW, &request(&scope), &allowed, &model())
            .unwrap();
        let (action, permit) = authority(&chosen.route().id);
        let proof = Some((&action, &permit));
        let can_send = |core: &Core, client: &ClientObservation<'_>| {
            core.harness_discover(NOW, &scope, &allowed, client, proof)
                .unwrap()
                .executable
        };
        assert!(can_send(&core, &model()));
        assert!(core
            .harness_check_model(NOW, &chosen, &allowed, &model(), None)
            .is_ok());
        for invalid in [
            ClientObservation {
                account_id: None,
                ..model()
            },
            ClientObservation {
                account_id: Some("other"),
                ..model()
            },
            ClientObservation {
                profile_id: "other",
                ..model()
            },
            ClientObservation {
                generation: 2,
                ..model()
            },
            ClientObservation {
                online: false,
                ..model()
            },
            ClientObservation {
                verified_at: END,
                ..model()
            },
            ClientObservation {
                verified_at: "2026-12-24T23:59:59Z",
                expires_at: NOW,
                ..model()
            },
        ] {
            let list = core
                .harness_model_catalog(NOW, "chat", &allowed, &[("env", &invalid)])
                .unwrap();
            assert_eq!(list.len(), 1);
            assert!(!list[0].readable && !list[0].executable);
            assert!(list[0].model_id.is_none() && list[0].actions.is_empty());
            assert!(!can_send(&core, &invalid));
            assert!(core
                .harness_check_model(NOW, &chosen, &allowed, &invalid, None)
                .is_err());
        }
        pages.page = None;
        for _ in 0..2 {
            assert_eq!(
                pages
                    .refresh(&mut core, &scope, "offline")
                    .unwrap_err()
                    .code,
                code::TEMPORARILY_UNAVAILABLE
            );
        }
        assert!(pages.refresh(&mut core, &scope, "full").unwrap().replayed);
        assert!(!can_send(&core, &model()));
        assert!(core
            .harness_check_model(NOW, &chosen, &allowed, &model(), None)
            .is_err());
        pages.page = Some((2, false, "shared"));
        let partial = pages
            .refresh(&mut core, &scope, "partial")
            .unwrap()
            .capabilities;
        let incomplete = observe(source, Some((&partial.id, 2)));
        assert!(!can_send(&core, &incomplete));
        assert!(core
            .harness_preview_model(NOW, &request(&scope), &allowed, &incomplete)
            .is_err());
        core.harness_revoke_read_grant("read").unwrap();
        assert!(pages.refresh(&mut core, &scope, "revoked").is_err());
        assert_eq!(pages.reads.len(), 3);
        assert_eq!(db.count("SELECT count(*) FROM harness_route"), 1);
        no_dispatch(&db);
    }
}

#[test]
fn changed_installation_cannot_confirm_or_reuse_the_same_model() {
    let source = SOURCES[0];
    let db = Scratch::new();
    let (mut core, scope) = setup(&db, source);
    let mut pages = Pages {
        evidence: "host".into(),
        page: Some((1, true, "shared")),
        ..Default::default()
    };
    let caps = pages
        .refresh(&mut core, &scope, "full")
        .unwrap()
        .capabilities;
    let allowed = [(source, Path::new(INSTALL))];
    let original = observe(source, Some((&caps.id, 1)));
    let other = Path::new("/fixture/second/client");
    let replacement = ClientObservation {
        executable: Some(other),
        ..observe(source, Some((&caps.id, 1)))
    };
    let req = request(&scope);
    let mut choice = SessionChoice::default();
    let preview = core
        .harness_preview_session(NOW, &mut choice, &req, &allowed, &original)
        .unwrap();
    let moved = [(source, other)];
    let confirmation =
        core.harness_confirm_session(NOW, &mut choice, &preview, &moved, &replacement);
    let selected = core
        .harness_preview_model(NOW, &req, &allowed, &original)
        .unwrap();
    let checked = core.harness_check_model(NOW, &selected, &moved, &replacement, None);
    assert_eq!((confirmation.is_err(), checked.is_err()), (true, true));
    assert!(!format!("{preview:?}{selected:?}").contains(INSTALL));
    assert_eq!(db.count("SELECT count(*) FROM harness_route"), 1);
    assert_eq!(pages.reads.len(), 1);
    no_dispatch(&db);
}

#[test]
fn offline_breaks_page_series_after_restart() {
    interrupted_pages(false);
}

#[test]
fn replacement_grant_cannot_finish_partial_catalog() {
    interrupted_pages(true);
}

fn interrupted_pages(replace: bool) {
    let source = SOURCES[1];
    let db = Scratch::new();
    let (mut core, scope) = setup(&db, source);
    let mut pages = Pages {
        evidence: "host".into(),
        page: Some((1, false, "shared")),
        ..Default::default()
    };
    pages.refresh(&mut core, &scope, "partial").unwrap();
    if replace {
        core.harness_revoke_read_grant("read").unwrap();
        core.harness_register_read_grant(&grant(source, "second"))
            .unwrap();
    } else {
        pages.page = None;
        assert!(pages.refresh(&mut core, &scope, "lost").is_err());
    }
    drop(core);
    let mut core = db.open();
    let before = pages.reads.len();
    pages.page = Some((2, true, "other"));
    assert!(pages.refresh(&mut core, &scope, "late").is_err());
    assert_eq!(pages.reads.len(), before);
    assert!(core.harness_preview_route(NOW, &request(&scope)).is_err());
    assert_eq!(core.harness_events().unwrap().len(), 1);
    let fresh = select(&mut core);
    let caps = pages
        .refresh(&mut core, &fresh, "recover")
        .unwrap()
        .capabilities;
    assert_eq!(caps.model_ids, ["other"]);
    assert_eq!(pages.reads.len(), before + 1);
    assert_eq!(db.count("SELECT count(*) FROM harness_route"), 0);
    no_dispatch(&db);
}
