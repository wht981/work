use super::approve_scope;
use super::exp_iso;
use super::full_session;
use super::now_iso;
use super::now_s;
use super::open_core;
use super::uniq;
use crate::compose::chat_event_to_incoming;
use crate::compose::coordination_event_to_incoming;
use crate::compose::MaterialsAccessAdapter;
use crate::materials::AccessPort;
use crate::materials::AccessRequest;
use crate::materials::AccessVerdict;

#[test]
fn n3_materials_access_scope_target_isolation_and_revoke_no_global_poison() {
    let core = open_core();
    let session = full_session();
    let ga = approve_scope(
        &core,
        &session,
        "sc-mat-A",
        "execute",
        "route-mat-A",
        "src-A",
        "v1",
        1,
    );
    let _gb = approve_scope(
        &core,
        &session,
        "sc-mat-B",
        "execute",
        "route-mat-B",
        "src-B",
        "v1",
        1,
    );
    let req_for = |scope: Option<&str>, target: Option<&str>| AccessRequest {
        actor: session.actor_id.clone(),
        action: "inspect".into(),
        permission: "execute".into(),
        source_id: target.map(str::to_string),
        scope_id: scope.map(str::to_string),
        object_id: target.map(str::to_string),
        destination_id: None,
        purpose_id: None,
    };
    let mac = MaterialsAccessAdapter::for_core(&core, &session, now_s());
    assert!(matches!(
        mac.authorize(&req_for(Some("sc-mat-A"), Some("src-A"))),
        AccessVerdict::Granted { .. }
    ));
    assert!(matches!(
        mac.authorize(&req_for(Some("sc-mat-B"), Some("src-B"))),
        AccessVerdict::Granted { .. }
    ));

    core.execution_revoke_grant(
        &session.dispatch_caller(session.source_id()),
        &now_iso(),
        &handoff::api::execution::RevokeExecutionGrant {
            request_id: "n3-revoke-a".into(),
            expected_revision: ga.revision,
            grant_id: ga.id.clone(),
        },
    )
    .unwrap();

    assert_eq!(
        mac.authorize(&req_for(Some("sc-mat-A"), Some("src-A"))),
        AccessVerdict::Revoked,
        "revoked scope A must stay Revoked and never fall back to coarse session allow"
    );
    assert!(matches!(
        mac.authorize(&req_for(Some("sc-mat-B"), Some("src-B"))),
        AccessVerdict::Granted { .. }
    ));
    assert!(matches!(
        mac.authorize(&req_for(None, Some("src-B"))),
        AccessVerdict::Granted { .. }
    ));
    assert_eq!(
        mac.authorize(&req_for(Some("route-mat-A"), Some("src-A"))),
        AccessVerdict::Revoked,
        "route_ref alias for scope A also matches the revoked fine-grained row"
    );

    let no_exec = session.clone().without_permission("execute");
    let mac_no = MaterialsAccessAdapter::for_core(&core, &no_exec, now_s());
    assert_eq!(
        mac_no.authorize(&req_for(Some("sc-mat-C"), Some("src-C"))),
        AccessVerdict::Denied,
        "session without permission is always Denied even on fallback path"
    );
    assert!(matches!(
        mac.authorize(&req_for(Some("sc-mat-C"), Some("src-C"))),
        AccessVerdict::Granted { .. }
    ));
}

#[test]
fn n6_repeat_revoke_keeps_revision_and_envelope_helpers_preserve_contract_fields() {
    let mut core = open_core();
    core.harness_register_read_grant(&crate::harness::ReadGrantInput {
        id: "rg-n6-1".into(),
        source_id: "srcA".into(),
        account_id: "acctA".into(),
        profile_id: "profA".into(),
        expires_at: exp_iso(),
    })
    .unwrap();
    core.harness_revoke_read_grant("rg-n6-1").unwrap();
    let h_rev1: i64 = core
        .db
        .query_row(
            "SELECT revision FROM harness_read_grant WHERE id='rg-n6-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let d_rev1: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dispatch_read_grant WHERE id='rg-n6-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    core.harness_revoke_read_grant("rg-n6-1").unwrap();
    let h_rev2: i64 = core
        .db
        .query_row(
            "SELECT revision FROM harness_read_grant WHERE id='rg-n6-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let d_rev2: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dispatch_read_grant WHERE id='rg-n6-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        h_rev1, h_rev2,
        "repeat revoke must not bump harness revision"
    );
    assert_eq!(
        d_rev1, d_rev2,
        "repeat revoke must not bump dispatch mirror revision"
    );

    let ck_row = crate::chat::ChatEventRow {
        seq: 1,
        event_id: uniq("ck-ev"),
        kind: "CheckpointSaved".into(),
        chat_id: "chat-n6".into(),
        revision: 42,
        detail: None,
        message_id: None,
        checkpoint_id: Some("cp-n6".into()),
        draft_id: Some("draft-n6".into()),
        draft_revision: Some(7),
    };
    let ck = chat_event_to_incoming(&ck_row, "archive-1", "acctA");
    assert_eq!(ck.source, "chat");
    assert_eq!(ck.kind, "CheckpointSaved");
    assert!(ck.payload.get("revision").is_none());
    assert_eq!(
        ck.payload.get("draftRevision").and_then(|v| v.as_i64()),
        Some(7)
    );

    let pc = handoff::api::coordination::ParticipantChanged {
        event_id: uniq("pc-ev"),
        kind: "participation".into(),
        target_ref: "user-1@prj-n6".into(),
        revision: 3,
        at: now_iso(),
    };
    let pc_ev = crate::coordination::CoordinationEvent::ParticipantChanged(pc);
    let pc_in = coordination_event_to_incoming(&pc_ev, "archive-1", "acctA");
    assert_eq!(pc_in.source, "coordination");
    assert_eq!(pc_in.kind, "ParticipantChanged");
    assert_eq!(
        pc_in.payload.get("kind").and_then(|v| v.as_str()),
        Some("participation")
    );
}
