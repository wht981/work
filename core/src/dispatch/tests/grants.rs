use super::super::{store, DispatchCaller, ExecutionEvent, DECISION_ALLOW, DECISION_DENY};
use super::{
    caller, decide_allow, freeze, granted_scope, manager, request_approval, scope_def, submit_lost,
    submit_req, MockExec, EXP, NOW, TARGET,
};
use crate::Core;
use handoff::api::code;
use handoff::api::execution::{
    DecideExecutionGrant, ReadExecutionScope, RequestExecutionApproval, RevokeExecutionGrant,
};

#[test]
fn request_and_decide_grant_lifecycle() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    freeze(&mut core, &c, &scope_def("s1", "edit", "route-1"));
    let pending = core
        .execution_request_approval(
            &c,
            NOW,
            &RequestExecutionApproval {
                request_id: "req-s1".into(),
                expected_revision: 1,
                scope_id: "s1".into(),
            },
        )
        .unwrap();
    assert_eq!(pending.state, "pending");
    assert!(!pending.replayed);
    let view = core
        .execution_read_scope(
            &c,
            NOW,
            &ReadExecutionScope {
                scope_id: "s1".into(),
            },
        )
        .unwrap();
    assert!(view.pending_approval);
    assert!(view.limitations.contains(&"awaiting_approval".to_string()));

    let grant = decide_allow(&mut core, &c, "s1");
    assert_eq!(grant.permission, "execute");
    assert_eq!(grant.scope_id, "s1");
    assert_eq!(grant.scope_revision, 1);
    assert_eq!(grant.authority_id, "user");
    assert!(!grant.revoked);
    assert!(grant.spent_by.is_none());
    let view = core
        .execution_read_scope(
            &c,
            NOW,
            &ReadExecutionScope {
                scope_id: "s1".into(),
            },
        )
        .unwrap();
    assert!(view.approved);
    assert_eq!(view.grants.len(), 1);
    assert_eq!(
        core.execution_events()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, ExecutionEvent::ExecutionGrantChanged(_)))
            .count(),
        1
    );

    // Same requestId + same params replays; state changes did not break it.
    let replay_req = core
        .execution_request_approval(
            &c,
            NOW,
            &RequestExecutionApproval {
                request_id: "req-s1".into(),
                expected_revision: 1,
                scope_id: "s1".into(),
            },
        )
        .unwrap();
    assert!(replay_req.replayed);
    assert_eq!(replay_req.state, "approved");
    let replay_dec = core
        .execution_decide_grant(
            &c,
            NOW,
            &DecideExecutionGrant {
                request_id: "dec-s1".into(),
                expected_revision: 1,
                scope_id: "s1".into(),
                decision: DECISION_ALLOW.into(),
            },
        )
        .unwrap();
    assert!(replay_dec.replayed);
    assert_eq!(
        replay_dec.grant.as_ref().map(|g| g.id.clone()),
        Some(grant.id.clone())
    );
    assert_eq!(
        core.execution_events()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, ExecutionEvent::ExecutionGrantChanged(_)))
            .count(),
        1
    );
    // A new requestId cannot decide again, nor request approval again.
    assert_eq!(
        core.execution_decide_grant(
            &c,
            NOW,
            &DecideExecutionGrant {
                request_id: "dec-again".into(),
                expected_revision: 1,
                scope_id: "s1".into(),
                decision: DECISION_ALLOW.into(),
            },
        )
        .unwrap_err()
        .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(
        core.execution_request_approval(
            &c,
            NOW,
            &RequestExecutionApproval {
                request_id: "req-again".into(),
                expected_revision: 1,
                scope_id: "s1".into(),
            },
        )
        .unwrap_err()
        .code,
        code::INVALID
    );

    // Denial is recorded but never issues or consumes a grant.
    freeze(&mut core, &c, &scope_def("s2", "edit", "route-2"));
    request_approval(&mut core, &c, "s2");
    let denied = core
        .execution_decide_grant(
            &c,
            NOW,
            &DecideExecutionGrant {
                request_id: "dec-s2".into(),
                expected_revision: 1,
                scope_id: "s2".into(),
                decision: DECISION_DENY.into(),
            },
        )
        .unwrap();
    assert_eq!(denied.decision, DECISION_DENY);
    assert!(denied.grant.is_none());
    let view2 = core
        .execution_read_scope(
            &c,
            NOW,
            &ReadExecutionScope {
                scope_id: "s2".into(),
            },
        )
        .unwrap();
    assert!(!view2.approved);
    assert!(view2.grants.is_empty());
    assert!(view2.limitations.contains(&"approval_denied".to_string()));
    let replay_deny = core
        .execution_decide_grant(
            &c,
            NOW,
            &DecideExecutionGrant {
                request_id: "dec-s2".into(),
                expected_revision: 1,
                scope_id: "s2".into(),
                decision: DECISION_DENY.into(),
            },
        )
        .unwrap();
    assert!(replay_deny.replayed);
    assert_eq!(replay_deny.decision, DECISION_DENY);
    assert_eq!(
        core.execution_events()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, ExecutionEvent::ExecutionGrantChanged(_)))
            .count(),
        1
    );
}

#[test]
fn decide_rejections_write_nothing() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    freeze(&mut core, &c, &scope_def("s1", "edit", "route-1"));
    let bad_rev = core
        .execution_decide_grant(
            &c,
            NOW,
            &DecideExecutionGrant {
                request_id: "d1".into(),
                expected_revision: 2,
                scope_id: "s1".into(),
                decision: DECISION_ALLOW.into(),
            },
        )
        .unwrap_err();
    assert_eq!(bad_rev.code, code::REVISION_MISMATCH);
    let bad_decision = core
        .execution_decide_grant(
            &c,
            NOW,
            &DecideExecutionGrant {
                request_id: "d2".into(),
                expected_revision: 1,
                scope_id: "s1".into(),
                decision: "maybe".into(),
            },
        )
        .unwrap_err();
    assert_eq!(bad_decision.code, code::INVALID);
    core.execution_set_target_version(TARGET, "D").unwrap();
    let stale = core
        .execution_decide_grant(
            &c,
            NOW,
            &DecideExecutionGrant {
                request_id: "d3".into(),
                expected_revision: 1,
                scope_id: "s1".into(),
                decision: DECISION_ALLOW.into(),
            },
        )
        .unwrap_err();
    assert_eq!(stale.code, code::REVISION_MISMATCH);
    core.execution_set_target_version(TARGET, "C").unwrap();
    let expired = core
        .execution_decide_grant(
            &c,
            EXP,
            &DecideExecutionGrant {
                request_id: "d4".into(),
                expected_revision: 1,
                scope_id: "s1".into(),
                decision: DECISION_ALLOW.into(),
            },
        )
        .unwrap_err();
    assert_eq!(expired.code, code::AUTHORIZATION_EXPIRED);
    let other = DispatchCaller::new("srcA", "other", "acct", "prof", &["approve"]);
    let denied = core
        .execution_decide_grant(
            &other,
            NOW,
            &DecideExecutionGrant {
                request_id: "d5".into(),
                expected_revision: 1,
                scope_id: "s1".into(),
                decision: DECISION_ALLOW.into(),
            },
        )
        .unwrap_err();
    assert_eq!(denied.code, code::NOT_PERMITTED);
    assert!(store::grants_for_scope(&core.db, "s1").unwrap().is_empty());
    assert!(store::request(&core.db, "d1").unwrap().is_none());
    assert!(core.execution_events().unwrap().is_empty());
    // A valid decision later still creates exactly one grant.
    let ok = decide_allow(&mut core, &c, "s1");
    assert_eq!(ok.revision, 1);
}

#[test]
fn revoke_grant_preserves_spent_and_blocks_replay() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let grant = granted_scope(&mut core, &c, "s1", "edit", "route-1");
    let run = submit_lost(&mut core, &c, "s1", "sub-1");
    let spent = store::grant(&core.db, &grant.id).unwrap().unwrap();
    assert_eq!(spent.spent_by.as_deref(), Some(run.id.as_str()));
    assert_eq!(spent.revision, 2);
    let revoked = core
        .execution_revoke_grant(
            &c,
            NOW,
            &RevokeExecutionGrant {
                request_id: "rev-1".into(),
                expected_revision: 2,
                grant_id: grant.id.clone(),
            },
        )
        .unwrap();
    assert!(revoked.grant.revoked);
    assert_eq!(revoked.grant.revision, 3);
    assert_eq!(revoked.grant.spent_by.as_deref(), Some(run.id.as_str()));
    assert_eq!(
        core.execution_events()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, ExecutionEvent::ExecutionGrantChanged(_)))
            .count(),
        2
    );
    // Replay with original expectedRevision still returns the recorded result.
    let replay = core
        .execution_revoke_grant(
            &c,
            NOW,
            &RevokeExecutionGrant {
                request_id: "rev-1".into(),
                expected_revision: 2,
                grant_id: grant.id.clone(),
            },
        )
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.grant.revision, 3);
    assert_eq!(
        core.execution_events()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, ExecutionEvent::ExecutionGrantChanged(_)))
            .count(),
        2
    );
    // A new request cannot revoke again or use a stale revision.
    assert_eq!(
        core.execution_revoke_grant(
            &c,
            NOW,
            &RevokeExecutionGrant {
                request_id: "rev-2".into(),
                expected_revision: 3,
                grant_id: grant.id.clone(),
            },
        )
        .unwrap_err()
        .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(
        core.execution_revoke_grant(
            &c,
            NOW,
            &RevokeExecutionGrant {
                request_id: "rev-3".into(),
                expected_revision: 1,
                grant_id: grant.id.clone(),
            },
        )
        .unwrap_err()
        .code,
        code::REVISION_MISMATCH
    );
    // Same submit requestId replay after revoke must not return the old result.
    let mut port = MockExec::ready();
    let replay_submit = core
        .execution_submit_run(&c, NOW, &submit_req("s1", "sub-1"), &mut port)
        .unwrap_err();
    assert_eq!(replay_submit.code, code::AUTHORIZATION_WITHDRAWN);
    assert_eq!(port.external_calls(), 0);

    // Manager revoke on an unspent grant and unauthorized actor rejection.
    let g2 = granted_scope(&mut core, &c, "s2", "edit", "route-2");
    let other = DispatchCaller::new("srcA", "other", "acct", "prof", &["write"]);
    assert_eq!(
        core.execution_revoke_grant(
            &other,
            NOW,
            &RevokeExecutionGrant {
                request_id: "rev-s2-bad".into(),
                expected_revision: 1,
                grant_id: g2.id.clone(),
            },
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );
    let mgr = manager();
    let revoked2 = core
        .execution_revoke_grant(
            &mgr,
            NOW,
            &RevokeExecutionGrant {
                request_id: "rev-s2".into(),
                expected_revision: 1,
                grant_id: g2.id.clone(),
            },
        )
        .unwrap();
    assert!(revoked2.grant.revoked);
    assert!(revoked2.grant.spent_by.is_none());
    assert_eq!(revoked2.grant.revision, 2);
}
