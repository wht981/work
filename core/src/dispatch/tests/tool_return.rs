use super::super::{store, DispatchCaller, ExecutionEvent, ReturnAck, KIND_SUCCEEDED};
use super::{
    accepted_setup, caller, decide_allow, freeze, grant_disclose, granted_scope, obs_at,
    request_approval, return_proof, return_req, scope_with_target, set_parent, submit_lost,
    tool_return_context, tool_return_runs, tool_return_setup, MockExec, NOW,
};
use crate::Core;
use handoff::api::code;
use handoff::api::execution::ReturnToolResult;

#[test]
fn tool_return_once_channel_version_and_disclose_permit() {
    let c = caller();
    let mut core = Core::memory().unwrap();
    let (t1, t2) = tool_return_context(&mut core, &c);
    let mut port = MockExec::ready();
    port.return_ack = Some(ReturnAck::Received(return_proof(&t1, &t2)));
    let req = return_req(&t1, &t2, "ret-happy");
    let view = core
        .execution_return_tool_result(&c, NOW, &req, &mut port)
        .unwrap();
    assert_eq!(view.tool_return.state, "received");
    assert_eq!(view.tool_return.revision, 2);
    assert_eq!(port.return_calls, 1);
    let events: Vec<_> = core
        .execution_events()
        .unwrap()
        .into_iter()
        .filter_map(|e| match e {
            ExecutionEvent::ToolReturnChanged(t) => Some((t.state, t.revision)),
            _ => None,
        })
        .collect();
    assert_eq!(
        events,
        vec![("unknown".to_string(), 1), ("received".to_string(), 2)]
    );
    // Replay reads local state; a new request cannot resend the same slot.
    let mut port2 = MockExec::ready();
    let replay = core
        .execution_return_tool_result(&c, NOW, &req, &mut port2)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.tool_return.state, "received");
    assert_eq!(port2.return_calls, 0);
    let err = core
        .execution_return_tool_result(
            &c,
            NOW,
            &ReturnToolResult {
                request_id: "ret-2".into(),
                expected_revision: t1.revision,
                run_id: t1.id.clone(),
                call_id: "call-1".into(),
                review_run_id: t2.id.clone(),
                delivery_id: "delivery-1".into(),
                version: "C".into(),
            },
            &mut port2,
        )
        .unwrap_err();
    assert_eq!(err.code, code::TARGET_MISMATCH);
    assert_eq!(port2.return_calls, 0);

    // Missing disclose permit and wrong version produce zero external calls.
    let mut core2 = Core::memory().unwrap();
    let t1b = accepted_setup(&mut core2, &c, "s1", "route-1");
    core2
        .execution_record_waiting_call("call-1", &t1b.id, "route-1", 1)
        .unwrap();
    granted_scope(&mut core2, &c, "s2", "review", "route-2");
    let t2b = submit_lost(&mut core2, &c, "s2", "sub-2");
    core2
        .execution_observe_receipt(NOW, &obs_at(&t2b, "route-2", "review-done", KIND_SUCCEEDED))
        .unwrap();
    set_parent(&mut core2, &t2b.id, &t1b.id);
    core2.execution_set_target_version(&t2b.id, "C").unwrap();
    freeze(
        &mut core2,
        &c,
        &scope_with_target("sd", "disclose", "route-1", &t2b.id, "C"),
    );
    request_approval(&mut core2, &c, "sd");
    decide_allow(&mut core2, &c, "sd");
    let mut p = MockExec::ready();
    let wrong_version = core2
        .execution_return_tool_result(
            &c,
            NOW,
            &ReturnToolResult {
                request_id: "rv".into(),
                expected_revision: t1b.revision,
                run_id: t1b.id.clone(),
                call_id: "call-1".into(),
                review_run_id: t2b.id.clone(),
                delivery_id: "delivery-1".into(),
                version: "B".into(),
            },
            &mut p,
        )
        .unwrap_err();
    assert_eq!(wrong_version.code, code::NOT_PERMITTED);
    let no_disclose = DispatchCaller::new("srcA", "user", "acct", "prof", &["read"]);
    assert_eq!(
        core2
            .execution_return_tool_result(
                &no_disclose,
                NOW,
                &ReturnToolResult {
                    request_id: "rn".into(),
                    expected_revision: t1b.revision,
                    run_id: t1b.id.clone(),
                    call_id: "call-1".into(),
                    review_run_id: t2b.id.clone(),
                    delivery_id: "delivery-1".into(),
                    version: "C".into(),
                },
                &mut p,
            )
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    let wrong_review = core2
        .execution_return_tool_result(
            &c,
            NOW,
            &ReturnToolResult {
                request_id: "rw".into(),
                expected_revision: t1b.revision,
                run_id: t1b.id.clone(),
                call_id: "call-1".into(),
                review_run_id: "missing".into(),
                delivery_id: "delivery-1".into(),
                version: "C".into(),
            },
            &mut p,
        )
        .unwrap_err();
    // No disclose grant is bound to an unknown review run.
    assert_eq!(wrong_review.code, code::NOT_PERMITTED);
    // Missing waiting call.
    let missing_call = core2
        .execution_return_tool_result(
            &c,
            NOW,
            &ReturnToolResult {
                request_id: "rc".into(),
                expected_revision: t1b.revision,
                run_id: t1b.id.clone(),
                call_id: "call-missing".into(),
                review_run_id: t2b.id.clone(),
                delivery_id: "delivery-1".into(),
                version: "C".into(),
            },
            &mut p,
        )
        .unwrap_err();
    assert_eq!(missing_call.code, code::TARGET_MISMATCH);
    assert_eq!(p.return_calls, 0);
    assert!(store::tool_return_by_call(&core2.db, "call-1")
        .unwrap()
        .is_none());
}

#[test]
fn tool_return_unknown_replay_and_mismatched_proof() {
    // Unknown ack occupies the slot; replay never resends; new request blocked.
    let mut core = Core::memory().unwrap();
    let c = caller();
    let (t1, t2, ret) = tool_return_setup(&mut core, &c, None);
    assert_eq!(ret.state, "unknown");
    let mut p = MockExec::ready();
    let replay = core
        .execution_return_tool_result(&c, NOW, &return_req(&t1, &t2, "ret-1"), &mut p)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.tool_return.state, "unknown");
    assert_eq!(p.return_calls, 0);
    let err = core
        .execution_return_tool_result(&c, NOW, &return_req(&t1, &t2, "ret-new"), &mut p)
        .unwrap_err();
    assert_eq!(err.code, code::TARGET_MISMATCH);
    assert_eq!(p.return_calls, 0);
    assert_eq!(
        store::tool_return(&core.db, &ret.id)
            .unwrap()
            .unwrap()
            .state,
        "unknown"
    );

    // A mismatched received proof is isolated: stays unknown and not resent.
    let mut core2 = Core::memory().unwrap();
    let (t1b, t2b) = tool_return_context(&mut core2, &c);
    let mut p2 = MockExec::ready();
    let mut proof = return_proof(&t1b, &t2b);
    proof.version = "B".into();
    p2.return_ack = Some(ReturnAck::Received(proof));
    let view = core2
        .execution_return_tool_result(&c, NOW, &return_req(&t1b, &t2b, "ret-mismatch"), &mut p2)
        .unwrap();
    assert_eq!(view.tool_return.state, "unknown");
    assert_eq!(view.tool_return.revision, 1);
    assert_eq!(p2.return_calls, 1);
    let mut p3 = MockExec::ready();
    let replay2 = core2
        .execution_return_tool_result(&c, NOW, &return_req(&t1b, &t2b, "ret-mismatch"), &mut p3)
        .unwrap();
    assert!(replay2.replayed);
    assert_eq!(replay2.tool_return.state, "unknown");
    assert_eq!(p3.return_calls, 0);
    let err2 = core2
        .execution_return_tool_result(&c, NOW, &return_req(&t1b, &t2b, "ret-new"), &mut p3)
        .unwrap_err();
    assert_eq!(err2.code, code::TARGET_MISMATCH);
    assert_eq!(p3.return_calls, 0);
    assert_eq!(
        store::tool_return(&core2.db, &view.tool_return.id)
            .unwrap()
            .unwrap()
            .state,
        "unknown"
    );
}

#[test]
fn return_tool_rejects_foreign_disclose_grants_and_manager() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let (t1, t2) = tool_return_runs(&mut core, &c);

    // Grants issued by another profile, account, source or actor on the same
    // target/version must never authorize this waiting run's disclosure.
    let wrong_profile = DispatchCaller::new(
        "srcA",
        "user",
        "acct",
        "profB",
        &["read", "write", "approve"],
    );
    grant_disclose(&mut core, &wrong_profile, "sd-prof", "route-1", &t2.id, "C");
    let wrong_account = DispatchCaller::new(
        "srcA",
        "user",
        "acctB",
        "prof",
        &["read", "write", "approve"],
    );
    grant_disclose(&mut core, &wrong_account, "sd-acct", "route-1", &t2.id, "C");
    let wrong_source = DispatchCaller::new(
        "srcB",
        "user",
        "acct",
        "prof",
        &["read", "write", "approve"],
    );
    grant_disclose(&mut core, &wrong_source, "sd-src", "route-1", &t2.id, "C");
    let wrong_actor = DispatchCaller::new(
        "srcA",
        "intruder",
        "acct",
        "prof",
        &["read", "write", "approve"],
    );
    grant_disclose(&mut core, &wrong_actor, "sd-actor", "route-1", &t2.id, "C");

    let mut port = MockExec::ready();
    port.return_ack = Some(ReturnAck::Received(return_proof(&t1, &t2)));
    let err = core
        .execution_return_tool_result(&c, NOW, &return_req(&t1, &t2, "ret-1"), &mut port)
        .unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    assert_eq!(port.return_calls, 0);
    assert!(store::tool_return_by_call(&core.db, "call-1")
        .unwrap()
        .is_none());
    assert!(store::request(&core.db, "ret-1").unwrap().is_none());

    // Manager may read/revoke within the profile but cannot disclose for the
    // actor even with a matching disclose grant.
    let mgr_disclose = DispatchCaller::new(
        "srcA",
        "boss",
        "acct",
        "prof",
        &["read", "write", "disclose"],
    )
    .as_manager();
    grant_disclose(&mut core, &c, "sd", "route-1", &t2.id, "C");
    let mut mgr_port = MockExec::ready();
    mgr_port.return_ack = Some(ReturnAck::Received(return_proof(&t1, &t2)));
    assert_eq!(
        core.execution_return_tool_result(
            &mgr_disclose,
            NOW,
            &return_req(&t1, &t2, "ret-mgr"),
            &mut mgr_port,
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );
    assert_eq!(mgr_port.return_calls, 0);

    // Matching subject/profile/source/account/actor grant succeeds once.
    let mut ok_port = MockExec::ready();
    ok_port.return_ack = Some(ReturnAck::Received(return_proof(&t1, &t2)));
    let ok = core
        .execution_return_tool_result(&c, NOW, &return_req(&t1, &t2, "ret-2"), &mut ok_port)
        .unwrap();
    assert_eq!(ok.tool_return.state, "received");
    assert_eq!(ok_port.return_calls, 1);
}
