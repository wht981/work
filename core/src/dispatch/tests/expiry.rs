use super::super::{
    store, RunApprovalObservation, APPROVAL_PENDING, APPROVAL_RESOLVED, DECISION_ALLOW,
    RUN_ACCEPTED,
};
use super::{accepted_setup, caller, granted_scope_expires, submit_req, MockExec, EXP, NOW};
use crate::Core;
use handoff::api::code;
use handoff::api::execution::AnswerRunApproval;

#[test]
fn answer_approval_rejects_expired_execution_grant_or_scope() {
    // Approval still valid to 02:00, but execution grant/scope expire at 01:00.
    let mut core = Core::memory().unwrap();
    let c = caller();
    let run = accepted_setup(&mut core, &c, "s1", "route-1");
    let approval = core
        .execution_record_run_approval(
            NOW,
            &RunApprovalObservation {
                run_id: run.id.clone(),
                route_id: "route-1".into(),
                generation: 1,
                item_id: "item-1".into(),
                native_approval_id: "native-7".into(),
                scope_id: "s1".into(),
                expires_at: "2026-12-25T02:00:00Z".into(),
            },
        )
        .unwrap();
    let mut port = MockExec::ready();
    assert_eq!(
        core.execution_answer_approval(
            &c,
            "2026-12-25T01:30:00Z",
            &AnswerRunApproval {
                request_id: "ans-grant-exp".into(),
                expected_revision: 1,
                approval_id: approval.id.clone(),
                decision: DECISION_ALLOW.into(),
            },
            &mut port,
        )
        .unwrap_err()
        .code,
        code::AUTHORIZATION_EXPIRED
    );
    assert_eq!(port.answer_calls, 0);
    assert!(store::request(&core.db, "ans-grant-exp").unwrap().is_none());
    let stored = store::approval(&core.db, &approval.id).unwrap().unwrap();
    assert_eq!(stored.state, APPROVAL_PENDING);
    assert_eq!(stored.revision, 1);
    // Boundary: at the exact deadline the grant is already expired.
    assert_eq!(
        core.execution_answer_approval(
            &c,
            EXP,
            &AnswerRunApproval {
                request_id: "ans-grant-boundary".into(),
                expected_revision: 1,
                approval_id: approval.id.clone(),
                decision: DECISION_ALLOW.into(),
            },
            &mut port,
        )
        .unwrap_err()
        .code,
        code::AUTHORIZATION_EXPIRED
    );
    assert_eq!(port.answer_calls, 0);

    // Scope/grant expire at 02:00, but the approval itself expires at 01:00.
    let mut core2 = Core::memory().unwrap();
    granted_scope_expires(
        &mut core2,
        &c,
        "s1",
        "edit",
        "route-1",
        "2026-12-25T02:00:00Z",
    );
    let mut port2 = MockExec::ready();
    port2.send_accept = true;
    let run2 = core2
        .execution_submit_run(&c, NOW, &submit_req("s1", "sub-1"), &mut port2)
        .unwrap()
        .run;
    assert_eq!(run2.state, RUN_ACCEPTED);
    let approval2 = core2
        .execution_record_run_approval(
            NOW,
            &RunApprovalObservation {
                run_id: run2.id.clone(),
                route_id: "route-1".into(),
                generation: 1,
                item_id: "item-1".into(),
                native_approval_id: "native-8".into(),
                scope_id: "s1".into(),
                expires_at: EXP.into(),
            },
        )
        .unwrap();
    let mut port3 = MockExec::ready();
    assert_eq!(
        core2
            .execution_answer_approval(
                &c,
                "2026-12-25T01:30:00Z",
                &AnswerRunApproval {
                    request_id: "ans-approval-exp".into(),
                    expected_revision: 1,
                    approval_id: approval2.id.clone(),
                    decision: DECISION_ALLOW.into(),
                },
                &mut port3,
            )
            .unwrap_err()
            .code,
        code::AUTHORIZATION_EXPIRED
    );
    assert_eq!(port3.answer_calls, 0);
    assert!(store::request(&core2.db, "ans-approval-exp")
        .unwrap()
        .is_none());
    assert_eq!(
        store::approval(&core2.db, &approval2.id)
            .unwrap()
            .unwrap()
            .state,
        APPROVAL_PENDING
    );
    // Positive control: within both deadlines the answer still works once.
    let ok = core2
        .execution_answer_approval(
            &c,
            NOW,
            &AnswerRunApproval {
                request_id: "ans-ok".into(),
                expected_revision: 1,
                approval_id: approval2.id,
                decision: DECISION_ALLOW.into(),
            },
            &mut port3,
        )
        .unwrap();
    assert_eq!(ok.approval.state, APPROVAL_RESOLVED);
    assert_eq!(port3.answer_calls, 1);
}

#[test]
fn deadline_boundary_rejects_only_the_expired_native_approval() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let run = accepted_setup(&mut core, &c, "s1", "route-1");
    let deadline = "2026-12-25T00:05:00Z";
    let approval = core
        .execution_record_run_approval(
            NOW,
            &RunApprovalObservation {
                run_id: run.id,
                route_id: "route-1".into(),
                generation: 1,
                item_id: "item".into(),
                native_approval_id: "native".into(),
                scope_id: "s1".into(),
                expires_at: deadline.into(),
            },
        )
        .unwrap();
    let req = AnswerRunApproval {
        request_id: "boundary".into(),
        expected_revision: approval.revision,
        approval_id: approval.id,
        decision: DECISION_ALLOW.into(),
    };
    let before = core.execution_events().unwrap();
    let mut port = MockExec::ready();
    let result = core.execution_answer_approval(&c, deadline, &req, &mut port);
    assert_eq!(port.answer_calls, 0);
    assert_eq!(result.unwrap_err().code, code::AUTHORIZATION_EXPIRED);
    assert_eq!(before, core.execution_events().unwrap());
    assert!(store::request(&core.db, &req.request_id).unwrap().is_none());
}
