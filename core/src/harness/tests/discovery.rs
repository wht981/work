//! One synthetic installation. No file lookup, process, account or network.
use super::{err_code, fresh, harness, new_req, world_with_catalog_expiry, EXPIRES, NOW, PAST};
use crate::harness::{ClientObservation, ModelObservation};
use handoff::api::code;
use handoff::api::execution::{ExecutionGrant, ExecutionScope};
use std::path::Path;

const CLIENT: &str = "/fixture/bin/client";
const CUTOFF: &str = "2026-12-25T00:00:01Z";

fn allowed() -> [(&'static str, &'static Path); 1] {
    [("vendorA", Path::new(CLIENT))]
}

fn observation() -> ClientObservation<'static> {
    ClientObservation {
        source_id: "vendorA",
        executable: Some(Path::new(CLIENT)),
        client_version: "c1",
        protocol_version: "v1",
        account_id: Some("account1"),
        profile_id: "profile1",
        generation: 1,
        online: true,
        verified_at: NOW,
        expires_at: EXPIRES,
        model: Some(ModelObservation {
            capabilities_id: "hcaps-1",
            revision: 1,
            model_id: "m7",
            actions: &["new", "send", "unverified"],
        }),
    }
}

fn authority(route: String) -> (ExecutionScope, ExecutionGrant) {
    let scope = ExecutionScope {
        id: "approval".into(),
        revision: 1,
        actor_id: "actor".into(),
        origin_id: "origin".into(),
        action: "execute-chat".into(),
        account_id: "account1".into(),
        profile_id: "profile1".into(),
        target_id: "message".into(),
        target_version: "v1".into(),
        content_ref: "content".into(),
        route_ref: route,
        capability_revision: 1,
        limits_ref: "limits".into(),
        expires_at: EXPIRES.into(),
    };
    let grant = ExecutionGrant {
        id: "permission".into(),
        revision: 1,
        scope_id: scope.id.clone(),
        scope_revision: 1,
        authority_id: "owner".into(),
        permission: "execute".into(),
        expires_at: EXPIRES.into(),
        revoked: false,
        spent_by: None,
    };
    (scope, grant)
}

#[test]
fn passive_discovery_separates_installation_authentication_read_and_execution() {
    let mut w = fresh();
    let route = w
        .preview(&new_req(&w.scope, Some("m7")))
        .unwrap()
        .route
        .unwrap();
    let (scope, grant) = authority(route.id);
    let mut obs = observation();
    obs.executable = None;
    let discover = |client: &ClientObservation<'_>| {
        w.core
            .harness_discover(NOW, &w.scope, &allowed(), client, None)
            .unwrap()
    };
    let absent = discover(&obs);
    assert!(!absent.installed && !absent.authenticated && !absent.readable && !absent.executable);
    obs.executable = Some(Path::new(CLIENT));
    obs.account_id = None;
    let signed_out = discover(&obs);
    assert!(signed_out.installed && !signed_out.authenticated && !signed_out.readable);
    obs.account_id = Some("account1");
    obs.online = false;
    let offline = discover(&obs);
    assert!(offline.authenticated && !offline.readable && offline.actions.is_empty());
    obs.online = true;
    let read_only = discover(&obs);
    assert!(read_only.readable && !read_only.executable);
    assert_eq!(read_only.model_id.as_deref(), Some("m7"));
    assert_eq!(read_only.actions, ["new", "send"]);
    let ready = w
        .core
        .harness_discover(NOW, &w.scope, &allowed(), &obs, Some((&scope, &grant)))
        .unwrap();
    assert!(ready.executable);
    assert_eq!(ready.harness.account_id, "account1");
    assert_eq!(ready.scope.generation, 1);
    assert_eq!(ready.capability_revision, Some(1));
    assert_eq!(ready.verified_at, NOW);
    assert!(!format!("{ready:?}").contains(CLIENT));
    assert_eq!(w.core.harness_events().unwrap().len(), 1);
}

#[test]
fn model_actions_require_exact_evidence_and_expire_at_earliest_deadline() {
    let mut w = world_with_catalog_expiry(CUTOFF);
    let route = w
        .preview(&new_req(&w.scope, Some("m7")))
        .unwrap()
        .route
        .unwrap();
    let (scope, grant) = authority(route.id);
    let discover = |now, client: &ClientObservation<'_>| {
        w.core
            .harness_discover(now, &w.scope, &allowed(), client, Some((&scope, &grant)))
            .unwrap()
    };
    let good = observation();
    let ready = discover("2026-12-25T00:00:00.999Z", &good);
    assert!(ready.executable);
    assert_eq!(ready.expires_at, CUTOFF);
    for t in [
        PAST,
        CUTOFF,
        "2026-12-25T08:00:01+08:00",
        "2026-12-25T00:01:00Z",
    ] {
        let result = discover(t, &good);
        assert!(!result.executable && result.actions.is_empty());
    }
    for field in ["id", "revision", "model", "missing"] {
        let mut obs = observation();
        let proof = obs.model.as_mut().unwrap();
        match field {
            "id" => proof.capabilities_id = "hcaps-2",
            "revision" => proof.revision = 2,
            "model" => proof.model_id = "m9",
            _ => obs.model = None,
        }
        let result = discover(NOW, &obs);
        assert!(
            result.readable && !result.executable && result.actions.is_empty(),
            "{field}"
        );
    }
    let mut limited = observation();
    limited.model.as_mut().unwrap().actions = &["inspect"];
    let result = discover(NOW, &limited);
    assert_eq!(result.actions, ["inspect"]);
    assert!(!result.executable);
}

#[test]
fn stale_spent_revoked_or_wrong_subject_authority_cannot_enable_a_route() {
    let mut w = fresh();
    let route = w
        .preview(&new_req(&w.scope, Some("m7")))
        .unwrap()
        .route
        .unwrap();
    for failure in [
        "spent",
        "revoked",
        "expired",
        "scope",
        "revision",
        "route",
        "account",
        "profile",
        "capability",
        "action",
    ] {
        let (mut scope, mut grant) = authority(route.id.clone());
        match failure {
            "spent" => grant.spent_by = Some("run".into()),
            "revoked" => grant.revoked = true,
            "expired" => grant.expires_at = NOW.into(),
            "scope" => grant.scope_id = "other".into(),
            "revision" => grant.scope_revision += 1,
            "route" => scope.route_ref = "other".into(),
            "account" => scope.account_id = "account2".into(),
            "profile" => scope.profile_id = "profile2".into(),
            "capability" => scope.capability_revision += 1,
            _ => scope.action = "read".into(),
        }
        let result = w
            .core
            .harness_discover(
                NOW,
                &w.scope,
                &allowed(),
                &observation(),
                Some((&scope, &grant)),
            )
            .unwrap();
        assert!(!result.executable, "{failure}");
    }
    let (scope, grant) = authority(route.id);
    let next = w.scope_for("W", &super::facts_full(), 1);
    let mut obs = observation();
    obs.model.as_mut().unwrap().capabilities_id = "hcaps-2";
    let result = w
        .core
        .harness_discover(NOW, &next, &allowed(), &obs, Some((&scope, &grant)))
        .unwrap();
    assert!(result.readable && !result.executable);
}

#[derive(Default)]
struct Counter(usize);
impl handoff::Pool for Counter {
    fn acquire(&mut self, _: handoff::Config) -> Option<handoff::Lease> {
        self.0 += 1;
        None
    }
    fn release(&mut self, _: &handoff::Lease) {}
    fn take_exit(&mut self) -> Option<handoff::Exit> {
        None
    }
}
impl handoff::Connection for Counter {
    fn send(&mut self, _: &handoff::Lease, _: &handoff::Request) -> Option<String> {
        self.0 += 1;
        None
    }
    fn lookup(&mut self, _: &handoff::Request) -> Option<String> {
        self.0 += 1;
        None
    }
}

#[test]
fn forged_installations_unknown_identity_and_revocation_never_acquire_or_send() {
    let mut w = fresh();
    let route = w
        .preview(&new_req(&w.scope, Some("m7")))
        .unwrap()
        .route
        .unwrap();
    let (scope, grant) = authority(route.id);
    let mut core = w.core.with_ports(Counter::default(), Counter::default());
    for bad in [
        ClientObservation {
            executable: Some(Path::new("/fixture/bin/client-extra")),
            ..observation()
        },
        ClientObservation {
            executable: Some(Path::new("/fixture/bin/../bin/client")),
            ..observation()
        },
        ClientObservation {
            source_id: "other",
            ..observation()
        },
        ClientObservation {
            account_id: Some("account2"),
            ..observation()
        },
        ClientObservation {
            profile_id: "profile2",
            ..observation()
        },
        ClientObservation {
            generation: 2,
            ..observation()
        },
        ClientObservation {
            client_version: "c2",
            ..observation()
        },
        ClientObservation {
            online: false,
            ..observation()
        },
        ClientObservation {
            verified_at: PAST,
            expires_at: NOW,
            ..observation()
        },
    ] {
        let view = core
            .harness_discover(NOW, &w.scope, &allowed(), &bad, Some((&scope, &grant)))
            .unwrap();
        assert!(!view.executable && !view.readable && view.actions.is_empty());
        assert_eq!(view.harness.id, "A");
    }
    core.harness_revoke_read_grant("g1").unwrap();
    let denied = core.harness_discover(
        NOW,
        &w.scope,
        &allowed(),
        &observation(),
        Some((&scope, &grant)),
    );
    assert_eq!(err_code(denied), code::AUTHORIZATION_WITHDRAWN);
    assert_eq!((core.pool.0, core.wire.0), (0, 0));
}

#[test]
fn version_change_invalidates_catalog_but_label_change_does_not() {
    let mut w = fresh();
    let mut env = harness("A", "vendorA", "account1", "profile1");
    env.display_name = "新标签".into();
    w.core.harness_register(&env, Some(1)).unwrap();
    let req = new_req(&w.scope, Some("m7"));
    assert!(w.preview(&req).is_ok());
    env.protocol_version = "v2".into();
    w.core.harness_register(&env, Some(2)).unwrap();
    assert_eq!(err_code(w.preview(&req)), code::REVISION_MISMATCH);
    let mut invalid = harness("B", "vendorA", "Bearer private-fixture", "profile1");
    assert_eq!(
        err_code(w.core.harness_register(&invalid, None)),
        code::INVALID
    );
    invalid.account_id = "account2".into();
    assert_eq!(w.core.harness_register(&invalid, None).unwrap().revision, 1);
}

#[test]
fn same_native_thread_in_two_accounts_keeps_old_session_and_permission_separate() {
    let mut w = fresh();
    let a = w.bind_session("W", "thread");
    let route = w
        .preview(&new_req(&w.scope, Some("m7")))
        .unwrap()
        .route
        .unwrap();
    let (scope, mut grant) = authority(route.id);
    grant.expires_at = CUTOFF.into();
    let ready = w
        .core
        .harness_discover(
            NOW,
            &w.scope,
            &allowed(),
            &observation(),
            Some((&scope, &grant)),
        )
        .unwrap();
    assert!(ready.executable);
    assert_eq!(ready.expires_at, CUTOFF);
    let b = super::catalog::select_b(&mut w, "account2", "profile1");
    let intent = w
        .core
        .harness_register_intent("W", "B", "new", None, None, &b.scope_id, Some("other-run"))
        .unwrap();
    let second = w
        .core
        .harness_bind_session(&intent, "thread", "other-run", true)
        .unwrap();
    assert_ne!(a.id, second.id);
    assert_eq!(
        err_code(w.core.harness_discover(
            NOW,
            &w.scope,
            &allowed(),
            &observation(),
            Some((&scope, &grant))
        )),
        code::REVISION_MISMATCH
    );
    let mut obs = observation();
    obs.account_id = Some("account2");
    obs.model.as_mut().unwrap().capabilities_id = "hcaps-2";
    let view = w
        .core
        .harness_discover(NOW, &b, &allowed(), &obs, Some((&scope, &grant)))
        .unwrap();
    assert_eq!(view.harness.id, "B");
    assert!(view.readable && !view.executable);
    for session in [a, second] {
        let read = handoff::api::harness::ReadHarness {
            chat_id: "W".into(),
            harness_id: Some(session.harness_id.clone()),
            session_id: Some(session.id.clone()),
        };
        assert_eq!(w.core.harness_read(NOW, &read).unwrap().sessions, [session]);
    }
}

#[test]
fn legacy_alias_can_preview_but_is_not_a_second_discovered_identity() {
    let mut w = fresh();
    let alias = super::catalog::select_b(&mut w, "account1", "profile1");
    let mut req = new_req(&alias, Some("m7"));
    req.harness_id = alias.harness_id.clone();
    assert!(w.preview(&req).is_ok());
    assert_eq!(
        err_code(
            w.core
                .harness_discover(NOW, &alias, &allowed(), &observation(), None)
        ),
        code::NOT_PERMITTED
    );
    let read = handoff::api::harness::ReadHarness {
        chat_id: "W".into(),
        harness_id: None,
        session_id: None,
    };
    let view = w.core.harness_read(NOW, &read).unwrap();
    assert_eq!(view.harnesses.len(), 1);
    assert_eq!(view.harnesses[0].id, "A");
}
