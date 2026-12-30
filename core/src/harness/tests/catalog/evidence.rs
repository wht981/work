use super::{err_code, facts_full, fresh, new_req, page, select_b, MockPort, World, EXPIRES, NOW};
use crate::harness::{ClientObservation, EnvironmentSnapshot, ModelObservation};
use handoff::api::{code, ApiError};
use std::path::Path;

const CLIENT: &str = "/fixture/bin/vendor-a";
const END: &str = "2026-12-25T00:01:00Z";

fn client() -> ClientObservation<'static> {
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
        expires_at: END,
        model: Some(ModelObservation {
            capabilities_id: "hcaps-1",
            revision: 1,
            model_id: "m7",
            actions: &["new", "send", "other"],
        }),
    }
}

fn evidence(
    w: &World,
    now: &str,
    obs: &ClientObservation<'_>,
) -> Result<EnvironmentSnapshot, ApiError> {
    w.core
        .harness_catalog_evidence(now, &w.scope, "m7", &[("vendorA", Path::new(CLIENT))], obs)
}

#[test]
fn h5_normal_current_model_is_passive_and_bounded() {
    let w = fresh();
    let changes = w.core.db.total_changes();
    let basis = evidence(&w, NOW, &client()).unwrap();
    assert_eq!(basis.harness.id, "A");
    assert_eq!(basis.harness.source_id, "vendorA");
    assert_eq!(basis.harness.account_id, "account1");
    assert_eq!(basis.harness.profile_id, "profile1");
    assert_eq!(basis.scope, w.scope);
    assert_eq!(basis.model_id.as_deref(), Some("m7"));
    assert_eq!(basis.capabilities_id.as_deref(), Some("hcaps-1"));
    assert_eq!(basis.capability_revision, Some(1));
    assert_eq!(basis.expires_at, END);
    assert_eq!(basis.actions, ["new", "send"]);
    assert!(basis.readable && !basis.executable);
    assert_eq!(w.core.db.total_changes(), changes);
}

#[test]
fn h5_installation_bound_catalog_requires_the_original_pin() {
    let mut w = fresh();
    w.scope = w
        .core
        .harness_select_scope("W", "A", None, facts_full())
        .unwrap();
    let mut obs = client();
    obs.model.as_mut().unwrap().capabilities_id = "hcaps-2";
    let path = Path::new(CLIENT);
    let entries = ClientObservation::installation_candidates(
        &[("vendorA", path)],
        &[obs.at_location(path, "file1", "manifest")],
    );
    let mut pin = w
        .core
        .harness_pin_installation(NOW, &w.scope, &entries[0])
        .unwrap();
    let mut reply = page(&w.scope, &facts_full(), 1, 1);
    reply.evidence_id = pin.evidence_id().into();
    let mut port = MockPort {
        page: Some(reply),
        ..Default::default()
    };
    let caps = w.refresh(&mut port, "pinned").unwrap().capabilities;
    assert_eq!(caps.id, "hcaps-2");
    assert_eq!(caps.model_ids, ["m7"]);

    let changes = w.core.db.total_changes();
    let denied = evidence(&w, NOW, &obs).unwrap_err();
    let bound = w
        .core
        .harness_discover_installation(NOW, &mut pin, &entries[0], None)
        .unwrap();
    assert_eq!(bound.model_id.as_deref(), Some("m7"));
    assert_eq!(bound.actions, ["new", "send"]);
    assert!(!bound.executable);
    assert_eq!(port.catalog_calls, 1);
    assert_eq!(w.core.db.total_changes(), changes);
    assert_eq!(denied.code, code::CAPABILITY_MISSING);
    assert_eq!(denied.reason, "须通过目录绑定的安装位置核实指定模型。");
}

#[test]
fn h5_reject_mixed_subject_and_source_revision_without_writes() {
    let w = fresh();
    let changes = w.core.db.total_changes();
    for field in [
        "account",
        "profile",
        "source",
        "generation",
        "version",
        "catalog",
        "revision",
        "model",
        "missing",
        "action",
    ] {
        let mut obs = client();
        let model = obs.model.as_mut().unwrap();
        match field {
            "account" => obs.account_id = Some("account2"),
            "profile" => obs.profile_id = "profile2",
            "source" => obs.source_id = "vendorB",
            "generation" => obs.generation += 1,
            "version" => obs.protocol_version = "v2",
            "catalog" => model.capabilities_id = "hcaps-2",
            "revision" => model.revision += 1,
            "model" => model.model_id = "m8",
            "missing" => obs.model = None,
            _ => model.actions = &["other"],
        }
        assert!(evidence(&w, NOW, &obs).is_err(), "{field}");
    }
    assert_eq!(w.core.db.total_changes(), changes);
}

#[test]
fn h5_unknown_offline_expired_and_removed_never_choose_another_model() {
    let mut w = fresh();
    let mut obs = client();
    assert_eq!(
        err_code(evidence(&w, END, &obs)),
        code::AUTHORIZATION_EXPIRED
    );
    obs.expires_at = EXPIRES;
    obs.online = false;
    assert_eq!(
        err_code(evidence(&w, NOW, &obs)),
        code::TEMPORARILY_UNAVAILABLE
    );
    obs.online = true;
    w.scope = w
        .core
        .harness_select_scope("W", "A", Some("loc1".into()), facts_full())
        .unwrap();
    assert_eq!(err_code(evidence(&w, NOW, &obs)), code::CAPABILITY_MISSING);
    let mut updated = page(&w.scope, &facts_full(), 1, 2);
    updated.model_ids = vec!["m8".into()];
    updated.expires_at = END.into();
    let mut port = MockPort {
        page: Some(updated),
        ..Default::default()
    };
    let caps = w.refresh(&mut port, "updated").unwrap().capabilities;
    let model = obs.model.as_mut().unwrap();
    model.capabilities_id = &caps.id;
    model.revision = caps.revision;
    let changes = w.core.db.total_changes();
    let removed = evidence(&w, NOW, &obs).unwrap_err();
    assert_eq!(removed.code, code::CAPABILITY_MISSING);
    assert_eq!(removed.reason, "当前目录中没有指定模型。");
    assert_eq!(
        err_code(evidence(&w, END, &obs)),
        code::AUTHORIZATION_EXPIRED
    );
    assert!(w.preview(&new_req(&w.scope, Some("m7"))).is_err());
    assert!(w.preview(&new_req(&w.scope, None)).unwrap().route.is_none());
    assert_eq!(w.core.db.total_changes(), changes);
    assert_eq!(port.catalog_calls, 1);
    select_b(&mut w, "account2", "profile1");
    assert_eq!(err_code(evidence(&w, NOW, &obs)), code::REVISION_MISMATCH);
}
