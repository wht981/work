use super::super::{
    store, DispatchCaller, ExecutionEvent, DECISION_ALLOW, KIND_ACCEPTED, RUN_ACCEPTED,
};
use super::{
    caller, freeze, granted_scope, manager, scope_def, submit_lost, submit_req, MockExec, EXP, NOW,
    TARGET,
};
use crate::Core;
use handoff::api::code;
use handoff::api::execution::{AnswerRunApproval, ReadRun, RevokeExecutionGrant, SubmitRun};

#[test]
fn submit_happy_path_replay_and_read_run() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let grant = granted_scope(&mut core, &c, "s1", "edit", "route-1");
    let mut port = MockExec::ready();
    port.send_accept = true;
    let view = core
        .execution_submit_run(&c, NOW, &submit_req("s1", "sub-1"), &mut port)
        .unwrap();
    assert!(!view.replayed);
    assert_eq!(view.run.state, RUN_ACCEPTED);
    assert_eq!(view.run.revision, 2);
    assert_eq!(view.run.target_version, "C");
    assert_eq!(port.acquire_calls, 1);
    assert_eq!(port.start_calls, 1);
    assert_eq!(port.send_calls, 1);
    assert_eq!(port.release_calls, 1);
    let spent = store::grant(&core.db, &grant.id).unwrap().unwrap();
    assert_eq!(spent.spent_by.as_deref(), Some(view.run.id.as_str()));
    let receipts = core.execution_receipts(&view.run.id).unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].kind, KIND_ACCEPTED);
    assert_eq!(receipts[0].event_id, "accept-1");
    assert!(!receipts[0].evidence_id.trim().is_empty());
    assert_eq!(receipts[0].run_revision, 2);
    let events = core.execution_events().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, ExecutionEvent::RunChanged(_)))
            .count(),
        2
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, ExecutionEvent::ReceiptRecorded(_)))
            .count(),
        1
    );

    // Same requestId replays without spending, acquiring or sending again.
    let mut replay_port = MockExec::ready();
    replay_port.send_accept = true;
    let replay = core
        .execution_submit_run(&c, NOW, &submit_req("s1", "sub-1"), &mut replay_port)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.run.state, RUN_ACCEPTED);
    assert_eq!(replay.run.revision, 2);
    assert_eq!(replay_port.external_calls(), 0);
    assert_eq!(core.execution_receipts(&view.run.id).unwrap().len(), 1);
    // GrantChanged + RunChanged(unknown) + RunChanged(accepted) + ReceiptRecorded
    assert_eq!(core.execution_events().unwrap().len(), 4);

    // Local reads by each selector and visibility rules.
    let by_run = core
        .execution_read_run(
            &c,
            &ReadRun {
                request_id: None,
                run_id: Some(view.run.id.clone()),
                message_id: None,
            },
        )
        .unwrap();
    assert_eq!(by_run.runs.len(), 1);
    assert_eq!(by_run.runs[0].id, view.run.id);
    let by_req = core
        .execution_read_run(
            &c,
            &ReadRun {
                request_id: Some("sub-1".into()),
                run_id: None,
                message_id: None,
            },
        )
        .unwrap();
    assert_eq!(by_req.runs.len(), 1);
    let by_msg = core
        .execution_read_run(
            &c,
            &ReadRun {
                request_id: None,
                run_id: None,
                message_id: Some("missing".into()),
            },
        )
        .unwrap();
    assert!(by_msg.runs.is_empty());
    assert_eq!(by_msg.missing, vec!["messageId".to_string()]);
    assert_eq!(
        core.execution_read_run(
            &c,
            &ReadRun {
                request_id: Some("sub-1".into()),
                run_id: Some(view.run.id.clone()),
                message_id: None,
            },
        )
        .unwrap_err()
        .code,
        code::INVALID
    );
    let no_read = DispatchCaller::new("srcA", "user", "acct", "prof", &["write"]);
    assert_eq!(
        core.execution_read_run(
            &no_read,
            &ReadRun {
                request_id: None,
                run_id: Some(view.run.id.clone()),
                message_id: None,
            },
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );
    let other = DispatchCaller::new("srcA", "other", "acct", "prof", &["read"]);
    let hidden = core
        .execution_read_run(
            &other,
            &ReadRun {
                request_id: None,
                run_id: Some(view.run.id.clone()),
                message_id: None,
            },
        )
        .unwrap();
    assert!(hidden.runs.is_empty());
    assert_eq!(hidden.missing, vec!["runId".to_string()]);
    // Manager in the same profile can read the record.
    let seen = core
        .execution_read_run(
            &manager(),
            &ReadRun {
                request_id: Some("sub-1".into()),
                run_id: None,
                message_id: None,
            },
        )
        .unwrap();
    assert_eq!(seen.runs.len(), 1);
}

#[test]
fn submit_conflicts_cross_subject_and_old_revision() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    granted_scope(&mut core, &c, "s1", "edit", "route-1");
    let run = submit_lost(&mut core, &c, "s1", "K1");
    // Same request id with different frozen params is rejected without port.
    let mut port = MockExec::ready();
    assert_eq!(
        core.execution_submit_run(
            &c,
            NOW,
            &SubmitRun {
                request_id: "K1".into(),
                expected_revision: 2,
                scope_id: "s1".into(),
            },
            &mut port,
        )
        .unwrap_err()
        .code,
        code::REQUEST_MISMATCH
    );
    assert_eq!(port.external_calls(), 0);
    // Reusing the submit requestId with another action conflicts (no leak).
    let mgr = manager();
    let conflict = core
        .execution_revoke_grant(
            &mgr,
            NOW,
            &RevokeExecutionGrant {
                request_id: "K1".into(),
                expected_revision: 2,
                grant_id: run.grant_id.clone(),
            },
        )
        .unwrap_err();
    assert_eq!(conflict.code, code::REQUEST_MISMATCH);
    assert!(!conflict.reason.contains(&run.id));
    // Old expectedRevision on a new id is stale and writes nothing.
    let mut port2 = MockExec::ready();
    assert_eq!(
        core.execution_submit_run(
            &c,
            NOW,
            &SubmitRun {
                request_id: "K2".into(),
                expected_revision: 5,
                scope_id: "s1".into(),
            },
            &mut port2,
        )
        .unwrap_err()
        .code,
        code::REVISION_MISMATCH
    );
    assert_eq!(port2.external_calls(), 0);
    assert!(store::request(&core.db, "K2").unwrap().is_none());
    // Cross-subject request ledger comparison: another caller with the same
    // requestId on an allowed action cannot see the original result.
    let other_actor = DispatchCaller::new("srcA", "other", "acct", "prof", &["write", "approve"]);
    let err = core
        .execution_answer_approval(
            &other_actor,
            NOW,
            &AnswerRunApproval {
                request_id: "K1".into(),
                expected_revision: 1,
                approval_id: "approval-1".into(),
                decision: DECISION_ALLOW.into(),
            },
            &mut MockExec::ready(),
        )
        .unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
}

#[test]
fn submit_rejections_zero_external_and_zero_writes() {
    // Missing execute permission.
    {
        let mut core = Core::memory().unwrap();
        let c = caller();
        granted_scope(&mut core, &c, "s1", "edit", "route-1");
        let no_exec = DispatchCaller::new("srcA", "user", "acct", "prof", &["read", "disclose"]);
        let mut port = MockExec::ready();
        assert_eq!(
            core.execution_submit_run(&no_exec, NOW, &submit_req("s1", "r1"), &mut port)
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
        assert_eq!(port.external_calls(), 0);
        assert!(store::request(&core.db, "r1").unwrap().is_none());
    }
    // Missing independent disclose permission for content.
    {
        let mut core = Core::memory().unwrap();
        let c = caller();
        granted_scope(&mut core, &c, "s1", "edit", "route-1");
        let no_disclose = DispatchCaller::new("srcA", "user", "acct", "prof", &["read", "execute"]);
        let mut port = MockExec::ready();
        assert_eq!(
            core.execution_submit_run(&no_disclose, NOW, &submit_req("s1", "r1"), &mut port)
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
        assert_eq!(port.external_calls(), 0);
    }
    // No grant at all.
    {
        let mut core = Core::memory().unwrap();
        let c = caller();
        freeze(&mut core, &c, &scope_def("s1", "edit", "route-1"));
        let mut port = MockExec::ready();
        assert_eq!(
            core.execution_submit_run(&c, NOW, &submit_req("s1", "r1"), &mut port)
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
        assert_eq!(port.external_calls(), 0);
    }
    // Revoked grant.
    {
        let mut core = Core::memory().unwrap();
        let c = caller();
        let g = granted_scope(&mut core, &c, "s1", "edit", "route-1");
        core.execution_revoke_grant(
            &c,
            NOW,
            &RevokeExecutionGrant {
                request_id: "rev".into(),
                expected_revision: 1,
                grant_id: g.id,
            },
        )
        .unwrap();
        let mut port = MockExec::ready();
        assert_eq!(
            core.execution_submit_run(&c, NOW, &submit_req("s1", "r1"), &mut port)
                .unwrap_err()
                .code,
            code::AUTHORIZATION_WITHDRAWN
        );
        assert_eq!(port.external_calls(), 0);
    }
    // Expired scope/grant at exact deadline.
    {
        let mut core = Core::memory().unwrap();
        let c = caller();
        granted_scope(&mut core, &c, "s1", "edit", "route-1");
        let mut port = MockExec::ready();
        assert_eq!(
            core.execution_submit_run(&c, EXP, &submit_req("s1", "r1"), &mut port)
                .unwrap_err()
                .code,
            code::AUTHORIZATION_EXPIRED
        );
        assert_eq!(port.external_calls(), 0);
    }
    // Stale target version.
    {
        let mut core = Core::memory().unwrap();
        let c = caller();
        granted_scope(&mut core, &c, "s1", "edit", "route-1");
        core.execution_set_target_version(TARGET, "D").unwrap();
        let mut port = MockExec::ready();
        assert_eq!(
            core.execution_submit_run(&c, NOW, &submit_req("s1", "r1"), &mut port)
                .unwrap_err()
                .code,
            code::REVISION_MISMATCH
        );
        assert_eq!(port.external_calls(), 0);
    }
    // Budget exhausted.
    {
        let mut core = Core::memory().unwrap();
        let c = caller();
        granted_scope(&mut core, &c, "s1", "edit", "route-1");
        core.execution_set_scope_limit("s1", 0).unwrap();
        let mut port = MockExec::ready();
        assert_eq!(
            core.execution_submit_run(&c, NOW, &submit_req("s1", "r1"), &mut port)
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
        assert_eq!(port.external_calls(), 0);
    }
    // Unparseable caller clock fails closed before any write/call.
    {
        let mut core = Core::memory().unwrap();
        let c = caller();
        granted_scope(&mut core, &c, "s1", "edit", "route-1");
        let mut port = MockExec::ready();
        assert_eq!(
            core.execution_submit_run(&c, "now", &submit_req("s1", "r1"), &mut port)
                .unwrap_err()
                .code,
            code::INVALID
        );
        assert_eq!(port.external_calls(), 0);
    }
}
