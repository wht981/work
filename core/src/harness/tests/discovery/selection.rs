//! V1 fixtures for V2 and V3. All observations are synthetic.
use super::super::{catalog::select_b, grant};
use super::{
    allowed, authority, code, err_code, facts_full, fresh, new_req, observation, page,
    world_with_catalog_expiry, Counter, MockPort, CUTOFF, EXPIRES, NOW,
};
use crate::harness::{ClientObservation, ModelSelection};
use handoff::api::chat::Message;
use handoff::api::execution::{ExecutionGrant, ExecutionScope};

fn send_basis(selection: &ModelSelection) -> (Message, ExecutionScope, ExecutionGrant) {
    let basis = selection.basis();
    let (mut scope, grant) = authority(selection.route().id.clone());
    scope.origin_id = basis.scope.chat_id.clone();
    scope.action = "chat.send".into();
    scope.profile_id = basis.harness.profile_id.clone();
    scope.capability_revision = basis.capability_revision.unwrap();
    scope.target_version = "3".into();
    scope.content_ref = "message@3".into();
    let message = Message {
        id: "message".into(),
        chat_id: "W".into(),
        revision: 3,
        sequence: 1,
        source: "user".into(),
        author_id: Some("actor".into()),
        source_run_id: None,
        source_ref: None,
        text: Some("第三版".into()),
        reference_ids: vec![],
        target_id: Some("target".into()),
        route_id: Some(selection.route().id.clone()),
        created_at: NOW.into(),
    };
    (message, scope, grant)
}

fn same_name_profiles_reject_previous_selection() {
    let mut w = fresh();
    let a = observation();
    let first = w
        .core
        .harness_preview_model(NOW, &new_req(&w.scope, Some("m7")), &allowed(), &a)
        .unwrap();
    let scope_b = select_b(&mut w, "account1", "profile2");
    let mut b = ClientObservation {
        profile_id: "profile2",
        ..observation()
    };
    b.model.as_mut().unwrap().capabilities_id = "hcaps-2";
    let mut core = w.core.with_ports(Counter::default(), Counter::default());
    let entries = core
        .harness_model_catalog(NOW, "W", &allowed(), &[("A", &a), ("B", &b)])
        .unwrap();
    assert_eq!(entries.len(), 2);
    for (entry, scope, profile) in [
        (&entries[0], &w.scope, "profile1"),
        (&entries[1], &scope_b, "profile2"),
    ] {
        assert_eq!(&entry.scope, scope);
        assert_eq!(entry.harness.source_id, "vendorA");
        assert_eq!(entry.harness.account_id, "account1");
        assert_eq!(entry.harness.profile_id, profile);
        assert_eq!(entry.model_id.as_deref(), Some("m7"));
        assert_eq!(entry.capability_revision, Some(1));
        assert_eq!(entry.expires_at, EXPIRES);
        assert!(entry.installed && entry.authenticated && entry.readable && !entry.executable);
    }
    assert_ne!(entries[0].capabilities_id, entries[1].capabilities_id);
    assert_eq!((core.pool.0, core.wire.0), (0, 0));
    assert_eq!(
        err_code(core.harness_check_model(NOW, &first, &allowed(), &a, None)),
        code::REVISION_MISMATCH
    );
    let mut req = new_req(&scope_b, Some("m7"));
    req.harness_id = "B".into();
    let selected = core
        .harness_preview_model(NOW, &req, &allowed(), &b)
        .unwrap();
    assert_eq!(selected.basis(), &entries[1]);
    assert_ne!(selected.route().id, first.route().id);
    let (msg, scope, mut permission) = send_basis(&selected);
    permission.expires_at = CUTOFF.into();
    let checked = core
        .harness_check_model(
            NOW,
            &selected,
            &allowed(),
            &b,
            Some((&msg, &scope, &permission)),
        )
        .unwrap();
    assert!(checked.executable);
    assert_eq!(checked.expires_at, CUTOFF);
    assert_eq!(checked.harness.profile_id, "profile2");
    assert_eq!((core.pool.0, core.wire.0), (0, 0));
}

#[test]
fn v1_j02_reject() {
    same_environment_two_models_never_share_route_or_permission();
    same_name_profiles_reject_previous_selection();
    require_new_preview_after_refresh();
    check_unavailable_profiles();
    let mut w = world_with_catalog_expiry(CUTOFF);
    let req = new_req(&w.scope, Some("m7"));
    let client = observation();
    let mut limited = observation();
    limited.model.as_mut().unwrap().actions = &["new"];
    assert_eq!(
        err_code(
            w.core
                .harness_preview_model(NOW, &req, &allowed(), &limited)
        ),
        code::CAPABILITY_MISSING
    );
    let selection = w
        .core
        .harness_preview_model(NOW, &req, &allowed(), &client)
        .unwrap();
    assert_eq!(selection.route().id, "hroute-1");
    let (msg, scope, permission) = send_basis(&selection);
    let mut core = w.core.with_ports(Counter::default(), Counter::default());
    let send = Some((&msg, &scope, &permission));
    let check =
        |now, obs: &ClientObservation<'_>, proof: &ExecutionScope, grant: &ExecutionGrant| {
            core.harness_check_model(now, &selection, &allowed(), obs, Some((&msg, proof, grant)))
        };
    assert!(check(NOW, &client, &scope, &permission).unwrap().executable);
    assert_eq!(
        err_code(check(CUTOFF, &client, &scope, &permission)),
        code::AUTHORIZATION_EXPIRED
    );
    let switched = ClientObservation {
        account_id: Some("account2"),
        ..observation()
    };
    assert_eq!(
        err_code(check(NOW, &switched, &scope, &permission)),
        code::CAPABILITY_MISSING
    );
    reject_mismatched_authority(&scope, &permission, |s, g| {
        check(NOW, &client, s, g).is_err()
    });
    core.harness_revoke_read_grant("g1").unwrap();
    assert_eq!(
        err_code(core.harness_check_model(NOW, &selection, &allowed(), &client, send)),
        code::AUTHORIZATION_WITHDRAWN
    );
    core.harness_register_read_grant(&grant("g2", "vendorA", "account1", "profile1", EXPIRES))
        .unwrap();
    assert_eq!(
        err_code(core.harness_check_model(NOW, &selection, &allowed(), &client, send)),
        code::REVISION_MISMATCH
    );
    let next = core
        .harness_preview_model(NOW, &req, &allowed(), &client)
        .unwrap();
    assert!(core
        .harness_check_model(NOW, &next, &allowed(), &client, send)
        .is_err());
    let mut partial = page(&w.scope, &facts_full(), 1, 2);
    partial.complete = false;
    partial.missing = Some("page2".into());
    let mut port = MockPort {
        page: Some(partial),
        ..Default::default()
    };
    core.harness_refresh_capabilities(&mut port, NOW, &super::super::refresh(&w.scope, "partial"))
        .unwrap();
    assert!(core
        .harness_check_model(NOW, &next, &allowed(), &client, None)
        .is_err());
    assert_eq!(
        err_code(core.harness_preview_model(NOW, &req, &allowed(), &client)),
        code::CAPABILITY_MISSING
    );
    let entries = core
        .harness_model_catalog(NOW, "W", &allowed(), &[("A", &client)])
        .unwrap();
    assert!(entries[0].model_id.is_none() && entries[0].actions.is_empty());
    assert_eq!((port.catalog_calls, core.pool.0, core.wire.0), (1, 0, 0));
}

fn reject_mismatched_authority(
    scope: &ExecutionScope,
    permission: &ExecutionGrant,
    rejected: impl Fn(&ExecutionScope, &ExecutionGrant) -> bool,
) {
    for field in [
        "route",
        "version",
        "content",
        "origin",
        "actor",
        "action",
        "target",
        "model_revision",
        "profile",
        "revoked",
        "spent",
    ] {
        let (mut s, mut g) = (scope.clone(), permission.clone());
        match field {
            "route" => s.route_ref = "foreign".into(),
            "version" => s.target_version = "2".into(),
            "content" => s.content_ref = "message@2".into(),
            "actor" => s.actor_id = "another-user".into(),
            "origin" => s.origin_id = "another-chat".into(),
            "action" => s.action = "execute-chat".into(),
            "target" => s.target_id = "other".into(),
            "model_revision" => s.capability_revision += 1,
            "profile" => s.profile_id = "profile2".into(),
            "revoked" => g.revoked = true,
            _ => g.spent_by = Some("run".into()),
        }
        assert!(rejected(&s, &g), "{field}");
    }
}

fn same_environment_two_models_never_share_route_or_permission() {
    let mut w = fresh();
    let mut both = page(&w.scope, &facts_full(), 1, 2);
    both.model_ids.push("m8".into());
    let mut port = MockPort {
        page: Some(both),
        ..Default::default()
    };
    w.refresh(&mut port, "both").unwrap();
    let client = |model_id: &'static str| {
        let mut obs = observation();
        let proof = obs.model.as_mut().unwrap();
        proof.capabilities_id = "hcaps-2";
        proof.revision = 2;
        proof.model_id = model_id;
        obs
    };
    let (a, b) = (client("m7"), client("m8"));
    let list = w
        .core
        .harness_model_catalog(NOW, "W", &allowed(), &[("A", &a), ("A", &b)])
        .unwrap();
    assert_eq!(
        list.iter()
            .map(|s| s.model_id.as_deref())
            .collect::<Vec<_>>(),
        [Some("m7"), Some("m8")]
    );
    let mut select = |id, obs: &ClientObservation<'_>| {
        w.core
            .harness_preview_model(NOW, &new_req(&w.scope, Some(id)), &allowed(), obs)
            .unwrap()
    };
    let first = select("m7", &a);
    let other = select("m8", &b);
    let last = select("m7", &a);
    let (msg, scope, grant) = send_basis(&first);
    for (choice, obs) in [(&other, &b), (&last, &a)] {
        assert_ne!(choice.route().id, first.route().id);
        assert_eq!(
            err_code(w.core.harness_check_model(
                NOW,
                choice,
                &allowed(),
                obs,
                Some((&msg, &scope, &grant))
            )),
            code::TARGET_MISMATCH
        );
    }
    assert_eq!(port.catalog_calls, 1);
}

fn require_new_preview_after_refresh() {
    let mut w = fresh();
    let req = new_req(&w.scope, Some("m7"));
    let old = observation();
    let selection = w
        .core
        .harness_preview_model(NOW, &req, &allowed(), &old)
        .unwrap();
    let (msg, scope, permission) = send_basis(&selection);
    let send = Some((&msg, &scope, &permission));
    let mut port = MockPort::default();
    assert!(w.refresh(&mut port, "lost").is_err());
    assert!(w
        .core
        .harness_check_model(NOW, &selection, &allowed(), &old, send)
        .is_err());
    port.page = Some(page(&w.scope, &facts_full(), 1, 1));
    let restored = w.refresh(&mut port, "restore").unwrap().capabilities;
    assert_eq!(restored.id, selection.route().capabilities_id);
    assert_eq!(
        err_code(
            w.core
                .harness_check_model(NOW, &selection, &allowed(), &old, send)
        ),
        code::REVISION_MISMATCH
    );
    let second = w
        .core
        .harness_preview_model(NOW, &req, &allowed(), &old)
        .unwrap();
    port.page = Some(page(&w.scope, &facts_full(), 1, 2));
    let latest = w.refresh(&mut port, "new").unwrap().capabilities;
    assert_eq!(
        err_code(w.core.harness_preview_model(NOW, &req, &allowed(), &old)),
        code::CAPABILITY_MISSING
    );
    assert!(w
        .core
        .harness_check_model(NOW, &second, &allowed(), &old, None)
        .is_err());
    let mut client = observation();
    let model = client.model.as_mut().unwrap();
    model.capabilities_id = &latest.id;
    model.revision = latest.revision;
    let current = w
        .core
        .harness_preview_model(NOW, &req, &allowed(), &client)
        .unwrap();
    assert_eq!(current.basis().capability_revision, Some(2));
    assert!(w
        .core
        .harness_check_model(NOW, &current, &allowed(), &client, send)
        .is_err());
    assert_eq!(port.catalog_calls, 3);
}

fn check_unavailable_profiles() {
    let w = fresh();
    let core = w.core.with_ports(Counter::default(), Counter::default());
    let missing = ClientObservation {
        executable: None,
        ..observation()
    };
    let signed_out = ClientObservation {
        account_id: None,
        ..observation()
    };
    let offline = ClientObservation {
        online: false,
        ..observation()
    };
    let unknown = ClientObservation {
        model: None,
        ..observation()
    };
    for (client, installed, authenticated, readable) in [
        (missing, false, false, false),
        (signed_out, true, false, false),
        (offline, true, true, false),
        (unknown, true, true, true),
    ] {
        let list = core
            .harness_model_catalog(NOW, "W", &allowed(), &[("A", &client)])
            .unwrap();
        assert_eq!(list.len(), 1);
        let item = &list[0];
        assert_eq!(
            (item.installed, item.authenticated, item.readable),
            (installed, authenticated, readable)
        );
        assert!(!item.executable && item.model_id.is_none() && item.actions.is_empty());
    }
    assert_eq!((core.pool.0, core.wire.0), (0, 0));
}
