//! Synthetic tests for the dispatch domain (#70). Ports are pure mocks and
//! every timestamp/data value is fixed — no real account, model or subprocess
//! is involved.
use super::{
    AcquireRequest, AnswerAck, ApprovalAnswerRequest, DispatchCaller, ExecutionPort, Lease,
    ReceiptObservation, ReconcilePort, ReconcileRequest, ReturnAck, ReturnProof,
    ReturnReconcileRequest, RunApprovalObservation, SendAck, SendRequest, StartAck, StartRequest,
    StopAck, StopRequest, ToolReturnRequest, DECISION_ALLOW, KIND_ACCEPTED, KIND_SUCCEEDED,
    RUN_ACCEPTED, RUN_UNKNOWN,
};
use crate::Core;
use handoff::api::execution::{
    DecideExecutionGrant, ExecutionGrant, ExecutionScope, ReconcileRun, RequestExecutionApproval,
    ReturnToolResult, Run, RunApproval, SubmitRun, ToolReturn,
};

mod approval;
mod concurrent;
mod directed;
mod expiry;
mod faults;
mod grants;
mod read_grant;
mod receipts;
mod reconcile;
mod reconnect;
mod recovery;
mod scope;
mod session_writer;
mod stop;
mod submit;
mod tool_lookup;
mod tool_return;
mod writer;

const NOW: &str = "2026-12-25T00:00:00Z";
const EXP: &str = "2026-12-25T01:00:00Z";
const TARGET: &str = "WK-42";

fn caller() -> DispatchCaller {
    DispatchCaller::new(
        "srcA",
        "user",
        "acct",
        "prof",
        &[
            "read",
            "write",
            "approve",
            "execute",
            "external_read",
            "disclose",
        ],
    )
}

fn manager() -> DispatchCaller {
    DispatchCaller::new("srcA", "boss", "acct", "prof", &["read", "write"]).as_manager()
}

fn scope_def(id: &str, action: &str, route: &str) -> ExecutionScope {
    ExecutionScope {
        id: id.to_string(),
        revision: 1,
        actor_id: "user".to_string(),
        origin_id: "origin-1".to_string(),
        action: action.to_string(),
        account_id: "acct".to_string(),
        profile_id: "prof".to_string(),
        target_id: TARGET.to_string(),
        target_version: "C".to_string(),
        content_ref: "content-1".to_string(),
        route_ref: route.to_string(),
        capability_revision: 1,
        limits_ref: "limits-1".to_string(),
        expires_at: EXP.to_string(),
    }
}

fn scope_with_target(
    id: &str,
    action: &str,
    route: &str,
    target_id: &str,
    target_version: &str,
) -> ExecutionScope {
    let mut s = scope_def(id, action, route);
    s.target_id = target_id.to_string();
    s.target_version = target_version.to_string();
    s
}

fn scope_for(
    who: &DispatchCaller,
    id: &str,
    action: &str,
    route: &str,
    target_id: &str,
    target_version: &str,
) -> ExecutionScope {
    let mut s = scope_with_target(id, action, route, target_id, target_version);
    s.actor_id = who.actor_id.clone();
    s.account_id = who.account_id.clone();
    s.profile_id = who.profile_id.clone();
    s
}

fn freeze(core: &mut Core, who: &DispatchCaller, scope: &ExecutionScope) -> ExecutionScope {
    core.execution_freeze_scope(who, scope, 1).unwrap()
}

fn request_approval(core: &mut Core, who: &DispatchCaller, scope_id: &str) {
    core.execution_request_approval(
        who,
        NOW,
        &RequestExecutionApproval {
            request_id: format!("req-{scope_id}"),
            expected_revision: 1,
            scope_id: scope_id.to_string(),
        },
    )
    .unwrap();
}

fn decide_allow(core: &mut Core, who: &DispatchCaller, scope_id: &str) -> ExecutionGrant {
    core.execution_decide_grant(
        who,
        NOW,
        &DecideExecutionGrant {
            request_id: format!("dec-{scope_id}"),
            expected_revision: 1,
            scope_id: scope_id.to_string(),
            decision: DECISION_ALLOW.to_string(),
        },
    )
    .unwrap()
    .grant
    .unwrap()
}

fn granted_scope(
    core: &mut Core,
    who: &DispatchCaller,
    id: &str,
    action: &str,
    route: &str,
) -> ExecutionGrant {
    freeze(core, who, &scope_for(who, id, action, route, TARGET, "C"));
    request_approval(core, who, id);
    decide_allow(core, who, id)
}

fn granted_scope_expires(
    core: &mut Core,
    who: &DispatchCaller,
    id: &str,
    action: &str,
    route: &str,
    expires_at: &str,
) -> ExecutionGrant {
    let mut s = scope_for(who, id, action, route, TARGET, "C");
    s.expires_at = expires_at.to_string();
    freeze(core, who, &s);
    request_approval(core, who, id);
    decide_allow(core, who, id)
}

#[derive(Default)]
struct MockExec {
    on_acquire: Option<fn(&mut Lease)>,
    on_start: Option<Box<dyn FnOnce() + Send>>,
    on_send: Option<Box<dyn FnOnce() + Send>>,
    on_release: Option<Box<dyn FnOnce() + Send>>,
    on_answer: Option<Box<dyn FnOnce() + Send>>,
    acquire_calls: usize,
    start_calls: usize,
    send_calls: usize,
    release_calls: usize,
    answer_calls: usize,
    stop_calls: usize,
    return_calls: usize,
    acquire_ok: bool,
    start_zero: Option<String>,
    send_ack: Option<SendAck>,
    send_accept: bool,
    answer_ack: Option<AnswerAck>,
    stop_ack: Option<StopAck>,
    return_ack: Option<ReturnAck>,
    answered: Vec<ApprovalAnswerRequest>,
    stops: Vec<StopRequest>,
    returns: Vec<ToolReturnRequest>,
}

impl MockExec {
    fn ready() -> Self {
        Self {
            acquire_ok: true,
            ..Default::default()
        }
    }

    fn external_calls(&self) -> usize {
        self.acquire_calls
            + self.start_calls
            + self.send_calls
            + self.answer_calls
            + self.stop_calls
            + self.return_calls
    }
}

impl ExecutionPort for MockExec {
    fn acquire(&mut self, request: &AcquireRequest) -> Option<Lease> {
        self.acquire_calls += 1;
        if !self.acquire_ok {
            return None;
        }
        let mut lease = Lease {
            id: format!("lease-{}", request.run_id),
            source_id: request.source_id.clone(),
            account_id: request.account_id.clone(),
            profile_id: request.profile_id.clone(),
            route_id: request.route_ref.clone(),
            generation: request.generation,
        };
        if let Some(hook) = self.on_acquire.take() {
            hook(&mut lease);
        }
        Some(lease)
    }

    fn start(&mut self, _lease: &Lease, _request: &StartRequest) -> StartAck {
        self.start_calls += 1;
        if let Some(hook) = self.on_start.take() {
            hook();
        }
        match self.start_zero.clone() {
            Some(reason) => StartAck::ZeroSend(reason),
            None => StartAck::Started,
        }
    }

    fn send(&mut self, _lease: &Lease, request: &SendRequest) -> SendAck {
        self.send_calls += 1;
        if let Some(hook) = self.on_send.take() {
            hook();
        }
        if let Some(ack) = self.send_ack.clone() {
            return ack;
        }
        if self.send_accept {
            return SendAck::Observed(ReceiptObservation {
                run_id: request.run_id.clone(),
                source_id: "srcA".to_string(),
                account_id: "acct".to_string(),
                profile_id: "prof".to_string(),
                route_id: request.route_ref.clone(),
                generation: request.generation,
                native_object_id: format!("native-{}", request.run_id),
                native_run_id: Some(format!("native-run-{}", request.run_id)),
                event_id: "accept-1".to_string(),
                target_version: request.target_version.clone(),
                kind: KIND_ACCEPTED.to_string(),
                evidence_id: "ev-accept".to_string(),
                observed_at: NOW.to_string(),
                run_revision: None,
            });
        }
        SendAck::Unknown
    }

    fn release(&mut self, _lease: &Lease) {
        self.release_calls += 1;
        if let Some(hook) = self.on_release.take() {
            hook();
        }
    }

    fn answer_approval(&mut self, request: &ApprovalAnswerRequest) -> AnswerAck {
        self.answer_calls += 1;
        self.answered.push(request.clone());
        if let Some(hook) = self.on_answer.take() {
            hook();
        }
        self.answer_ack.clone().unwrap_or(AnswerAck::Resolved)
    }

    fn stop(&mut self, request: &StopRequest) -> StopAck {
        self.stop_calls += 1;
        self.stops.push(request.clone());
        self.stop_ack
            .clone()
            .unwrap_or(StopAck::Confirmed { effects_ref: None })
    }

    fn return_result(&mut self, request: &ToolReturnRequest) -> ReturnAck {
        self.return_calls += 1;
        self.returns.push(request.clone());
        self.return_ack.clone().unwrap_or(ReturnAck::Unknown)
    }
}

#[derive(Default)]
struct MockRec {
    capable: bool,
    lookup_result: Option<ReceiptObservation>,
    return_capable: bool,
    return_proof: Option<ReturnProof>,
    lookup_calls: usize,
    return_calls: usize,
}

impl ReconcilePort for MockRec {
    fn supports_reconcile(&self, _request: &ReconcileRequest) -> bool {
        self.capable
    }

    fn lookup(&mut self, _request: &ReconcileRequest) -> Option<ReceiptObservation> {
        self.lookup_calls += 1;
        self.lookup_result.clone()
    }

    fn supports_return(&self, _request: &ReturnReconcileRequest) -> bool {
        self.return_capable
    }

    fn lookup_return(&mut self, _request: &ReturnReconcileRequest) -> Option<ReturnProof> {
        self.return_calls += 1;
        self.return_proof.clone()
    }
}

fn obs_for(run: &Run, event: &str, kind: &str) -> ReceiptObservation {
    obs_at(run, "route-1", event, kind)
}

fn obs_at(run: &Run, route: &str, event: &str, kind: &str) -> ReceiptObservation {
    ReceiptObservation {
        run_id: run.id.clone(),
        source_id: "srcA".to_string(),
        account_id: "acct".to_string(),
        profile_id: "prof".to_string(),
        route_id: route.to_string(),
        generation: 1,
        native_object_id: format!("native-{}", run.id),
        native_run_id: Some(format!("native-run-{}", run.id)),
        event_id: event.to_string(),
        target_version: "C".to_string(),
        kind: kind.to_string(),
        evidence_id: "ev-1".to_string(),
        observed_at: NOW.to_string(),
        run_revision: None,
    }
}

fn submit_req(scope_id: &str, request_id: &str) -> SubmitRun {
    SubmitRun {
        request_id: request_id.to_string(),
        expected_revision: 1,
        scope_id: scope_id.to_string(),
    }
}

fn submit_lost(core: &mut Core, who: &DispatchCaller, scope_id: &str, request_id: &str) -> Run {
    let mut port = MockExec::ready();
    let view = core
        .execution_submit_run(who, NOW, &submit_req(scope_id, request_id), &mut port)
        .unwrap();
    assert_eq!(port.acquire_calls, 1);
    assert_eq!(port.start_calls, 1);
    assert_eq!(port.send_calls, 1);
    assert_eq!(view.run.state, RUN_UNKNOWN);
    view.run
}

fn accepted_setup(core: &mut Core, who: &DispatchCaller, scope_id: &str, route: &str) -> Run {
    granted_scope(core, who, scope_id, "edit", route);
    let mut port = MockExec::ready();
    port.send_accept = true;
    let view = core
        .execution_submit_run(
            who,
            NOW,
            &submit_req(scope_id, &format!("sub-{scope_id}")),
            &mut port,
        )
        .unwrap();
    assert_eq!(view.run.state, RUN_ACCEPTED);
    view.run
}

fn set_parent(core: &mut Core, child: &str, parent: &str) {
    // Trusted seam for #71/#74; public actions never accept parentRunId.
    core.execution_link_run_origin(child, parent, None).unwrap();
}

fn temp_dispatch_db(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "work-dispatch-{}-{}-{}.sqlite",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

fn unknown_with_read(core: &mut Core) -> (DispatchCaller, Run) {
    let c = caller();
    granted_scope(core, &c, "s1", "edit", "route-1");
    let run = submit_lost(core, &c, "s1", "sub-1");
    core.execution_register_read_grant("rg1", "srcA", "acct", "prof", EXP)
        .unwrap();
    (c, run)
}

fn reconcile_req(id: &str, expected: i64, run_id: &str) -> ReconcileRun {
    ReconcileRun {
        request_id: id.into(),
        expected_revision: expected,
        run_id: run_id.into(),
    }
}

fn setup_accepted_with_approval(core: &mut Core, c: &DispatchCaller) -> (Run, RunApproval) {
    let run = accepted_setup(core, c, "s1", "route-1");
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
                expires_at: EXP.into(),
            },
        )
        .unwrap();
    (run, approval)
}

fn tool_return_runs(core: &mut Core, who: &DispatchCaller) -> (Run, Run) {
    let t1 = accepted_setup(core, who, "s1", "route-1");
    core.execution_record_waiting_call("call-1", &t1.id, "route-1", 1)
        .unwrap();
    granted_scope(core, who, "s2", "review", "route-2");
    let t2 = submit_lost(core, who, "s2", "sub-2");
    core.execution_observe_receipt(NOW, &obs_at(&t2, "route-2", "review-done", KIND_SUCCEEDED))
        .unwrap();
    set_parent(core, &t2.id, &t1.id);
    core.execution_set_target_version(&t2.id, "C").unwrap();
    (t1, t2)
}

fn grant_disclose(
    core: &mut Core,
    who: &DispatchCaller,
    scope_id: &str,
    route: &str,
    review_run_id: &str,
    version: &str,
) -> ExecutionGrant {
    freeze(
        core,
        who,
        &scope_for(who, scope_id, "disclose", route, review_run_id, version),
    );
    request_approval(core, who, scope_id);
    decide_allow(core, who, scope_id)
}

fn tool_return_context(core: &mut Core, who: &DispatchCaller) -> (Run, Run) {
    let (t1, t2) = tool_return_runs(core, who);
    grant_disclose(core, who, "sd", "route-1", &t2.id, "C");
    (t1, t2)
}

fn return_req(t1: &Run, t2: &Run, id: &str) -> ReturnToolResult {
    ReturnToolResult {
        request_id: id.into(),
        expected_revision: t1.revision,
        run_id: t1.id.clone(),
        call_id: "call-1".into(),
        review_run_id: t2.id.clone(),
        delivery_id: "delivery-1".into(),
        version: "C".into(),
    }
}

fn tool_return_setup(
    core: &mut Core,
    who: &DispatchCaller,
    return_ack: Option<ReturnAck>,
) -> (Run, Run, ToolReturn) {
    let (t1, t2) = tool_return_context(core, who);
    let mut port = MockExec::ready();
    port.return_ack = return_ack;
    let view = core
        .execution_return_tool_result(who, NOW, &return_req(&t1, &t2, "ret-1"), &mut port)
        .unwrap();
    (t1, t2, view.tool_return)
}

fn return_proof(t1: &Run, t2: &Run) -> ReturnProof {
    ReturnProof {
        source_id: "srcA".into(),
        account_id: "acct".into(),
        profile_id: "prof".into(),
        route_id: "route-1".into(),
        generation: 1,
        run_id: t1.id.clone(),
        call_id: "call-1".into(),
        review_run_id: t2.id.clone(),
        delivery_id: "delivery-1".into(),
        version: "C".into(),
    }
}
