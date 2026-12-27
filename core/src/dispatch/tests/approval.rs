use super::super::{
    store, AnswerAck, DispatchCaller, ExecutionEvent, APPROVAL_INVALID, APPROVAL_PENDING,
    APPROVAL_RESOLVED, APPROVAL_UNKNOWN, DECISION_ALLOW, DECISION_DENY, KIND_FAILED,
};
use super::{
    caller, granted_scope, obs_for, setup_accepted_with_approval, submit_req, temp_dispatch_db,
    tool_return_runs, MockExec, EXP, NOW,
};
use crate::Core;
use handoff::api::code;
use handoff::api::execution::{AnswerRunApproval, RevokeExecutionGrant};

#[test]
fn answer_approval_once_and_replay_without_reanswer() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let (_run, approval) = setup_accepted_with_approval(&mut core, &c);
    let mut port = MockExec::ready();
    let req = AnswerRunApproval {
        request_id: "ans-1".into(),
        expected_revision: 1,
        approval_id: approval.id.clone(),
        decision: DECISION_ALLOW.into(),
    };
    let view = core
        .execution_answer_approval(&c, NOW, &req, &mut port)
        .unwrap();
    assert_eq!(view.approval.state, APPROVAL_RESOLVED);
    assert_eq!(view.approval.revision, 3);
    assert_eq!(port.answer_calls, 1);
    assert_eq!(port.answered[0].route_id, "route-1");
    assert_eq!(port.answered[0].decision, DECISION_ALLOW);
    let events: Vec<_> = core
        .execution_events()
        .unwrap()
        .into_iter()
        .filter_map(|e| match e {
            ExecutionEvent::RunApprovalChanged(a) => Some((a.state, a.revision)),
            _ => None,
        })
        .collect();
    assert_eq!(
        events,
        vec![
            (APPROVAL_PENDING.to_string(), 1),
            (APPROVAL_UNKNOWN.to_string(), 2),
            (APPROVAL_RESOLVED.to_string(), 3),
        ]
    );
    // Same requestId replays locally without answering again.
    let mut port2 = MockExec::ready();
    let replay = core
        .execution_answer_approval(&c, NOW, &req, &mut port2)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.approval.state, APPROVAL_RESOLVED);
    assert_eq!(port2.answer_calls, 0);
    // New request for the resolved approval is rejected with zero port call.
    let mut port3 = MockExec::ready();
    let err = core
        .execution_answer_approval(
            &c,
            NOW,
            &AnswerRunApproval {
                request_id: "ans-2".into(),
                expected_revision: 3,
                approval_id: approval.id.clone(),
                decision: DECISION_DENY.into(),
            },
            &mut port3,
        )
        .unwrap_err();
    assert_eq!(err.code, code::TARGET_MISMATCH);
    assert_eq!(port3.answer_calls, 0);
}

#[test]
fn answer_approval_rejections_generation_expiry_revocation() {
    // External resolution records the resolved key and blocks answers.
    {
        let mut core = Core::memory().unwrap();
        let c = caller();
        let (_run, approval) = setup_accepted_with_approval(&mut core, &c);
        core.execution_resolve_approval_externally(NOW, &approval.id, DECISION_ALLOW)
            .unwrap();
        let mut port = MockExec::ready();
        assert_eq!(
            core.execution_answer_approval(
                &c,
                NOW,
                &AnswerRunApproval {
                    request_id: "ans".into(),
                    expected_revision: 2,
                    approval_id: approval.id.clone(),
                    decision: DECISION_DENY.into(),
                },
                &mut port,
            )
            .unwrap_err()
            .code,
            code::TARGET_MISMATCH
        );
        assert_eq!(port.answer_calls, 0);
    }
    // Old connection generation cannot be answered into a new window.
    {
        let mut core = Core::memory().unwrap();
        let c = caller();
        let (_run, approval) = setup_accepted_with_approval(&mut core, &c);
        core.execution_advance_route_generation("route-1").unwrap();
        let mut port = MockExec::ready();
        assert_eq!(
            core.execution_answer_approval(
                &c,
                NOW,
                &AnswerRunApproval {
                    request_id: "ans".into(),
                    expected_revision: 1,
                    approval_id: approval.id.clone(),
                    decision: DECISION_ALLOW.into(),
                },
                &mut port,
            )
            .unwrap_err()
            .code,
            code::TARGET_MISMATCH
        );
        assert_eq!(port.answer_calls, 0);
        let stored = store::approval(&core.db, &approval.id).unwrap().unwrap();
        assert_eq!(stored.state, APPROVAL_PENDING);
        assert_eq!(stored.revision, 1);
    }
    // Expired approval is refused without state change or port call.
    {
        let mut core = Core::memory().unwrap();
        let c = caller();
        let (_run, approval) = setup_accepted_with_approval(&mut core, &c);
        let mut port = MockExec::ready();
        assert_eq!(
            core.execution_answer_approval(
                &c,
                EXP,
                &AnswerRunApproval {
                    request_id: "ans".into(),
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
        assert_eq!(
            store::approval(&core.db, &approval.id)
                .unwrap()
                .unwrap()
                .state,
            APPROVAL_PENDING
        );
    }
    // Revoked grant and non-actor/non-approver are refused with zero calls.
    {
        let mut core = Core::memory().unwrap();
        let c = caller();
        let (run, approval) = setup_accepted_with_approval(&mut core, &c);
        let grant = store::grant(&core.db, &run.grant_id).unwrap().unwrap();
        core.execution_revoke_grant(
            &c,
            NOW,
            &RevokeExecutionGrant {
                request_id: "rev".into(),
                expected_revision: grant.revision,
                grant_id: grant.id,
            },
        )
        .unwrap();
        let mut port = MockExec::ready();
        assert_eq!(
            core.execution_answer_approval(
                &c,
                NOW,
                &AnswerRunApproval {
                    request_id: "ans".into(),
                    expected_revision: 1,
                    approval_id: approval.id.clone(),
                    decision: DECISION_ALLOW.into(),
                },
                &mut port,
            )
            .unwrap_err()
            .code,
            code::AUTHORIZATION_WITHDRAWN
        );
        let other = DispatchCaller::new("srcA", "other", "acct", "prof", &["approve"]);
        assert_eq!(
            core.execution_answer_approval(
                &other,
                NOW,
                &AnswerRunApproval {
                    request_id: "ans-other".into(),
                    expected_revision: 1,
                    approval_id: approval.id.clone(),
                    decision: DECISION_ALLOW.into(),
                },
                &mut port,
            )
            .unwrap_err()
            .code,
            code::NOT_PERMITTED
        );
        assert_eq!(port.answer_calls, 0);
    }
}

#[test]
fn answer_approval_unknown_and_rejected_ack() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let (_run, approval) = setup_accepted_with_approval(&mut core, &c);
    let mut port = MockExec::ready();
    port.answer_ack = Some(AnswerAck::Unknown);
    let req = AnswerRunApproval {
        request_id: "ans-u".into(),
        expected_revision: 1,
        approval_id: approval.id.clone(),
        decision: DECISION_ALLOW.into(),
    };
    let view = core
        .execution_answer_approval(&c, NOW, &req, &mut port)
        .unwrap();
    assert_eq!(view.approval.state, APPROVAL_UNKNOWN);
    assert_eq!(view.approval.revision, 2);
    assert_eq!(port.answer_calls, 1);
    let mut port2 = MockExec::ready();
    let replay = core
        .execution_answer_approval(&c, NOW, &req, &mut port2)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.approval.state, APPROVAL_UNKNOWN);
    assert_eq!(port2.answer_calls, 0);
    let mut port3 = MockExec::ready();
    assert_eq!(
        core.execution_answer_approval(
            &c,
            NOW,
            &AnswerRunApproval {
                request_id: "ans-2".into(),
                expected_revision: 2,
                approval_id: approval.id.clone(),
                decision: DECISION_DENY.into(),
            },
            &mut port3,
        )
        .unwrap_err()
        .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(port3.answer_calls, 0);

    // Explicit route rejection marks the approval invalid, never re-answers.
    let mut core2 = Core::memory().unwrap();
    let (_r2, a2) = setup_accepted_with_approval(&mut core2, &c);
    let mut p2 = MockExec::ready();
    p2.answer_ack = Some(AnswerAck::Rejected);
    let rej = core2
        .execution_answer_approval(
            &c,
            NOW,
            &AnswerRunApproval {
                request_id: "ans-r".into(),
                expected_revision: 1,
                approval_id: a2.id.clone(),
                decision: DECISION_DENY.into(),
            },
            &mut p2,
        )
        .unwrap();
    assert_eq!(rej.approval.state, APPROVAL_INVALID);
    assert_eq!(rej.approval.revision, 3);
    let mut p3 = MockExec::ready();
    assert_eq!(
        core2
            .execution_answer_approval(
                &c,
                NOW,
                &AnswerRunApproval {
                    request_id: "ans-r2".into(),
                    expected_revision: 3,
                    approval_id: a2.id,
                    decision: DECISION_DENY.into(),
                },
                &mut p3,
            )
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(p3.answer_calls, 0);
}

#[test]
fn external_approval_resolution_validates_clock_and_link_origin_seam() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let (_run, approval) = setup_accepted_with_approval(&mut core, &c);
    assert_eq!(
        core.execution_resolve_approval_externally("not-a-time", &approval.id, DECISION_ALLOW)
            .unwrap_err()
            .code,
        code::INVALID
    );
    let stored = store::approval(&core.db, &approval.id).unwrap().unwrap();
    assert_eq!(stored.state, APPROVAL_PENDING);
    assert_eq!(stored.revision, 1);
    let resolved = core
        .execution_resolve_approval_externally(NOW, &approval.id, DECISION_ALLOW)
        .unwrap();
    assert_eq!(resolved.state, APPROVAL_RESOLVED);
    assert_eq!(resolved.revision, 2);

    // Trusted origin seam: validates existence, subject and self-reference.
    let mut core2 = Core::memory().unwrap();
    let (t1, t2) = tool_return_runs(&mut core2, &c);
    assert_eq!(
        core2
            .execution_link_run_origin(&t2.id, &t2.id, None)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(
        core2
            .execution_link_run_origin(&t2.id, "missing", None)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    let other = DispatchCaller::new(
        "srcA",
        "other",
        "acct",
        "prof",
        &[
            "read",
            "write",
            "approve",
            "execute",
            "disclose",
            "external_read",
        ],
    );
    granted_scope(&mut core2, &other, "so", "publish", "route-9");
    let mut p = MockExec::ready();
    let foreign = core2
        .execution_submit_run(&other, NOW, &submit_req("so", "sub-o"), &mut p)
        .unwrap()
        .run;
    assert_eq!(
        core2
            .execution_link_run_origin(&t2.id, &foreign.id, None)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    core2
        .execution_link_run_origin(&t2.id, &t1.id, Some(&t1.id))
        .unwrap();
    let stored_t2 = store::run(&core2.db, &t2.id).unwrap().unwrap();
    assert_eq!(stored_t2.parent_run_id.as_deref(), Some(t1.id.as_str()));
    assert_eq!(stored_t2.retry_of.as_deref(), Some(t1.id.as_str()));
}

#[test]
fn rejected_answer_before_terminal_keeps_writer() {
    rejected_answer_keeps_writer(false);
}

#[test]
fn rejected_answer_after_terminal_keeps_writer() {
    rejected_answer_keeps_writer(true);
}

fn rejected_answer_keeps_writer(late_rejection: bool) {
    let path = temp_dispatch_db("rejected-answer");
    let mut core = Core::open(&path).unwrap();
    let c = caller();
    let (run, approval) = setup_accepted_with_approval(&mut core, &c);
    let terminal = obs_for(&run, "failed", KIND_FAILED);
    let mut port = MockExec::ready();
    port.answer_ack = Some(AnswerAck::Rejected);
    if late_rejection {
        let peer = Core::open(&path).unwrap();
        let proof = terminal.clone();
        port.on_answer = Some(Box::new(move || {
            assert!(
                peer.execution_observe_receipt(NOW, &proof)
                    .unwrap()
                    .recorded
            );
        }));
    }
    let req = AnswerRunApproval {
        request_id: "answer".into(),
        approval_id: approval.id.clone(),
        expected_revision: approval.revision,
        decision: DECISION_ALLOW.into(),
    };
    let answer = core
        .execution_answer_approval(&c, NOW, &req, &mut port)
        .unwrap();
    assert_eq!(answer.approval.state, APPROVAL_INVALID);
    if !late_rejection {
        assert!(
            core.execution_observe_receipt(NOW, &terminal)
                .unwrap()
                .recorded
        );
    }
    drop(core);
    let mut core = Core::open(&path).unwrap();
    assert!(
        core.execution_answer_approval(&c, NOW, &req, &mut port)
            .unwrap()
            .replayed
    );
    assert_eq!(port.answer_calls, 1);
    let next = granted_scope(&mut core, &c, "next", "other", "route-1");
    let submit = submit_req("next", "send-next");
    let blocked = core.execution_submit_run(&c, NOW, &submit, &mut port);
    assert_eq!(port.send_calls, 0);
    assert_eq!(port.acquire_calls, 0);
    assert_eq!(blocked.unwrap_err().code, code::WRITE_LOCK_HELD);
    assert!(store::grant(&core.db, &next.id)
        .unwrap()
        .unwrap()
        .spent_by
        .is_none());
    assert!(store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
    let resolved = core
        .execution_resolve_approval_externally(NOW, &approval.id, DECISION_DENY)
        .unwrap();
    assert_eq!(resolved.state, APPROVAL_RESOLVED);
    assert_eq!(resolved.revision, answer.approval.revision + 1);
    let duplicate = core
        .execution_resolve_approval_externally(NOW, &approval.id, DECISION_ALLOW)
        .unwrap();
    assert_eq!(duplicate, resolved);
    assert_eq!(
        store::approval(&core.db, &approval.id)
            .unwrap()
            .unwrap()
            .decision
            .as_deref(),
        Some(DECISION_DENY)
    );
    assert!(!store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
    core.execution_submit_run(&c, NOW, &submit, &mut port)
        .unwrap();
    assert_eq!(
        (port.send_calls, port.answer_calls, port.release_calls),
        (1, 1, 1)
    );
    drop(core);
    std::fs::remove_file(path).unwrap();
}
