use super::super::{DispatchCaller, DECISION_ALLOW, RUN_UNKNOWN};
use super::{
    caller, decide_allow, freeze, granted_scope, manager, request_approval, scope_def, submit_req,
    MockExec, EXP, NOW,
};
use crate::Core;
use handoff::api::code;
use handoff::api::execution::{DecideExecutionGrant, ReadExecutionScope, RequestExecutionApproval};

#[test]
fn freeze_read_scope_immutability_and_visibility() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let s = scope_def("s1", "edit", "route-1");
    let frozen = freeze(&mut core, &c, &s);
    assert_eq!(frozen, s);
    let view = core
        .execution_read_scope(
            &c,
            NOW,
            &ReadExecutionScope {
                scope_id: "s1".into(),
            },
        )
        .unwrap();
    assert_eq!(view.scope, s);
    assert!(!view.pending_approval);
    assert!(!view.approved);
    assert!(view.grants.is_empty());
    assert!(view
        .limitations
        .contains(&"approval_not_requested".to_string()));
    assert!(view.limitations.contains(&"no_grant".to_string()));

    // Immutable preview: same id cannot be overwritten.
    let err = core.execution_freeze_scope(&c, &s, 1).unwrap_err();
    assert_eq!(err.code, code::INVALID);

    // Invisible/other actor and missing permission do not reveal existence.
    let other = DispatchCaller::new("srcA", "other", "acct", "prof", &["read", "write"]);
    assert_eq!(
        core.execution_read_scope(
            &other,
            NOW,
            &ReadExecutionScope {
                scope_id: "s1".into()
            }
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );
    let no_read = DispatchCaller::new("srcA", "user", "acct", "prof", &["write"]);
    assert_eq!(
        core.execution_read_scope(
            &no_read,
            NOW,
            &ReadExecutionScope {
                scope_id: "s1".into()
            }
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );
    let mgr = manager();
    assert!(core
        .execution_read_scope(
            &mgr,
            NOW,
            &ReadExecutionScope {
                scope_id: "s1".into()
            }
        )
        .is_ok());

    // Expiry is exact: now >= expiresAt is expired.
    let expired = core
        .execution_read_scope(
            &c,
            EXP,
            &ReadExecutionScope {
                scope_id: "s1".into(),
            },
        )
        .unwrap();
    assert!(expired.limitations.contains(&"scope_expired".to_string()));

    // Scope actor must match the trusted caller; malformed expiry rejected.
    let mut bad = scope_def("s2", "edit", "route-1");
    bad.actor_id = "other".to_string();
    assert_eq!(
        core.execution_freeze_scope(&c, &bad, 1).unwrap_err().code,
        code::NOT_PERMITTED
    );
    let mut bad_exp = scope_def("s3", "edit", "route-1");
    bad_exp.expires_at = "not-a-time".to_string();
    assert_eq!(
        core.execution_freeze_scope(&c, &bad_exp, 1)
            .unwrap_err()
            .code,
        code::INVALID
    );
}

#[test]
fn deadlines_compare_instants_not_text() {
    // 08:00+08:00 is the same instant as 00:00Z.
    let mut core = Core::memory().unwrap();
    let c = caller();
    let mut s = scope_def("s1", "edit", "route-1");
    s.expires_at = "2026-12-25T08:00:00+08:00".into();
    freeze(&mut core, &c, &s);
    core.execution_request_approval(
        &c,
        "2026-12-24T15:59:59Z",
        &RequestExecutionApproval {
            request_id: "r1".into(),
            expected_revision: 1,
            scope_id: "s1".into(),
        },
    )
    .unwrap();
    core.execution_decide_grant(
        &c,
        "2026-12-25T07:59:59+08:00",
        &DecideExecutionGrant {
            request_id: "d1".into(),
            expected_revision: 1,
            scope_id: "s1".into(),
            decision: DECISION_ALLOW.into(),
        },
    )
    .unwrap();
    let mut port = MockExec::ready();
    assert_eq!(
        core.execution_submit_run(
            &c,
            "2026-12-25T00:00:00Z",
            &submit_req("s1", "sub-1"),
            &mut port
        )
        .unwrap_err()
        .code,
        code::AUTHORIZATION_EXPIRED
    );
    assert_eq!(port.external_calls(), 0);

    // Fractional deadline: valid before, expired at exact instant.
    let mut core2 = Core::memory().unwrap();
    let mut s2 = scope_def("s2", "edit", "route-1");
    s2.expires_at = "2026-12-25T01:00:00.5Z".into();
    freeze(&mut core2, &c, &s2);
    request_approval(&mut core2, &c, "s2");
    decide_allow(&mut core2, &c, "s2");
    let mut early = MockExec::ready();
    let ok = core2
        .execution_submit_run(
            &c,
            "2026-12-25T01:00:00Z",
            &submit_req("s2", "sub-early"),
            &mut early,
        )
        .unwrap();
    assert_eq!(ok.run.state, RUN_UNKNOWN);
    assert_eq!(early.send_calls, 1);
    let mut late = MockExec::ready();
    // Same scope/grant is spent; exact deadline is expired before spend.
    granted_scope(&mut core2, &c, "s3", "edit", "route-2");
    assert_eq!(
        core2
            .execution_submit_run(
                &c,
                "2026-12-25T01:00:00.5Z",
                &submit_req("s3", "sub-late"),
                &mut late,
            )
            .unwrap_err()
            .code,
        code::AUTHORIZATION_EXPIRED
    );
    assert_eq!(late.external_calls(), 0);

    // Malformed timestamps fail closed at every registration/entry point.
    let mut core3 = Core::memory().unwrap();
    assert_eq!(
        core3
            .execution_register_read_grant("rg", "srcA", "acct", "prof", "2026-02-30T00:00:00Z")
            .unwrap_err()
            .code,
        code::INVALID
    );
    let mut bad = scope_def("bad", "edit", "route-1");
    bad.expires_at = "2026-12-25T24:00:00Z".into();
    assert_eq!(
        core3.execution_freeze_scope(&c, &bad, 1).unwrap_err().code,
        code::INVALID
    );
    freeze(&mut core3, &c, &scope_def("s4", "edit", "route-1"));
    assert_eq!(
        core3
            .execution_request_approval(
                &c,
                "2026-12-25T00:00:60Z",
                &RequestExecutionApproval {
                    request_id: "r-bad".into(),
                    expected_revision: 1,
                    scope_id: "s4".into(),
                },
            )
            .unwrap_err()
            .code,
        code::INVALID
    );
}
