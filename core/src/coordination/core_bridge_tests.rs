// Appended into coordination::tests by run_core_bridge_check.sh in an isolated
// copy that mounts BOTH `pub mod coordination;` and `pub mod dispatch;`.
// Pure safe Rust: bridge holds `&mut crate::Core` only inside short inner blocks
// between `precheck` borrows of `core.db` and `commit` borrows of `core.db`.

use super::*;
use crate::dispatch::{
    AcquireRequest, AnswerAck, ApprovalAnswerRequest, DispatchCaller, ExecutionPort, Lease,
    ReceiptObservation, ReconcilePort, ReconcileRequest, ReturnAck, ReturnProof,
    ReturnReconcileRequest, SendAck, SendRequest, StartAck, StartRequest, StopAck, StopRequest,
    ToolReturnRequest,
};
use handoff::api::execution::{
    DecideExecutionGrant, ExecutionScope, ReadRun, RequestExecutionApproval, SubmitRun,
};

const RC_NOW: &str = "2026-12-25T00:00:00Z";
const RC_EXP: &str = "2026-12-25T01:00:00Z";
const RC_TARGET: &str = "WK-42";

struct RcExecPort {
    return_calls: usize,
    return_ack: Option<ReturnAck>,
    send_accept: bool,
}

impl ExecutionPort for RcExecPort {
    fn acquire(&mut self, request: &AcquireRequest) -> Option<Lease> {
        Some(Lease {
            id: format!("lease-{}", request.run_id),
            source_id: request.source_id.clone(),
            account_id: request.account_id.clone(),
            profile_id: request.profile_id.clone(),
            route_id: request.route_ref.clone(),
            generation: request.generation,
        })
    }
    fn start(&mut self, _lease: &Lease, _request: &StartRequest) -> StartAck {
        StartAck::Started
    }
    fn send(&mut self, _lease: &Lease, request: &SendRequest) -> SendAck {
        if self.send_accept {
            SendAck::Observed(ReceiptObservation {
                run_id: request.run_id.clone(),
                source_id: "srcA".into(),
                account_id: "acct".into(),
                profile_id: "prof".into(),
                route_id: request.route_ref.clone(),
                generation: request.generation,
                native_object_id: format!("native-{}", request.run_id),
                native_run_id: Some(format!("native-run-{}", request.run_id)),
                event_id: format!("accept-{}", request.run_id),
                target_version: request.target_version.clone(),
                kind: "accepted".into(),
                evidence_id: "ev-accept".into(),
                observed_at: RC_NOW.into(),
                run_revision: None,
            })
        } else {
            SendAck::Unknown
        }
    }
    fn release(&mut self, _lease: &Lease) {}
    fn answer_approval(&mut self, _request: &ApprovalAnswerRequest) -> AnswerAck {
        AnswerAck::Resolved
    }
    fn stop(&mut self, _request: &StopRequest) -> StopAck {
        StopAck::Rejected
    }
    fn return_result(&mut self, _request: &ToolReturnRequest) -> ReturnAck {
        self.return_calls += 1;
        self.return_ack.clone().unwrap_or(ReturnAck::Unknown)
    }
}

struct RcRecPort {
    return_capable: bool,
    return_proof: Option<ReturnProof>,
    return_calls: usize,
}

impl ReconcilePort for RcRecPort {
    fn supports_reconcile(&self, _request: &ReconcileRequest) -> bool {
        false
    }
    fn lookup(&mut self, _request: &ReconcileRequest) -> Option<ReceiptObservation> {
        None
    }
    fn supports_return(&self, _request: &ReturnReconcileRequest) -> bool {
        self.return_capable
    }
    fn lookup_return(&mut self, _request: &ReturnReconcileRequest) -> Option<ReturnProof> {
        self.return_calls += 1;
        self.return_proof.clone()
    }
}

fn rc_caller(perms: &[&str]) -> DispatchCaller {
    DispatchCaller::new("srcA", "user", "acct", "prof", perms)
}

fn rc_actor(perms: &[&str]) -> ActorContext {
    ActorContext {
        user_id: "user".into(),
        source_id: "srcA".into(),
        account_id: "acct".into(),
        profile_id: "prof".into(),
        actor_kind: "user".into(),
        permissions: perms.iter().map(|s| s.to_string()).collect(),
        verified: true,
    }
}

fn rc_scope(
    who: &DispatchCaller,
    id: &str,
    action: &str,
    route: &str,
    target_id: &str,
    version: &str,
) -> ExecutionScope {
    ExecutionScope {
        id: id.into(),
        revision: 1,
        actor_id: who.actor_id.clone(),
        origin_id: "origin-1".into(),
        action: action.into(),
        account_id: who.account_id.clone(),
        profile_id: who.profile_id.clone(),
        target_id: target_id.into(),
        target_version: version.into(),
        content_ref: "content-1".into(),
        route_ref: route.into(),
        capability_revision: 1,
        limits_ref: "limits-1".into(),
        expires_at: RC_EXP.into(),
    }
}

fn rc_grant_scope(
    core: &mut crate::Core,
    who: &DispatchCaller,
    id: &str,
    action: &str,
    route: &str,
    target_id: &str,
    version: &str,
) {
    core.execution_freeze_scope(
        who,
        &rc_scope(who, id, action, route, target_id, version),
        1,
    )
    .unwrap();
    core.execution_request_approval(
        who,
        RC_NOW,
        &RequestExecutionApproval {
            request_id: format!("req-{id}"),
            expected_revision: 1,
            scope_id: id.into(),
        },
    )
    .unwrap();
    core.execution_decide_grant(
        who,
        RC_NOW,
        &DecideExecutionGrant {
            request_id: format!("dec-{id}"),
            expected_revision: 1,
            scope_id: id.into(),
            decision: "allow".into(),
        },
    )
    .unwrap();
}

fn rc_submit_run(
    core: &mut crate::Core,
    who: &DispatchCaller,
    scope_id: &str,
    request_id: &str,
    accept: bool,
) -> Run {
    let mut port = RcExecPort {
        return_calls: 0,
        return_ack: None,
        send_accept: accept,
    };
    core.execution_submit_run(
        who,
        RC_NOW,
        &SubmitRun {
            request_id: request_id.into(),
            expected_revision: 1,
            scope_id: scope_id.into(),
        },
        &mut port,
    )
    .unwrap()
    .run
}

struct RcCoreBridge<'a> {
    core: &'a mut crate::Core,
    dc: DispatchCaller,
    exec_p: &'a mut RcExecPort,
    rec_p: &'a mut RcRecPort,
}

impl ExecutionCoordinationPort for RcCoreBridge<'_> {
    fn run(&self, run_id: &str) -> Option<Run> {
        self.core
            .execution_read_run(
                &self.dc,
                &ReadRun {
                    request_id: None,
                    run_id: Some(run_id.to_string()),
                    message_id: None,
                },
            )
            .ok()
            .map(|v| v.runs.into_iter().next())
            .flatten()
    }

    fn link_run_origin(&mut self, child_run_id: &str, parent_run_id: &str) -> CoordResult<()> {
        self.core
            .execution_link_run_origin(child_run_id, parent_run_id, None)
    }

    fn return_tool_result(
        &mut self,
        _actor: &ActorContext,
        now: &str,
        req: &ReturnToolResult,
    ) -> CoordResult<ToolReturn> {
        self.core
            .execution_return_tool_result(&self.dc, now, req, self.exec_p)
            .map(|v| v.tool_return)
    }

    fn reconcile_tool_return(
        &mut self,
        _actor: &ActorContext,
        now: &str,
        req: &ReconcileToolReturn,
    ) -> CoordResult<ReturnReconcileOutcome> {
        self.core
            .execution_reconcile_tool_return(&self.dc, now, req, self.rec_p)
            .map(|v| ReturnReconcileOutcome {
                tool_return: v.tool_return,
                queried: v.queried,
            })
    }
}

struct RcCoreReader<'a> {
    core: &'a crate::Core,
    dc: DispatchCaller,
}

impl ExecutionCoordinationPort for RcCoreReader<'_> {
    fn run(&self, run_id: &str) -> Option<Run> {
        self.core
            .execution_read_run(
                &self.dc,
                &ReadRun {
                    request_id: None,
                    run_id: Some(run_id.to_string()),
                    message_id: None,
                },
            )
            .ok()
            .map(|v| v.runs.into_iter().next())
            .flatten()
    }
    fn link_run_origin(&mut self, _c: &str, _p: &str) -> CoordResult<()> {
        Err(ApiError::new(code::NOT_PERMITTED, "read only", None, &[]))
    }
    fn return_tool_result(
        &mut self,
        _a: &ActorContext,
        _n: &str,
        _r: &ReturnToolResult,
    ) -> CoordResult<ToolReturn> {
        Err(ApiError::new(code::NOT_PERMITTED, "read only", None, &[]))
    }
    fn reconcile_tool_return(
        &mut self,
        _a: &ActorContext,
        _n: &str,
        _r: &ReconcileToolReturn,
    ) -> CoordResult<ReturnReconcileOutcome> {
        Err(ApiError::new(code::NOT_PERMITTED, "read only", None, &[]))
    }
}

struct RcParts {
    dc: DispatchCaller,
    actor: ActorContext,
    t1: Run,
    t2: Run,
    proposal_id: String,
    step_id: String,
    ret_req: ReturnToolResult,
}

fn rc_new_parts(env: &Env, core: &mut crate::Core) -> RcParts {
    env.facts.s.borrow_mut().users.insert(
        "user".into(),
        User {
            id: "user".into(),
            name: "Core User".into(),
            revision: 1,
        },
    );
    let dc = rc_caller(&[
        "read",
        "write",
        "approve",
        "execute",
        "external_read",
        "disclose",
    ]);

    rc_grant_scope(core, &dc, "s1", "edit", "route-1", RC_TARGET, "C");
    let t1 = rc_submit_run(core, &dc, "s1", "sub-s1", true);
    assert_eq!(t1.state, "accepted");
    core.execution_record_waiting_call("call-1", &t1.id, "route-1", 1)
        .unwrap();

    rc_grant_scope(core, &dc, "s2", "review", "route-2", RC_TARGET, "C");
    let t2_raw = rc_submit_run(core, &dc, "s2", "sub-s2", false);
    let obs = ReceiptObservation {
        run_id: t2_raw.id.clone(),
        source_id: "srcA".into(),
        account_id: "acct".into(),
        profile_id: "prof".into(),
        route_id: "route-2".into(),
        generation: 1,
        native_object_id: "native-t2".into(),
        native_run_id: Some("native-run-t2".into()),
        event_id: "review-done".into(),
        target_version: "C".into(),
        kind: "succeeded".into(),
        evidence_id: "ev-t2".into(),
        observed_at: RC_NOW.into(),
        run_revision: None,
    };
    core.execution_observe_receipt(RC_NOW, &obs).unwrap();
    core.execution_set_target_version(&t2_raw.id, "C").unwrap();
    let t2 = core
        .execution_read_run(
            &dc,
            &ReadRun {
                request_id: None,
                run_id: Some(t2_raw.id.clone()),
                message_id: None,
            },
        )
        .unwrap()
        .runs
        .into_iter()
        .next()
        .unwrap();

    rc_grant_scope(core, &dc, "sd", "disclose", "route-1", &t2.id, "C");

    {
        let mut s = env.facts.s.borrow_mut();
        s.origin_runs.insert("tool-call-B1".into(), t1.id.clone());
        s.return_scopes.insert("rs-b1".into());
        s.allowed_returns.push((
            "rs-b1".into(),
            t1.id.clone(),
            "call-1".into(),
            t2.id.clone(),
            "delivery-1".into(),
            "C".into(),
        ));
        s.deliveries.insert("delivery-1".into(), "C".into());
    }

    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-rc-tool".into(),
        ProposalDraft {
            user_id: "user".into(),
            ..base_tool_draft()
        },
    );
    let dom = CoordinationDomain::new(&env.facts);
    let actor = rc_actor(&["read", "write", "disclose", "external_read"]);
    let p = dom
        .propose_coordination(
            &core.db,
            &actor,
            RC_NOW,
            &propose_req("rc-p1", "pd-rc-tool", None, 0),
        )
        .unwrap();
    dom.select_coordination(
        &core.db,
        &actor,
        RC_NOW,
        &SelectCoordination {
            request_id: "rc-sel1".into(),
            proposal_id: p.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();

    let ret_req = ReturnToolResult {
        request_id: "rc-ret-req".into(),
        expected_revision: t1.revision,
        run_id: t1.id.clone(),
        call_id: "call-1".into(),
        review_run_id: t2.id.clone(),
        delivery_id: "delivery-1".into(),
        version: "C".into(),
    };

    RcParts {
        dc,
        actor,
        t1,
        t2,
        proposal_id: p.proposal.id,
        step_id: p.steps[0].id.clone(),
        ret_req,
    }
}

fn rc_link_safe(
    dom: &CoordinationDomain<'_>,
    core: &mut crate::Core,
    parts: &RcParts,
    child_run_id: &str,
) {
    let lplan = dom
        .link_step_run_precheck(
            &core.db,
            &parts.actor,
            RC_NOW,
            &parts.proposal_id,
            &parts.step_id,
            child_run_id,
            &RcCoreReader {
                core,
                dc: parts.dc.clone(),
            },
        )
        .unwrap();
    let mut exec_p = RcExecPort {
        return_calls: 0,
        return_ack: None,
        send_accept: false,
    };
    let mut rec_p = RcRecPort {
        return_capable: false,
        return_proof: None,
        return_calls: 0,
    };
    {
        let mut bridge = RcCoreBridge {
            core,
            dc: parts.dc.clone(),
            exec_p: &mut exec_p,
            rec_p: &mut rec_p,
        };
        lplan.apply_bridge(&mut bridge).unwrap();
    }
    dom.link_step_run_commit(&core.db, &parts.actor, RC_NOW, &lplan)
        .unwrap();
}

#[test]
fn real_core_safe_bridge_f2_linked_review_run_enforced_before_bridge() {
    let env = Env::new();
    let mut core = crate::Core::memory().unwrap();
    let parts = rc_new_parts(&env, &mut core);
    let dom = CoordinationDomain::new(&env.facts);

    // 真实 link_step_run 三段式把 T2 绑定到步骤（#70 execution_link_run_origin 落库）
    rc_link_safe(&dom, &mut core, &parts, &parts.t2.id);
    let t2_after = core
        .execution_read_run(
            &parts.dc,
            &ReadRun {
                request_id: None,
                run_id: Some(parts.t2.id.clone()),
                message_id: None,
            },
        )
        .unwrap()
        .runs
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(
        t2_after.parent_run_id.as_deref(),
        Some(parts.t1.id.as_str())
    );

    // 创建另一个同属 T1 的复核 Run T3 并给它配 disclose 许可，但步骤绑定的是 T2
    rc_grant_scope(
        &mut core, &parts.dc, "s3", "review", "route-3", RC_TARGET, "C",
    );
    let t3_raw = rc_submit_run(&mut core, &parts.dc, "s3", "sub-s3", false);
    core.execution_observe_receipt(
        RC_NOW,
        &ReceiptObservation {
            run_id: t3_raw.id.clone(),
            source_id: "srcA".into(),
            account_id: "acct".into(),
            profile_id: "prof".into(),
            route_id: "route-3".into(),
            generation: 1,
            native_object_id: "native-t3".into(),
            native_run_id: Some("native-run-t3".into()),
            event_id: "t3-done".into(),
            target_version: "C".into(),
            kind: "succeeded".into(),
            evidence_id: "ev-t3".into(),
            observed_at: RC_NOW.into(),
            run_revision: None,
        },
    )
    .unwrap();
    core.execution_set_target_version(&t3_raw.id, "C").unwrap();
    rc_grant_scope(
        &mut core, &parts.dc, "sd-t3", "disclose", "route-1", &t3_raw.id, "C",
    );
    env.facts.s.borrow_mut().allowed_returns.push((
        "rs-b1".into(),
        parts.t1.id.clone(),
        "call-1".into(),
        t3_raw.id.clone(),
        "delivery-1".into(),
        "C".into(),
    ));

    let mut req_t3 = parts.ret_req.clone();
    req_t3.review_run_id = t3_raw.id.clone();
    req_t3.request_id = "rc-t3-attempt".into();
    let mut exec_p = RcExecPort {
        return_calls: 0,
        return_ack: Some(ReturnAck::Received(ReturnProof {
            source_id: "srcA".into(),
            account_id: "acct".into(),
            profile_id: "prof".into(),
            route_id: "route-1".into(),
            generation: 1,
            run_id: parts.t1.id.clone(),
            call_id: "call-1".into(),
            review_run_id: t3_raw.id.clone(),
            delivery_id: "delivery-1".into(),
            version: "C".into(),
        })),
        send_accept: false,
    };
    let mut rec_p = RcRecPort {
        return_capable: false,
        return_proof: None,
        return_calls: 0,
    };
    // precheck 直接拒绝（T2 已绑定），桥接从不执行
    assert_eq!(
        dom.return_to_origin_precheck(&core.db, &parts.actor, RC_NOW, &parts.step_id, &req_t3)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    {
        let mut bridge = RcCoreBridge {
            core: &mut core,
            dc: parts.dc.clone(),
            exec_p: &mut exec_p,
            rec_p: &mut rec_p,
        };
        let _ = &mut bridge;
    }
    assert_eq!(
        exec_p.return_calls, 0,
        "错误 reviewRunId 在真实 #70 桥接前被拦下，外部交还 0 次"
    );

    // local 无原工具通道 & origin 映射缺失在真实 Core 上同样桥接前 0 调用
    env.facts.s.borrow_mut().origin_runs.remove("tool-call-B1");
    assert_eq!(
        dom.return_to_origin_precheck(
            &core.db,
            &parts.actor,
            RC_NOW,
            &parts.step_id,
            &parts.ret_req
        )
        .unwrap_err()
        .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(exec_p.return_calls, 0);
}

#[test]
fn real_core_safe_bridge_f4_return_unknown_reconcile_received_then_replay_fresh() {
    let env = Env::new();
    let mut core = crate::Core::memory().unwrap();
    let parts = rc_new_parts(&env, &mut core);
    let dom = CoordinationDomain::new(&env.facts);
    rc_link_safe(&dom, &mut core, &parts, &parts.t2.id);

    // 真实 #70 交还，丢确认 -> unknown rev1
    let mut exec_p = RcExecPort {
        return_calls: 0,
        return_ack: None,
        send_accept: false,
    };
    let mut rec_p = RcRecPort {
        return_capable: true,
        return_proof: None,
        return_calls: 0,
    };
    let rplan = match dom
        .return_to_origin_precheck(
            &core.db,
            &parts.actor,
            RC_NOW,
            &parts.step_id,
            &parts.ret_req,
        )
        .unwrap()
    {
        ReturnOriginPlan::Ready(r) => r,
        ReturnOriginPlan::Replay(_) => panic!("unexpected replay"),
    };
    let tr = {
        let mut bridge = RcCoreBridge {
            core: &mut core,
            dc: parts.dc.clone(),
            exec_p: &mut exec_p,
            rec_p: &mut rec_p,
        };
        rplan.run_bridge(&parts.actor, RC_NOW, &mut bridge).unwrap()
    };
    let v1 = dom
        .return_to_origin_commit(&core.db, &parts.actor, RC_NOW, &rplan, &tr)
        .unwrap();
    assert_eq!(v1.tool_return.state, "unknown");
    assert_eq!(exec_p.return_calls, 1);

    // #70 要求独立 read_grant + external_read 才能核对
    core.execution_register_read_grant("rg1", "srcA", "acct", "prof", RC_EXP)
        .unwrap();
    let proof = ReturnProof {
        source_id: "srcA".into(),
        account_id: "acct".into(),
        profile_id: "prof".into(),
        route_id: "route-1".into(),
        generation: 1,
        run_id: parts.t1.id.clone(),
        call_id: "call-1".into(),
        review_run_id: parts.t2.id.clone(),
        delivery_id: "delivery-1".into(),
        version: "C".into(),
    };
    rec_p.return_proof = Some(proof);
    let qreq = ReconcileToolReturn {
        request_id: "rc-q-ok".into(),
        return_id: v1.tool_return.id.clone(),
        expected_revision: 1,
    };
    let qplan = match dom
        .reconcile_tool_return_precheck(&core.db, &parts.actor, RC_NOW, &qreq)
        .unwrap()
    {
        ReconcileReturnPlan::Query(q) => q,
        ReconcileReturnPlan::Replay(_) => panic!("first Q must not replay"),
    };
    let qout = {
        let mut bridge = RcCoreBridge {
            core: &mut core,
            dc: parts.dc.clone(),
            exec_p: &mut exec_p,
            rec_p: &mut rec_p,
        };
        qplan.run_bridge(&parts.actor, RC_NOW, &mut bridge).unwrap()
    };
    let rv = dom
        .reconcile_tool_return_commit(&core.db, &parts.actor, RC_NOW, &qplan, &qout)
        .unwrap();
    assert!(rv.queried);
    assert_eq!(rv.tool_return.state, "received");
    assert_eq!(rv.tool_return.revision, 2);

    // N7 真实桥接：Q 重放 precheck 直接返回 Replay，调用方不调 run_bridge（桥接零进入）
    assert!(matches!(
        dom.reconcile_tool_return_precheck(&core.db, &parts.actor, RC_NOW, &qreq)
            .unwrap(),
        ReconcileReturnPlan::Replay(_)
    ));
    assert_eq!(rec_p.return_calls, 1, "Q 重放零外部核对");

    // F4 真实桥接：重放原交还 requestId 返回 received rev2，且不回桥接、不二次外发
    match dom
        .return_to_origin_precheck(
            &core.db,
            &parts.actor,
            RC_NOW,
            &parts.step_id,
            &parts.ret_req,
        )
        .unwrap()
    {
        ReturnOriginPlan::Replay(view) => {
            assert!(view.replayed);
            assert_eq!(view.tool_return.state, "received");
            assert_eq!(view.tool_return.revision, 2);
        }
        ReturnOriginPlan::Ready(_) => panic!("return ledger hit must be Replay"),
    }
    assert_eq!(exec_p.return_calls, 1);
}

#[test]
fn real_core_safe_bridge_f3_revoked_run_read_permission_fail_closed() {
    let env = Env::new();
    let mut core = crate::Core::memory().unwrap();
    let parts = rc_new_parts(&env, &mut core);
    let dom = CoordinationDomain::new(&env.facts);

    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-rc-fu".into(),
        ProposalDraft {
            origin_kind: "local".into(),
            origin_ref: "user-act-1".into(),
            ..base_tool_draft()
        },
    );

    // 桥接主体被撤掉 read 权限：execution_read_run 返回 Err -> bridge.run() 为 None
    let reader_no_read = RcCoreReader {
        core: &core,
        dc: rc_caller(&["disclose"]),
    };
    let assess = dom
        .evaluate_followup(
            &core.db,
            &parts.actor,
            RC_NOW,
            &parts.step_id,
            "delivery-1",
            "C",
            "user",
            "user-act-1",
            &reader_no_read,
        )
        .unwrap();
    assert!(!assess.allowed && assess.unknown_blocked && !assess.takeover_allowed);
    let e = dom
        .propose_followup_analysis(
            &core.db,
            &parts.actor,
            RC_NOW,
            &propose_req("rc-f3-fu", "pd-rc-fu", None, 0),
            "user",
            "user-act-1",
            "delivery-1",
            "C",
            &parts.step_id,
            &reader_no_read,
        )
        .unwrap_err();
    assert_eq!(e.code, code::OUTCOME_UNCERTAIN);

    // 对照：有 read 权限时 T1 仍为 accepted（在 #70 中真实仍在等待），同样拒绝但非 unknown_blocked
    let reader_ok = RcCoreReader {
        core: &core,
        dc: parts.dc.clone(),
    };
    let a_ok = dom
        .evaluate_followup(
            &core.db,
            &parts.actor,
            RC_NOW,
            &parts.step_id,
            "delivery-1",
            "C",
            "user",
            "user-act-1",
            &reader_ok,
        )
        .unwrap();
    assert!(!a_ok.allowed && !a_ok.unknown_blocked);

    // 确证 T1 在 #70 内未被改动
    let t1_now = core
        .execution_read_run(
            &parts.dc,
            &ReadRun {
                request_id: None,
                run_id: Some(parts.t1.id.clone()),
                message_id: None,
            },
        )
        .unwrap()
        .runs
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(t1_now.state, "accepted");
}

#[test]
fn real_core_safe_bridge_local_commit_fail_then_retry_uses_70_dedup_no_resend() {
    let env = Env::new();
    let mut core = crate::Core::memory().unwrap();
    let parts = rc_new_parts(&env, &mut core);
    let dom = CoordinationDomain::new(&env.facts);
    rc_link_safe(&dom, &mut core, &parts, &parts.t2.id);

    let mut exec_p = RcExecPort {
        return_calls: 0,
        return_ack: Some(ReturnAck::Received(ReturnProof {
            source_id: "srcA".into(),
            account_id: "acct".into(),
            profile_id: "prof".into(),
            route_id: "route-1".into(),
            generation: 1,
            run_id: parts.t1.id.clone(),
            call_id: "call-1".into(),
            review_run_id: parts.t2.id.clone(),
            delivery_id: "delivery-1".into(),
            version: "C".into(),
        })),
        send_accept: false,
    };
    let mut rec_p = RcRecPort {
        return_capable: false,
        return_proof: None,
        return_calls: 0,
    };

    // 本地提交触发器注入失败：#70 已交还 1 次并落库，本地整笔回滚
    core.db
        .execute_batch(
            "CREATE TRIGGER inj_coord_ret BEFORE INSERT ON coordination_return BEGIN SELECT RAISE(FAIL,'inj-ret'); END;",
        )
        .unwrap();
    let rplan = match dom
        .return_to_origin_precheck(
            &core.db,
            &parts.actor,
            RC_NOW,
            &parts.step_id,
            &parts.ret_req,
        )
        .unwrap()
    {
        ReturnOriginPlan::Ready(r) => r,
        ReturnOriginPlan::Replay(_) => panic!("not replay"),
    };
    let tr1 = {
        let mut bridge = RcCoreBridge {
            core: &mut core,
            dc: parts.dc.clone(),
            exec_p: &mut exec_p,
            rec_p: &mut rec_p,
        };
        rplan.run_bridge(&parts.actor, RC_NOW, &mut bridge).unwrap()
    };
    assert_eq!(
        dom.return_to_origin_commit(&core.db, &parts.actor, RC_NOW, &rplan, &tr1)
            .unwrap_err()
            .code,
        code::TEMPORARILY_UNAVAILABLE
    );
    assert_eq!(exec_p.return_calls, 1, "桥接外发一次");
    assert!(super::store::return_by_step(&core.db, &parts.step_id)
        .unwrap()
        .is_none());

    // 去掉触发器后用原 requestId 重试：#70 自身去重不重发，本地台账补齐
    core.db
        .execute_batch("DROP TRIGGER inj_coord_ret;")
        .unwrap();
    let rplan2 = match dom
        .return_to_origin_precheck(
            &core.db,
            &parts.actor,
            RC_NOW,
            &parts.step_id,
            &parts.ret_req,
        )
        .unwrap()
    {
        ReturnOriginPlan::Ready(r) => r,
        ReturnOriginPlan::Replay(_) => panic!("local ledger rolled back so must be Ready"),
    };
    let tr2 = {
        let mut bridge = RcCoreBridge {
            core: &mut core,
            dc: parts.dc.clone(),
            exec_p: &mut exec_p,
            rec_p: &mut rec_p,
        };
        rplan2
            .run_bridge(&parts.actor, RC_NOW, &mut bridge)
            .unwrap()
    };
    assert_eq!(tr2.id, tr1.id);
    assert_eq!(
        exec_p.return_calls, 1,
        "重试由 #70 去重，外部交还计数始终为 1"
    );
    let v2 = dom
        .return_to_origin_commit(&core.db, &parts.actor, RC_NOW, &rplan2, &tr2)
        .unwrap();
    assert_eq!(v2.tool_return.state, "received");
    assert_eq!(
        super::store::return_by_step(&core.db, &parts.step_id)
            .unwrap()
            .unwrap()
            .state,
        "received"
    );
}

#[test]
fn real_core_safe_bridge_f8_return_ready_frozen_req_and_commit_consistency() {
    let env = Env::new();
    let mut core = crate::Core::memory().unwrap();
    let parts = rc_new_parts(&env, &mut core);
    let dom = CoordinationDomain::new(&env.facts);
    rc_link_safe(&dom, &mut core, &parts, &parts.t2.id);

    let ready = match dom
        .return_to_origin_precheck(
            &core.db,
            &parts.actor,
            RC_NOW,
            &parts.step_id,
            &parts.ret_req,
        )
        .unwrap()
    {
        ReturnOriginPlan::Ready(r) => r,
        ReturnOriginPlan::Replay(_) => panic!("not replay"),
    };

    // 换 principal 主体调 run_bridge：真实 #70 桥接零调用
    let mut other_actor = parts.actor.clone();
    other_actor.account_id = "other-acct".into();
    let mut exec_p = RcExecPort {
        return_calls: 0,
        return_ack: None,
        send_accept: false,
    };
    let mut rec_p = RcRecPort {
        return_capable: false,
        return_proof: None,
        return_calls: 0,
    };
    {
        let mut bridge = RcCoreBridge {
            core: &mut core,
            dc: parts.dc.clone(),
            exec_p: &mut exec_p,
            rec_p: &mut rec_p,
        };
        assert_eq!(
            ready
                .run_bridge(&other_actor, RC_NOW, &mut bridge)
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
    }
    assert_eq!(exec_p.return_calls, 0);

    // 伪造五元组不符的 tool_return 直接交 commit：写库前拒绝、去重台账无残留
    let bad_tr = ToolReturn {
        id: "bad-tr".into(),
        run_id: parts.ret_req.run_id.clone(),
        call_id: parts.ret_req.call_id.clone(),
        review_run_id: parts.ret_req.review_run_id.clone(),
        delivery_id: "other-delivery".into(),
        version: "D".into(),
        route_id: "route-1".into(),
        revision: 1,
        state: "received".into(),
    };
    assert_eq!(
        dom.return_to_origin_commit(&core.db, &parts.actor, RC_NOW, &ready, &bad_tr)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert!(super::store::request(&core.db, "rc-ret-req")
        .unwrap()
        .is_none());

    // 正常三段式 -> 原参数 precheck Replay，commit 二次调用幂等
    let tr = {
        let mut bridge = RcCoreBridge {
            core: &mut core,
            dc: parts.dc.clone(),
            exec_p: &mut exec_p,
            rec_p: &mut rec_p,
        };
        ready.run_bridge(&parts.actor, RC_NOW, &mut bridge).unwrap()
    };
    let c1 = dom
        .return_to_origin_commit(&core.db, &parts.actor, RC_NOW, &ready, &tr)
        .unwrap();
    let c2 = dom
        .return_to_origin_commit(&core.db, &parts.actor, RC_NOW, &ready, &tr)
        .unwrap();
    assert!(!c1.replayed && c2.replayed);
    assert_eq!(exec_p.return_calls, 1);
    assert!(matches!(
        dom.return_to_origin_precheck(
            &core.db,
            &parts.actor,
            RC_NOW,
            &parts.step_id,
            &parts.ret_req
        )
        .unwrap(),
        ReturnOriginPlan::Replay(_)
    ));
}

#[test]
fn real_core_safe_bridge_f8_link_commit_integrity_and_reconcile_principal() {
    let env = Env::new();
    let mut core = crate::Core::memory().unwrap();
    let parts = rc_new_parts(&env, &mut core);
    let dom = CoordinationDomain::new(&env.facts);

    // 内部构造 proposal_id 不匹配步骤的计划 commit -> 拒绝且 step_run 0 行
    rc_link_safe(&dom, &mut core, &parts, &parts.t2.id);
    let wrong_prop_plan = LinkStepRunPlan {
        proposal_id: "nonexistent-prop".into(),
        step_id: parts.step_id.clone(),
        child_run_id: "run-orphan-link".into(),
        parent_run_id: Some(parts.t1.id.clone()),
        already_linked: false,
        principal_key: principal_key(&parts.actor),
    };
    assert_eq!(
        dom.link_step_run_commit(&core.db, &parts.actor, RC_NOW, &wrong_prop_plan)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert!(super::store::step_run(&core.db, "run-orphan-link")
        .unwrap()
        .is_none());

    // 真实交还后做 reconcile 三段式：换主体 run_bridge 零调用，换目标 commit 拒绝
    let mut exec_p = RcExecPort {
        return_calls: 0,
        return_ack: None,
        send_accept: false,
    };
    let mut rec_p = RcRecPort {
        return_capable: true,
        return_proof: None,
        return_calls: 0,
    };
    let ret_tr = {
        let plan = match dom
            .return_to_origin_precheck(
                &core.db,
                &parts.actor,
                RC_NOW,
                &parts.step_id,
                &parts.ret_req,
            )
            .unwrap()
        {
            ReturnOriginPlan::Ready(r) => r,
            _ => unreachable!(),
        };
        let t = {
            let mut bridge = RcCoreBridge {
                core: &mut core,
                dc: parts.dc.clone(),
                exec_p: &mut exec_p,
                rec_p: &mut rec_p,
            };
            plan.run_bridge(&parts.actor, RC_NOW, &mut bridge).unwrap()
        };
        dom.return_to_origin_commit(&core.db, &parts.actor, RC_NOW, &plan, &t)
            .unwrap()
            .tool_return
    };
    core.execution_register_read_grant("rg-f8", "srcA", "acct", "prof", RC_EXP)
        .unwrap();
    let qreq = ReconcileToolReturn {
        request_id: "q-f8-1".into(),
        return_id: ret_tr.id.clone(),
        expected_revision: ret_tr.revision,
    };
    let qplan = match dom
        .reconcile_tool_return_precheck(&core.db, &parts.actor, RC_NOW, &qreq)
        .unwrap()
    {
        ReconcileReturnPlan::Query(q) => q,
        _ => unreachable!(),
    };
    let mut other_actor = parts.actor.clone();
    other_actor.account_id = "other-acct".into();
    {
        let mut bridge = RcCoreBridge {
            core: &mut core,
            dc: parts.dc.clone(),
            exec_p: &mut exec_p,
            rec_p: &mut rec_p,
        };
        assert!(qplan.run_bridge(&other_actor, RC_NOW, &mut bridge).is_err());
    }
    assert_eq!(rec_p.return_calls, 0, "换主体 reconcile 桥接零调用零查询");

    let outcome = {
        let mut bridge = RcCoreBridge {
            core: &mut core,
            dc: parts.dc.clone(),
            exec_p: &mut exec_p,
            rec_p: &mut rec_p,
        };
        qplan.run_bridge(&parts.actor, RC_NOW, &mut bridge).unwrap()
    };
    dom.reconcile_tool_return_commit(&core.db, &parts.actor, RC_NOW, &qplan, &outcome)
        .unwrap();
    assert!(matches!(
        dom.reconcile_tool_return_precheck(&core.db, &parts.actor, RC_NOW, &qreq)
            .unwrap(),
        ReconcileReturnPlan::Replay(_)
    ));
}

#[test]
fn real_core_safe_bridge_expiry_wrong_profile_and_late_rollback() {
    let env = Env::new();
    let mut core = crate::Core::memory().unwrap();
    let parts = rc_new_parts(&env, &mut core);
    let dom = CoordinationDomain::new(&env.facts);
    rc_link_safe(&dom, &mut core, &parts, &parts.t2.id);
    let mut exec_p = RcExecPort {
        return_calls: 0,
        send_accept: false,
        return_ack: Some(ReturnAck::Received(ReturnProof {
            source_id: "srcA".into(),
            account_id: "acct".into(),
            profile_id: "other".into(),
            route_id: "route-1".into(),
            generation: 1,
            run_id: parts.t1.id.clone(),
            call_id: "call-1".into(),
            review_run_id: parts.t2.id.clone(),
            delivery_id: "delivery-1".into(),
            version: "C".into(),
        })),
    };
    let mut rec_p = RcRecPort {
        return_capable: false,
        return_proof: None,
        return_calls: 0,
    };
    let prepare = |core: &crate::Core| {
        dom.return_to_origin_precheck(
            &core.db,
            &parts.actor,
            RC_NOW,
            &parts.step_id,
            &parts.ret_req,
        )
        .unwrap()
    };
    let ReturnOriginPlan::Ready(plan) = prepare(&core) else {
        panic!("unexpected replay")
    };
    // The frozen request cannot extend a disclosure permit.
    {
        let mut bridge = RcCoreBridge {
            core: &mut core,
            dc: parts.dc.clone(),
            exec_p: &mut exec_p,
            rec_p: &mut rec_p,
        };
        assert_eq!(
            plan.run_bridge(&parts.actor, RC_EXP, &mut bridge)
                .unwrap_err()
                .code,
            code::AUTHORIZATION_EXPIRED
        );
    }
    assert_eq!(exec_p.return_calls, 0);
    // Independent valid-time control. Only the profile on the receipt is wrong.
    let result = plan
        .run_bridge(
            &parts.actor,
            RC_NOW,
            &mut RcCoreBridge {
                core: &mut core,
                dc: parts.dc.clone(),
                exec_p: &mut exec_p,
                rec_p: &mut rec_p,
            },
        )
        .unwrap();
    assert_eq!(result.state, "unknown");
    core.db
        .execute_batch(
            "CREATE TEMP TRIGGER interrupt_request BEFORE INSERT ON coordination_request
        WHEN EXISTS(SELECT 1 FROM coordination_return)
        BEGIN SELECT RAISE(ABORT,'late interrupt'); END;",
        )
        .unwrap();
    let commit = || dom.return_to_origin_commit(&core.db, &parts.actor, RC_NOW, &plan, &result);
    assert_eq!(commit().unwrap_err().code, code::TEMPORARILY_UNAVAILABLE);
    assert!(super::store::return_by_step(&core.db, &parts.step_id)
        .unwrap()
        .is_none());
    assert!(super::store::request(&core.db, &parts.ret_req.request_id)
        .unwrap()
        .is_none());
    core.db
        .execute_batch("DROP TRIGGER interrupt_request")
        .unwrap();
    assert_eq!(commit().unwrap().tool_return.state, "unknown");
    let ReturnOriginPlan::Replay(view) = prepare(&core) else {
        panic!("lost replay")
    };
    assert_eq!(view.tool_return.state, "unknown");
    assert_eq!(exec_p.return_calls, 1);
    assert_eq!(rec_p.return_calls, 0);
}
