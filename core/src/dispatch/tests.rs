//! Synthetic tests for the dispatch domain (#70). Ports are pure mocks and
//! every timestamp/data value is fixed — no real account, model or subprocess
//! is involved.
use super::store;
use super::*;
use crate::Core;
use handoff::api::code;
use handoff::api::execution::*;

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
        self.start_calls += 1;
        match self.start_zero.clone() {
            Some(reason) => StartAck::ZeroSend(reason),
            None => StartAck::Started,
        }
    }

    fn send(&mut self, _lease: &Lease, request: &SendRequest) -> SendAck {
        self.send_calls += 1;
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
    }

    fn answer_approval(&mut self, request: &ApprovalAnswerRequest) -> AnswerAck {
        self.answer_calls += 1;
        self.answered.push(request.clone());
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

#[test]
fn single_writer_route_action_and_terminal_release() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    granted_scope(&mut core, &c, "s1", "edit", "route-1");
    let run1 = submit_lost(&mut core, &c, "s1", "sub-1");

    // Same logical action on another route is blocked while unknown.
    granted_scope(&mut core, &c, "s2", "edit", "route-2");
    let mut port = MockExec::ready();
    assert_eq!(
        core.execution_submit_run(&c, NOW, &submit_req("s2", "sub-2"), &mut port)
            .unwrap_err()
            .code,
        code::WRITE_LOCK_HELD
    );
    assert_eq!(port.external_calls(), 0);
    let g2 = store::grant_for_scope(&core.db, "s2", 1).unwrap().unwrap();
    assert!(g2.spent_by.is_none());

    // Same route with another logical action is blocked by route ownership.
    granted_scope(&mut core, &c, "s3", "review", "route-1");
    let mut port = MockExec::ready();
    assert_eq!(
        core.execution_submit_run(&c, NOW, &submit_req("s3", "sub-3"), &mut port)
            .unwrap_err()
            .code,
        code::WRITE_LOCK_HELD
    );
    assert_eq!(port.external_calls(), 0);

    // A different action on a different route may proceed concurrently.
    granted_scope(&mut core, &c, "s4", "review", "route-3");
    let run4 = submit_lost(&mut core, &c, "s4", "sub-4");
    assert_eq!(run4.state, RUN_UNKNOWN);

    // Terminal receipt without pending approval releases only that writer.
    assert!(
        core.execution_observe_receipt(NOW, &obs_for(&run1, "end-1", KIND_SUCCEEDED))
            .unwrap()
            .recorded
    );
    let released = store::run(&core.db, &run1.id).unwrap().unwrap();
    assert!(!released.writer_held);
    let still = store::run(&core.db, &run4.id).unwrap().unwrap();
    assert!(still.writer_held);
    // s2 (edit/route-2) is now free; s4 still holds review/route-2 only.
    let mut port = MockExec::ready();
    let ok = core
        .execution_submit_run(&c, NOW, &submit_req("s2", "sub-2-retry"), &mut port)
        .unwrap();
    assert_eq!(ok.run.state, RUN_UNKNOWN);
    assert_eq!(port.send_calls, 1);
}

#[test]
fn not_sent_acquire_failure_spends_grant_and_never_resends() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let grant = granted_scope(&mut core, &c, "s1", "edit", "route-1");
    let mut port = MockExec::ready();
    port.acquire_ok = false;
    let view = core
        .execution_submit_run(&c, NOW, &submit_req("s1", "sub-1"), &mut port)
        .unwrap();
    assert_eq!(view.run.state, RUN_NOT_SENT);
    assert_eq!(view.run.revision, 2);
    assert_eq!(port.acquire_calls, 1);
    assert_eq!(port.start_calls, 0);
    assert_eq!(port.send_calls, 0);
    assert_eq!(port.release_calls, 0);
    let spent = store::grant(&core.db, &grant.id).unwrap().unwrap();
    assert_eq!(spent.spent_by.as_deref(), Some(view.run.id.as_str()));
    let receipts = core.execution_receipts(&view.run.id).unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].kind, KIND_NOT_SENT);
    assert_eq!(receipts[0].evidence_id, "acquire-failed");
    let row = store::run(&core.db, &view.run.id).unwrap().unwrap();
    assert!(!row.writer_held);

    // Reopen-like replay of the same request stays not_sent and never calls.
    let mut replay_port = MockExec::ready();
    let replay = core
        .execution_submit_run(&c, NOW, &submit_req("s1", "sub-1"), &mut replay_port)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.run.state, RUN_NOT_SENT);
    assert_eq!(replay_port.external_calls(), 0);

    // A new requestId reusing the spent grant is rejected without any send.
    let mut spent_port = MockExec::ready();
    let err = core
        .execution_submit_run(&c, NOW, &submit_req("s1", "sub-2"), &mut spent_port)
        .unwrap_err();
    assert_eq!(err.code, code::AUTHORIZATION_SPENT);
    assert_eq!(spent_port.external_calls(), 0);
    assert_eq!(core.execution_receipts(&view.run.id).unwrap().len(), 1);

    // A fresh approval and request on the freed writer sends once.
    let g2 = granted_scope(&mut core, &c, "s2", "edit", "route-1");
    let mut fresh = MockExec::ready();
    let second = core
        .execution_submit_run(&c, NOW, &submit_req("s2", "sub-3"), &mut fresh)
        .unwrap();
    assert_eq!(second.run.state, RUN_UNKNOWN);
    assert_eq!(fresh.send_calls, 1);
    assert_eq!(
        store::grant(&core.db, &g2.id).unwrap().unwrap().spent_by,
        Some(second.run.id.clone())
    );
}

#[test]
fn not_sent_start_or_send_zero_send_and_contradiction() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    granted_scope(&mut core, &c, "s1", "edit", "route-1");
    let mut port = MockExec::ready();
    port.start_zero = Some("proven-before-start".into());
    let view = core
        .execution_submit_run(&c, NOW, &submit_req("s1", "sub-1"), &mut port)
        .unwrap();
    assert_eq!(view.run.state, RUN_NOT_SENT);
    assert_eq!(port.acquire_calls, 1);
    assert_eq!(port.start_calls, 1);
    assert_eq!(port.send_calls, 0);
    assert_eq!(port.release_calls, 1);
    let receipts = core.execution_receipts(&view.run.id).unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].kind, KIND_NOT_SENT);
    assert_eq!(receipts[0].evidence_id, "proven-before-start");
    assert!(
        !store::run(&core.db, &view.run.id)
            .unwrap()
            .unwrap()
            .writer_held
    );

    // A later acceptance observation cannot overwrite not_sent.
    let outcome = core
        .execution_observe_receipt(NOW, &obs_for(&view.run, "late-ack", KIND_ACCEPTED))
        .unwrap();
    assert!(!outcome.recorded);
    assert_eq!(
        store::run(&core.db, &view.run.id).unwrap().unwrap().state,
        RUN_NOT_SENT
    );
    assert_eq!(core.execution_receipts(&view.run.id).unwrap().len(), 1);

    // ZeroSend obtained from the send step is also final.
    granted_scope(&mut core, &c, "s2", "edit", "route-2");
    let mut port2 = MockExec::ready();
    port2.send_ack = Some(SendAck::ZeroSend("send-refused".into()));
    let view2 = core
        .execution_submit_run(&c, NOW, &submit_req("s2", "sub-2"), &mut port2)
        .unwrap();
    assert_eq!(view2.run.state, RUN_NOT_SENT);
    assert_eq!(port2.start_calls, 1);
    assert_eq!(port2.send_calls, 1);
    let outcomes = core.execution_events().unwrap();
    assert!(outcomes
        .iter()
        .any(|e| matches!(e, ExecutionEvent::RunChanged(r) if r.run_id == view2.run.id && r.state == RUN_NOT_SENT)));
}

#[test]
fn receipt_validation_dedup_and_transitions() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    granted_scope(&mut core, &c, "s1", "edit", "route-1");
    let run = submit_lost(&mut core, &c, "s1", "sub-1");
    let mismatches = [
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.account_id = "other".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.profile_id = "other".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.route_id = "route-x".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.generation = 2;
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.target_version = "B".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.event_id = " ".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.evidence_id = " ".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.native_object_id = "".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.observed_at = "now".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", "mystery");
            o.kind = "mystery".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.run_revision = Some(0);
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.run_revision = Some(99);
            o
        },
        obs_for(
            &Run {
                id: "missing".into(),
                ..run.clone()
            },
            "e1",
            KIND_ACCEPTED,
        ),
    ];
    for bad in &mismatches {
        let outcome = core.execution_observe_receipt(NOW, bad).unwrap();
        assert!(!outcome.recorded, "必须隔离错配回执：{bad:?}");
    }
    assert!(core.execution_receipts(&run.id).unwrap().is_empty());
    assert_eq!(
        store::run(&core.db, &run.id).unwrap().unwrap().state,
        RUN_UNKNOWN
    );

    // Valid acceptance moves unknown -> accepted and records one receipt.
    let outcome = core
        .execution_observe_receipt(NOW, &obs_for(&run, "e1", KIND_ACCEPTED))
        .unwrap();
    assert!(outcome.recorded);
    assert_eq!(outcome.run.as_ref().unwrap().state, RUN_ACCEPTED);
    assert_eq!(outcome.run.as_ref().unwrap().revision, 2);
    assert_eq!(outcome.receipt.as_ref().unwrap().run_revision, 2);

    // Accepted cannot be accepted twice even under a new event id.
    let duplicate_accept = core
        .execution_observe_receipt(NOW, &obs_for(&run, "e2", KIND_ACCEPTED))
        .unwrap();
    assert!(!duplicate_accept.recorded);
    assert_eq!(core.execution_receipts(&run.id).unwrap().len(), 1);

    // Progress keeps accepted state, increments revision and records receipt.
    let progress_event = "progress-1";
    let progress = core
        .execution_observe_receipt(NOW, &obs_for(&run, progress_event, KIND_PROGRESS))
        .unwrap();
    assert!(progress.recorded);
    assert_eq!(progress.run.as_ref().unwrap().state, RUN_ACCEPTED);
    assert_eq!(progress.run.as_ref().unwrap().revision, 3);
    let receipts = core.execution_receipts(&run.id).unwrap();
    assert_eq!(receipts.len(), 2);
    assert_eq!(receipts[1].kind, KIND_PROGRESS);
    assert_eq!(receipts[1].run_revision, 3);

    // Same event id + same content is ignored; same event id different
    // content or another run is isolated.
    assert!(
        !core
            .execution_observe_receipt(NOW, &obs_for(&run, progress_event, KIND_PROGRESS))
            .unwrap()
            .recorded
    );
    let duplicate = core
        .execution_observe_receipt(NOW, &obs_for(&run, progress_event, KIND_PROGRESS))
        .unwrap();
    assert!(duplicate
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("忽略重复"));
    let mut conflicting = obs_for(&run, progress_event, KIND_PROGRESS);
    conflicting.evidence_id = "other-evidence".into();
    assert!(
        !core
            .execution_observe_receipt(NOW, &conflicting)
            .unwrap()
            .recorded
    );
    // Same event/evidence/kind but a different observedAt is a content
    // conflict (isolated), not an ignored duplicate.
    let mut other_time = obs_for(&run, progress_event, KIND_PROGRESS);
    other_time.observed_at = "2026-12-25T00:00:01Z".into();
    let conflict_time = core.execution_observe_receipt(NOW, &other_time).unwrap();
    assert!(!conflict_time.recorded);
    assert!(conflict_time
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("冲突隔离"));
    // Different nativeRunId is also a content conflict.
    let mut other_native = obs_for(&run, progress_event, KIND_PROGRESS);
    other_native.native_run_id = Some("native-run-other".into());
    let conflict_native = core.execution_observe_receipt(NOW, &other_native).unwrap();
    assert!(!conflict_native.recorded);
    assert!(conflict_native
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("冲突隔离"));
    assert_eq!(core.execution_receipts(&run.id).unwrap().len(), 2);

    // Old revision receipt cannot move the newer state.
    let mut old_rev = obs_for(&run, "e3", KIND_SUCCEEDED);
    old_rev.run_revision = Some(2);
    assert!(
        !core
            .execution_observe_receipt(NOW, &old_rev)
            .unwrap()
            .recorded
    );
    assert_eq!(
        store::run(&core.db, &run.id).unwrap().unwrap().state,
        RUN_ACCEPTED
    );
    // A matching terminal receipt succeeds and seals the run.
    let mut terminal = obs_for(&run, "e3", KIND_SUCCEEDED);
    terminal.run_revision = Some(3);
    let done = core.execution_observe_receipt(NOW, &terminal).unwrap();
    assert!(done.recorded);
    assert_eq!(done.run.as_ref().unwrap().state, RUN_SUCCEEDED);
    assert_eq!(done.run.as_ref().unwrap().revision, 4);
    assert!(!store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
    for (event, kind) in [("late-1", KIND_PROGRESS), ("late-2", KIND_FAILED)] {
        assert!(
            !core
                .execution_observe_receipt(NOW, &obs_for(&run, event, kind))
                .unwrap()
                .recorded
        );
    }
    assert_eq!(
        store::run(&core.db, &run.id).unwrap().unwrap().state,
        RUN_SUCCEEDED
    );
    assert_eq!(core.execution_receipts(&run.id).unwrap().len(), 3);

    // Direct reliable terminal from unknown and not_sent from unknown.
    granted_scope(&mut core, &c, "s2", "edit", "route-2");
    let run2 = submit_lost(&mut core, &c, "s2", "sub-2");
    let direct = core
        .execution_observe_receipt(NOW, &obs_at(&run2, "route-2", "term-1", KIND_INTERRUPTED))
        .unwrap();
    assert!(direct.recorded);
    assert_eq!(direct.run.as_ref().unwrap().state, RUN_INTERRUPTED);
    assert!(!store::run(&core.db, &run2.id).unwrap().unwrap().writer_held);

    granted_scope(&mut core, &c, "s3", "edit", "route-3");
    let run3 = submit_lost(&mut core, &c, "s3", "sub-3");
    let zero = core
        .execution_observe_receipt(NOW, &obs_at(&run3, "route-3", "proof-1", KIND_NOT_SENT))
        .unwrap();
    assert!(zero.recorded);
    assert_eq!(zero.run.as_ref().unwrap().state, RUN_NOT_SENT);
    assert!(!store::run(&core.db, &run3.id).unwrap().unwrap().writer_held);
    assert!(
        !core
            .execution_observe_receipt(NOW, &obs_at(&run3, "route-3", "late-ack", KIND_ACCEPTED),)
            .unwrap()
            .recorded
    );
}

#[test]
fn pending_approval_fences_writer_release_until_resolved() {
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
                expires_at: EXP.into(),
            },
        )
        .unwrap();
    assert_eq!(approval.state, APPROVAL_PENDING);

    // Terminal receipt arrives while an approval is still pending.
    let terminal = core
        .execution_observe_receipt(NOW, &obs_for(&run, "end-1", KIND_FAILED))
        .unwrap();
    assert!(terminal.recorded);
    assert_eq!(terminal.run.as_ref().unwrap().state, RUN_FAILED);
    assert!(store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
    granted_scope(&mut core, &c, "s2", "edit", "route-1");
    let mut port = MockExec::ready();
    assert_eq!(
        core.execution_submit_run(&c, NOW, &submit_req("s2", "sub-2"), &mut port)
            .unwrap_err()
            .code,
        code::WRITE_LOCK_HELD
    );
    assert_eq!(port.external_calls(), 0);

    // External resolution of the approval releases the fenced writer.
    let resolved = core
        .execution_resolve_approval_externally(NOW, &approval.id, DECISION_ALLOW)
        .unwrap();
    assert_eq!(resolved.state, APPROVAL_RESOLVED);
    assert!(!store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
    let mut port2 = MockExec::ready();
    let next = core
        .execution_submit_run(&c, NOW, &submit_req("s2", "sub-2b"), &mut port2)
        .unwrap();
    assert_eq!(next.run.state, RUN_UNKNOWN);
    assert_eq!(port2.send_calls, 1);
}

#[test]
fn reconcile_run_at_most_once_per_q_and_replay() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    granted_scope(&mut core, &c, "s1", "edit", "route-1");
    let run = submit_lost(&mut core, &c, "s1", "sub-1");
    core.execution_register_read_grant("rg1", "srcA", "acct", "prof", EXP)
        .unwrap();
    let q = |id: &str, expected: i64| ReconcileRun {
        request_id: id.into(),
        expected_revision: expected,
        run_id: run.id.clone(),
    };

    // Q1: adapter returns another run's receipt -> still unknown, query = 1.
    let mut rec = MockRec {
        capable: true,
        lookup_result: Some(obs_for(
            &Run {
                id: "other-run".into(),
                ..run.clone()
            },
            "e1",
            KIND_ACCEPTED,
        )),
        ..Default::default()
    };
    let first = core
        .execution_reconcile_run(&c, NOW, &q("Q1", 1), &mut rec)
        .unwrap();
    assert!(first.queried);
    assert!(!first.replayed);
    assert_eq!(first.run.state, RUN_UNKNOWN);
    assert_eq!(rec.lookup_calls, 1);
    assert!(core.execution_receipts(&run.id).unwrap().is_empty());
    // Replaying Q1 only rereads locally.
    let replay = core
        .execution_reconcile_run(&c, NOW, &q("Q1", 1), &mut rec)
        .unwrap();
    assert!(!replay.queried);
    assert!(replay.replayed);
    assert_eq!(replay.run.state, RUN_UNKNOWN);
    assert_eq!(rec.lookup_calls, 1);
    // Q2 gets the matching acceptance -> accepted, query = 2.
    rec.lookup_result = Some(obs_for(&run, "accept-1", KIND_ACCEPTED));
    let second = core
        .execution_reconcile_run(&c, NOW, &q("Q2", 1), &mut rec)
        .unwrap();
    assert!(second.queried);
    assert_eq!(second.run.state, RUN_ACCEPTED);
    assert_eq!(second.run.revision, 2);
    assert_eq!(rec.lookup_calls, 2);
    assert_eq!(core.execution_receipts(&run.id).unwrap().len(), 1);
    // Replaying Q2 with the original expectedRevision stays a replay.
    let replay2 = core
        .execution_reconcile_run(&c, NOW, &q("Q2", 1), &mut rec)
        .unwrap();
    assert!(replay2.replayed);
    assert!(!replay2.queried);
    assert_eq!(replay2.run.state, RUN_ACCEPTED);
    assert_eq!(rec.lookup_calls, 2);
    // Accepted runs are never queried again, even with a new Q.
    let accepted_q = core
        .execution_reconcile_run(&c, NOW, &q("Q3", 2), &mut rec)
        .unwrap();
    assert!(!accepted_q.queried);
    assert_eq!(accepted_q.run.state, RUN_ACCEPTED);
    assert_eq!(rec.lookup_calls, 2);
    // Reconcile never touches the sender or releases the writer.
    assert!(store::run(&core.db, &run.id).unwrap().unwrap().writer_held);

    // Different params under a used id conflict; used Q cannot become submit.
    let mut port = MockExec::ready();
    assert_eq!(
        core.execution_reconcile_run(&c, NOW, &q("Q1", 9), &mut rec)
            .unwrap_err()
            .code,
        code::REQUEST_MISMATCH
    );
    assert_eq!(rec.lookup_calls, 2);
    assert_eq!(
        core.execution_submit_run(&c, NOW, &submit_req("s1", "Q1"), &mut port)
            .unwrap_err()
            .code,
        code::REQUEST_MISMATCH
    );
    assert_eq!(port.external_calls(), 0);

    // Capability missing: zero lookup, no registration consumed.
    granted_scope(&mut core, &c, "s2", "review", "route-2");
    let run2 = submit_lost(&mut core, &c, "s2", "sub-2");
    let mut no_path = MockRec {
        capable: false,
        ..Default::default()
    };
    let view = core
        .execution_reconcile_run(
            &c,
            NOW,
            &ReconcileRun {
                request_id: "Q-nopath".into(),
                expected_revision: 1,
                run_id: run2.id.clone(),
            },
            &mut no_path,
        )
        .unwrap();
    assert!(!view.queried);
    assert_eq!(no_path.lookup_calls, 0);
    assert_eq!(view.run.state, RUN_UNKNOWN);

    // A crashed-in-flight registration stays pending: no second lookup.
    store::request_insert(
        &core.db,
        &store::RequestRow {
            request_id: "Q-pending".into(),
            action: "ReconcileRun".into(),
            source_id: "srcA".into(),
            actor_id: "user".into(),
            account_id: "acct".into(),
            profile_id: "prof".into(),
            params: format!("{{\"expectedRevision\":1,\"runId\":\"{}\"}}", run2.id),
            outcome: "pending".into(),
        },
    )
    .unwrap();
    let mut rec2 = MockRec {
        capable: true,
        ..Default::default()
    };
    assert_eq!(
        core.execution_reconcile_run(
            &c,
            NOW,
            &ReconcileRun {
                request_id: "Q-another".into(),
                expected_revision: 1,
                run_id: run2.id.clone(),
            },
            &mut rec2,
        )
        .unwrap_err()
        .code,
        code::OUTCOME_UNCERTAIN
    );
    assert_eq!(rec2.lookup_calls, 0);
    // Replaying the pending id itself also stays uncertain.
    assert_eq!(
        core.execution_reconcile_run(
            &c,
            NOW,
            &ReconcileRun {
                request_id: "Q-pending".into(),
                expected_revision: 1,
                run_id: run2.id.clone(),
            },
            &mut rec2,
        )
        .unwrap_err()
        .code,
        code::OUTCOME_UNCERTAIN
    );
    assert_eq!(rec2.lookup_calls, 0);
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

#[test]
fn reconcile_run_authorization_checks_zero_query() {
    // Missing external_read permission.
    {
        let mut core = Core::memory().unwrap();
        let (_, run) = unknown_with_read(&mut core);
        let no_ext = DispatchCaller::new("srcA", "user", "acct", "prof", &["read"]);
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&no_ext, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // Missing read permission and invisible actor.
    {
        let mut core = Core::memory().unwrap();
        let (_, run) = unknown_with_read(&mut core);
        let no_read = DispatchCaller::new("srcA", "user", "acct", "prof", &["external_read"]);
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&no_read, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
        let other =
            DispatchCaller::new("srcA", "other", "acct", "prof", &["read", "external_read"]);
        assert_eq!(
            core.execution_reconcile_run(&other, NOW, &reconcile_req("Q2", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // No read grant registered at all.
    {
        let mut core = Core::memory().unwrap();
        let c = caller();
        granted_scope(&mut core, &c, "s1", "edit", "route-1");
        let run = submit_lost(&mut core, &c, "s1", "sub-1");
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&c, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // Revoked read grant.
    {
        let mut core = Core::memory().unwrap();
        let (c, run) = unknown_with_read(&mut core);
        core.execution_revoke_read_grant("rg1").unwrap();
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&c, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::AUTHORIZATION_WITHDRAWN
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // Expired read grant at the exact deadline.
    {
        let mut core = Core::memory().unwrap();
        let (c, run) = unknown_with_read(&mut core);
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&c, EXP, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::AUTHORIZATION_EXPIRED
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // Revoked execution grant blocks new reconciliation.
    {
        let mut core = Core::memory().unwrap();
        let (c, run) = unknown_with_read(&mut core);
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
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&c, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::AUTHORIZATION_WITHDRAWN
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // Target version or connection generation drift.
    {
        let mut core = Core::memory().unwrap();
        let (c, run) = unknown_with_read(&mut core);
        core.execution_set_target_version(TARGET, "D").unwrap();
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&c, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::REVISION_MISMATCH
        );
        core.execution_set_target_version(TARGET, "C").unwrap();
        core.execution_advance_route_generation("route-1").unwrap();
        assert_eq!(
            core.execution_reconcile_run(&c, NOW, &reconcile_req("Q2", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::REVISION_MISMATCH
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // Stale expectedRevision for a new Q; malformed clock.
    {
        let mut core = Core::memory().unwrap();
        let (c, run) = unknown_with_read(&mut core);
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&c, NOW, &reconcile_req("Q1", 7, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::REVISION_MISMATCH
        );
        assert_eq!(
            core.execution_reconcile_run(&c, "bad", &reconcile_req("Q2", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::INVALID
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // Permission before cache: after Q succeeds, withdrawing read rights makes
    // the same Q replay fail instead of returning the old accepted result.
    {
        let mut core = Core::memory().unwrap();
        let (c, run) = unknown_with_read(&mut core);
        let mut rec = MockRec {
            capable: true,
            lookup_result: Some(obs_for(&run, "accept-1", KIND_ACCEPTED)),
            ..Default::default()
        };
        let first = core
            .execution_reconcile_run(&c, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
            .unwrap();
        assert_eq!(first.run.state, RUN_ACCEPTED);
        assert_eq!(rec.lookup_calls, 1);
        core.execution_revoke_read_grant("rg1").unwrap();
        assert_eq!(
            core.execution_reconcile_run(&c, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::AUTHORIZATION_WITHDRAWN
        );
        assert_eq!(rec.lookup_calls, 1);
        assert_eq!(
            store::run(&core.db, &run.id).unwrap().unwrap().state,
            RUN_ACCEPTED
        );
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
fn stop_run_targeted_once_and_rejections() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let run = accepted_setup(&mut core, &c, "s1", "route-1");
    let mut port = MockExec::ready();
    port.stop_ack = Some(StopAck::Confirmed {
        effects_ref: Some("effects-1".into()),
    });
    let req = StopRun {
        request_id: "stop-1".into(),
        expected_revision: run.revision,
        run_id: run.id.clone(),
    };
    let view = core.execution_stop_run(&c, NOW, &req, &mut port).unwrap();
    assert_eq!(view.stop.state, "confirmed");
    assert_eq!(view.stop.revision, 2);
    assert_eq!(view.stop.effects_ref.as_deref(), Some("effects-1"));
    assert_eq!(port.stop_calls, 1);
    assert_eq!(port.stops[0].route_id, "route-1");
    assert_eq!(port.stops[0].generation, 1);
    // Stop never changes the run state or releases the writer.
    let stored = store::run(&core.db, &run.id).unwrap().unwrap();
    assert_eq!(stored.state, RUN_ACCEPTED);
    assert_eq!(stored.revision, run.revision);
    assert!(stored.writer_held);
    // Replay same request no new send; new request blocked.
    let mut port2 = MockExec::ready();
    let replay = core.execution_stop_run(&c, NOW, &req, &mut port2).unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.stop.state, "confirmed");
    assert_eq!(port2.stop_calls, 0);
    let err = core
        .execution_stop_run(
            &c,
            NOW,
            &StopRun {
                request_id: "stop-2".into(),
                expected_revision: run.revision,
                run_id: run.id.clone(),
            },
            &mut port2,
        )
        .unwrap_err();
    assert_eq!(err.code, code::TARGET_MISMATCH);
    assert_eq!(port2.stop_calls, 0);

    // Unknown and rejected stop acknowledgements are recorded and final.
    let mut core2 = Core::memory().unwrap();
    let r2 = accepted_setup(&mut core2, &c, "s1", "route-1");
    let mut p2 = MockExec::ready();
    p2.stop_ack = Some(StopAck::Unknown);
    let unknown = core2
        .execution_stop_run(
            &c,
            NOW,
            &StopRun {
                request_id: "su".into(),
                expected_revision: r2.revision,
                run_id: r2.id.clone(),
            },
            &mut p2,
        )
        .unwrap();
    assert_eq!(unknown.stop.state, "unknown");
    let mut p3 = MockExec::ready();
    assert_eq!(
        core2
            .execution_stop_run(
                &c,
                NOW,
                &StopRun {
                    request_id: "su2".into(),
                    expected_revision: r2.revision,
                    run_id: r2.id.clone(),
                },
                &mut p3,
            )
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(p3.stop_calls, 0);

    // Unknown run, terminal run, old generation and missing permission all
    // zero-send and write nothing.
    let mut core3 = Core::memory().unwrap();
    granted_scope(&mut core3, &c, "s1", "edit", "route-1");
    let r3 = submit_lost(&mut core3, &c, "s1", "sub-3");
    let mut p4 = MockExec::ready();
    assert_eq!(
        core3
            .execution_stop_run(
                &c,
                NOW,
                &StopRun {
                    request_id: "s-unknown".into(),
                    expected_revision: r3.revision,
                    run_id: r3.id.clone(),
                },
                &mut p4,
            )
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(p4.stop_calls, 0);

    let mut core4 = Core::memory().unwrap();
    let r4 = accepted_setup(&mut core4, &c, "s1", "route-1");
    let no_exec = DispatchCaller::new("srcA", "user", "acct", "prof", &["read"]);
    let mut p5 = MockExec::ready();
    assert_eq!(
        core4
            .execution_stop_run(
                &no_exec,
                NOW,
                &StopRun {
                    request_id: "s-noexec".into(),
                    expected_revision: r4.revision,
                    run_id: r4.id.clone(),
                },
                &mut p5,
            )
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    core4.execution_advance_route_generation("route-1").unwrap();
    assert_eq!(
        core4
            .execution_stop_run(
                &c,
                NOW,
                &StopRun {
                    request_id: "s-oldgen".into(),
                    expected_revision: r4.revision,
                    run_id: r4.id.clone(),
                },
                &mut p5,
            )
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(p5.stop_calls, 0);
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
fn reconcile_tool_return_dedicated_path_and_proof() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let (t1, t2, ret) = tool_return_setup(&mut core, &c, None);
    core.execution_register_read_grant("rg1", "srcA", "acct", "prof", EXP)
        .unwrap();
    let req = |id: &str, expected: i64| ReconcileToolReturn {
        request_id: id.into(),
        return_id: ret.id.clone(),
        expected_revision: expected,
    };
    let good = return_proof(&t1, &t2);
    let mut rec = MockRec {
        return_capable: true,
        return_proof: None,
        ..Default::default()
    };
    let first = core
        .execution_reconcile_tool_return(&c, NOW, &req("Q1", 1), &mut rec)
        .unwrap();
    assert!(first.queried);
    assert_eq!(first.tool_return.state, "unknown");
    assert_eq!(rec.return_calls, 1);
    let replay = core
        .execution_reconcile_tool_return(&c, NOW, &req("Q1", 1), &mut rec)
        .unwrap();
    assert!(replay.replayed);
    assert!(!replay.queried);
    assert_eq!(rec.return_calls, 1);

    // Every single-field mismatch keeps unknown and never edits the Run.
    let mut bad_proofs = Vec::new();
    for mutate in 0..10 {
        let mut p = good.clone();
        match mutate {
            0 => p.source_id = "srcB".into(),
            1 => p.account_id = "other".into(),
            2 => p.profile_id = "other".into(),
            3 => p.route_id = "route-9".into(),
            4 => p.generation = 2,
            5 => p.run_id = "other-run".into(),
            6 => p.call_id = "call-other".into(),
            7 => p.review_run_id = "run-other".into(),
            8 => p.delivery_id = "delivery-other".into(),
            _ => p.version = "B".into(),
        }
        bad_proofs.push(p);
    }
    for (i, proof) in bad_proofs.into_iter().enumerate() {
        rec.return_proof = Some(proof);
        let qid = format!("Qbad-{i}");
        let view = core
            .execution_reconcile_tool_return(&c, NOW, &req(&qid, 1), &mut rec)
            .unwrap();
        assert_eq!(view.tool_return.state, "unknown");
        assert!(view.queried);
    }
    assert_eq!(rec.return_calls, 11);
    assert_eq!(
        store::run(&core.db, &t1.id).unwrap().unwrap().state,
        RUN_ACCEPTED
    );
    assert!(store::run(&core.db, &t1.id).unwrap().unwrap().writer_held);
    assert_eq!(
        store::run(&core.db, &t1.id).unwrap().unwrap().revision,
        t1.revision
    );

    // Matching proof moves unknown -> received once; replay/new Q do not query.
    rec.return_proof = Some(good);
    let done = core
        .execution_reconcile_tool_return(&c, NOW, &req("Qok", 1), &mut rec)
        .unwrap();
    assert!(done.queried);
    assert_eq!(done.tool_return.state, "received");
    assert_eq!(done.tool_return.revision, 2);
    assert_eq!(rec.return_calls, 12);
    let replay_ok = core
        .execution_reconcile_tool_return(&c, NOW, &req("Qok", 1), &mut rec)
        .unwrap();
    assert!(replay_ok.replayed);
    assert_eq!(replay_ok.tool_return.state, "received");
    assert_eq!(rec.return_calls, 12);
    let after = core
        .execution_reconcile_tool_return(&c, NOW, &req("Qafter", 2), &mut rec)
        .unwrap();
    assert!(!after.queried);
    assert_eq!(after.tool_return.state, "received");
    assert_eq!(rec.return_calls, 12);

    // Dedicated capability off, read rights missing/revoked/expired, wrong
    // generation, stale revision and pending Q all perform zero lookups.
    let mut core2 = Core::memory().unwrap();
    let (_t1b, t2b, retb) = tool_return_setup(&mut core2, &c, None);
    core2
        .execution_register_read_grant("rg1", "srcA", "acct", "prof", EXP)
        .unwrap();
    let reqb = |id: &str, expected: i64| ReconcileToolReturn {
        request_id: id.into(),
        return_id: retb.id.clone(),
        expected_revision: expected,
    };
    let mut recb = MockRec {
        return_capable: false,
        ..Default::default()
    };
    let no_path = core2
        .execution_reconcile_tool_return(&c, NOW, &reqb("Q1", 1), &mut recb)
        .unwrap();
    assert!(!no_path.queried);
    assert_eq!(recb.return_calls, 0);
    recb.return_capable = true;
    // Stale revision.
    assert_eq!(
        core2
            .execution_reconcile_tool_return(&c, NOW, &reqb("Q2", 9), &mut recb)
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
    // Wrong generation.
    core2.execution_advance_route_generation("route-1").unwrap();
    let stale_gen = core2
        .execution_reconcile_tool_return(&c, NOW, &reqb("Q3", 1), &mut recb)
        .unwrap();
    assert!(!stale_gen.queried);
    assert_eq!(recb.return_calls, 0);
    assert_eq!(stale_gen.tool_return.state, "unknown");
    let _ = t2b;
    // No external_read permission, missing read grant, revoked/expired.
    let no_ext = DispatchCaller::new("srcA", "user", "acct", "prof", &["read"]);
    assert_eq!(
        core2
            .execution_reconcile_tool_return(&no_ext, NOW, &reqb("Q4", 1), &mut recb)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    core2.execution_revoke_read_grant("rg1").unwrap();
    assert_eq!(
        core2
            .execution_reconcile_tool_return(&c, NOW, &reqb("Q5", 1), &mut recb)
            .unwrap_err()
            .code,
        code::AUTHORIZATION_WITHDRAWN
    );
    assert_eq!(recb.return_calls, 0);
}

#[test]
fn request_ledger_atomicity_and_no_partial_writes() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let g1 = granted_scope(&mut core, &c, "s1", "edit", "route-1");
    let run = submit_lost(&mut core, &c, "s1", "K1");
    // Reconcile cannot reuse a submit id and submit cannot reuse a reconcile id.
    core.execution_register_read_grant("rg1", "srcA", "acct", "prof", EXP)
        .unwrap();
    let mut rec = MockRec {
        capable: true,
        ..Default::default()
    };
    assert_eq!(
        core.execution_reconcile_run(&c, NOW, &reconcile_req("K1", 1, &run.id), &mut rec)
            .unwrap_err()
            .code,
        code::REQUEST_MISMATCH
    );
    assert_eq!(rec.lookup_calls, 0);
    core.execution_reconcile_run(&c, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
        .unwrap();
    assert_eq!(rec.lookup_calls, 1);
    granted_scope(&mut core, &c, "s2", "edit", "route-2");
    let mut port = MockExec::ready();
    assert_eq!(
        core.execution_submit_run(&c, NOW, &submit_req("s2", "Q1"), &mut port)
            .unwrap_err()
            .code,
        code::REQUEST_MISMATCH
    );
    assert_eq!(port.external_calls(), 0);

    // Busy rejection leaves grant unspent, request absent, run/event unchanged.
    granted_scope(&mut core, &c, "s3", "edit", "route-1");
    let events_before = core.execution_events().unwrap().len();
    let mut port2 = MockExec::ready();
    assert_eq!(
        core.execution_submit_run(&c, NOW, &submit_req("s3", "Kbusy"), &mut port2)
            .unwrap_err()
            .code,
        code::WRITE_LOCK_HELD
    );
    assert_eq!(port2.external_calls(), 0);
    let g3 = store::grant_for_scope(&core.db, "s3", 1).unwrap().unwrap();
    assert!(g3.spent_by.is_none());
    assert!(store::request(&core.db, "Kbusy").unwrap().is_none());
    assert_eq!(core.execution_events().unwrap().len(), events_before);

    // Budget rejection is atomic: no grant spend, no request, no run.
    granted_scope(&mut core, &c, "s4", "edit", "route-4");
    core.execution_set_scope_limit("s4", 0).unwrap();
    let events_before_limit = core.execution_events().unwrap().len();
    let mut port3 = MockExec::ready();
    assert_eq!(
        core.execution_submit_run(&c, NOW, &submit_req("s4", "Klimit"), &mut port3)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    let g4 = store::grant_for_scope(&core.db, "s4", 1).unwrap().unwrap();
    assert!(g4.spent_by.is_none());
    assert!(store::request(&core.db, "Klimit").unwrap().is_none());
    assert_eq!(core.execution_events().unwrap().len(), events_before_limit);
    // Original spent grant remains bound to the original run.
    assert_eq!(
        store::grant(&core.db, &g1.id)
            .unwrap()
            .unwrap()
            .spent_by
            .as_deref(),
        Some(run.id.as_str())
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

#[test]
fn persistence_reopen_keeps_dedup_receipts_and_events() {
    let path = std::env::temp_dir().join(format!(
        "work-dispatch-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let request_id;
    let run_id;
    {
        let mut core = Core::open(&path).unwrap();
        let c = caller();
        granted_scope(&mut core, &c, "s1", "edit", "route-1");
        let run = submit_lost(&mut core, &c, "s1", "persist-K");
        request_id = "persist-K".to_string();
        run_id = run.id.clone();
        core.execution_register_read_grant("rg1", "srcA", "acct", "prof", EXP)
            .unwrap();
    }
    {
        let core = Core::open(&path).unwrap();
        let c = caller();
        // Replayed submit after reopen: zero external calls.
        let mut port = MockExec::ready();
        let replay = core
            .execution_submit_run(&c, NOW, &submit_req("s1", &request_id), &mut port)
            .unwrap();
        assert!(replay.replayed);
        assert_eq!(replay.run.state, RUN_UNKNOWN);
        assert_eq!(port.external_calls(), 0);
        // Reconcile after reopen works from persisted dedup/read grant.
        let mut rec = MockRec {
            capable: true,
            lookup_result: Some(obs_for(&replay.run, "accept-1", KIND_ACCEPTED)),
            ..Default::default()
        };
        let view = core
            .execution_reconcile_run(&c, NOW, &reconcile_req("persist-Q", 1, &run_id), &mut rec)
            .unwrap();
        assert_eq!(view.run.state, RUN_ACCEPTED);
        assert_eq!(core.execution_receipts(&run_id).unwrap().len(), 1);
        assert!(core
            .execution_events()
            .unwrap()
            .iter()
            .any(|e| matches!(e, ExecutionEvent::ReceiptRecorded(_))));
    }
    let _ = std::fs::remove_file(path);
}

#[test]
fn stop_run_rejects_manager_cross_subject_manager_still_reads_and_revokes() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let run = accepted_setup(&mut core, &c, "s1", "route-1");
    let mgr_exec = DispatchCaller::new(
        "srcA",
        "boss",
        "acct",
        "prof",
        &["read", "write", "execute", "approve", "disclose"],
    )
    .as_manager();
    let mut port = MockExec::ready();
    let err = core
        .execution_stop_run(
            &mgr_exec,
            NOW,
            &StopRun {
                request_id: "stop-boss".into(),
                expected_revision: run.revision,
                run_id: run.id.clone(),
            },
            &mut port,
        )
        .unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    assert_eq!(port.stop_calls, 0);
    assert!(store::stop_for_run(&core.db, &run.id).unwrap().is_none());
    assert!(store::request(&core.db, "stop-boss").unwrap().is_none());

    // The owner can still stop the run.
    let mut owner_port = MockExec::ready();
    let stopped = core
        .execution_stop_run(
            &c,
            NOW,
            &StopRun {
                request_id: "stop-owner".into(),
                expected_revision: run.revision,
                run_id: run.id.clone(),
            },
            &mut owner_port,
        )
        .unwrap();
    assert_eq!(stopped.stop.state, "confirmed");
    assert_eq!(owner_port.stop_calls, 1);

    // Manager keeps read and revoke scope within the same profile.
    let seen = core
        .execution_read_run(
            &manager(),
            &ReadRun {
                request_id: None,
                run_id: Some(run.id.clone()),
                message_id: None,
            },
        )
        .unwrap();
    assert_eq!(seen.runs.len(), 1);
    let grant = store::grant(&core.db, &run.grant_id).unwrap().unwrap();
    let revoked = core
        .execution_revoke_grant(
            &manager(),
            NOW,
            &RevokeExecutionGrant {
                request_id: "revoke-by-manager".into(),
                expected_revision: grant.revision,
                grant_id: grant.id,
            },
        )
        .unwrap();
    assert!(revoked.grant.revoked);
    assert_eq!(revoked.grant.spent_by.as_deref(), Some(run.id.as_str()));
}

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

#[derive(Clone, Copy)]
enum StartRace {
    RevokeGrant,
    ExpireGrantAndScope,
    AdvanceGeneration,
    ChangeTarget,
}

struct RaceExec {
    path: std::path::PathBuf,
    race: StartRace,
    on_start: bool,
    acquire_calls: usize,
    start_calls: usize,
    send_calls: usize,
    release_calls: usize,
    grant_id: Option<String>,
    scope_id: Option<String>,
}

impl RaceExec {
    fn new(path: &std::path::Path, race: StartRace, on_start: bool) -> Self {
        Self {
            path: path.to_path_buf(),
            race,
            on_start,
            acquire_calls: 0,
            start_calls: 0,
            send_calls: 0,
            release_calls: 0,
            grant_id: None,
            scope_id: None,
        }
    }

    fn mutate(&self) {
        let conn = rusqlite::Connection::open(&self.path).unwrap();
        match self.race {
            StartRace::RevokeGrant => {
                conn.execute(
                    "UPDATE dispatch_grant SET revoked=1 WHERE id=?",
                    [self.grant_id.as_deref().unwrap_or("")],
                )
                .unwrap();
            }
            StartRace::ExpireGrantAndScope => {
                conn.execute(
                    "UPDATE dispatch_grant SET expires_at_ms=0 WHERE id=?",
                    [self.grant_id.as_deref().unwrap_or("")],
                )
                .unwrap();
                conn.execute(
                    "UPDATE dispatch_scope SET expires_at_ms=0 WHERE id=?",
                    [self.scope_id.as_deref().unwrap_or("")],
                )
                .unwrap();
            }
            StartRace::AdvanceGeneration => {
                conn.execute(
                    "UPDATE dispatch_generation SET generation=generation+1 WHERE route_ref='route-1'",
                    [],
                )
                .unwrap();
            }
            StartRace::ChangeTarget => {
                conn.execute(
                    "INSERT INTO dispatch_target VALUES('WK-42','D') ON CONFLICT(target_id) DO UPDATE SET current_version='D'",
                    [],
                )
                .unwrap();
            }
        }
    }
}

impl ExecutionPort for RaceExec {
    fn acquire(&mut self, request: &AcquireRequest) -> Option<Lease> {
        self.acquire_calls += 1;
        self.grant_id = Some(request.grant_id.clone());
        self.scope_id = Some(request.scope_id.clone());
        if !self.on_start {
            self.mutate();
        }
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
        self.start_calls += 1;
        if self.on_start {
            self.mutate();
        }
        StartAck::Started
    }

    fn send(&mut self, _lease: &Lease, _request: &SendRequest) -> SendAck {
        self.send_calls += 1;
        SendAck::Unknown
    }

    fn release(&mut self, _lease: &Lease) {
        self.release_calls += 1;
    }

    fn answer_approval(&mut self, _request: &ApprovalAnswerRequest) -> AnswerAck {
        AnswerAck::Unknown
    }

    fn stop(&mut self, _request: &StopRequest) -> StopAck {
        StopAck::Unknown
    }

    fn return_result(&mut self, _request: &ToolReturnRequest) -> ReturnAck {
        ReturnAck::Unknown
    }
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

#[test]
fn start_race_loses_authority_keeps_unknown_and_never_sends() {
    for race in [
        StartRace::RevokeGrant,
        StartRace::ExpireGrantAndScope,
        StartRace::AdvanceGeneration,
        StartRace::ChangeTarget,
    ] {
        let path = temp_dispatch_db("start-race");
        {
            let mut core = Core::open(&path).unwrap();
            let c = caller();
            granted_scope(&mut core, &c, "s1", "edit", "route-1");
            let mut port = RaceExec::new(&path, race, true);
            let view = core
                .execution_submit_run(&c, NOW, &submit_req("s1", "sub-1"), &mut port)
                .unwrap();
            // Started may have produced an effect: stay unknown, hold writer,
            // never send and never reset to not_sent.
            assert_eq!(view.run.state, RUN_UNKNOWN);
            assert_eq!(view.run.revision, 1);
            assert_eq!(port.acquire_calls, 1);
            assert_eq!(port.start_calls, 1);
            assert_eq!(port.send_calls, 0);
            assert_eq!(port.release_calls, 1);
            let stored = store::run(&core.db, &view.run.id).unwrap().unwrap();
            assert!(stored.writer_held);
            let grant = store::grant_for_scope(&core.db, "s1", 1).unwrap().unwrap();
            assert_eq!(grant.spent_by.as_deref(), Some(view.run.id.as_str()));
            assert!(core.execution_receipts(&view.run.id).unwrap().is_empty());
            // Replay never resends or re-acquires. After an explicit revoke
            // the old result is withheld; other losses replay the unknown.
            let mut replay = MockExec::ready();
            let again = core.execution_submit_run(&c, NOW, &submit_req("s1", "sub-1"), &mut replay);
            if matches!(race, StartRace::RevokeGrant) {
                assert_eq!(again.unwrap_err().code, code::AUTHORIZATION_WITHDRAWN);
            } else {
                let again = again.unwrap();
                assert!(again.replayed);
                assert_eq!(again.run.state, RUN_UNKNOWN);
            }
            assert_eq!(replay.external_calls(), 0);
        }
        let _ = std::fs::remove_file(&path);
    }
    // Before start, acquire-phase authority loss has zero-send proof -> not_sent.
    let path = temp_dispatch_db("acquire-race");
    {
        let mut core = Core::open(&path).unwrap();
        let c = caller();
        granted_scope(&mut core, &c, "s1", "edit", "route-1");
        let mut port = RaceExec::new(&path, StartRace::RevokeGrant, false);
        let view = core
            .execution_submit_run(&c, NOW, &submit_req("s1", "sub-1"), &mut port)
            .unwrap();
        assert_eq!(view.run.state, RUN_NOT_SENT);
        assert_eq!(port.acquire_calls, 1);
        assert_eq!(port.start_calls, 0);
        assert_eq!(port.send_calls, 0);
        let stored = store::run(&core.db, &view.run.id).unwrap().unwrap();
        assert!(!stored.writer_held);
        let receipt = &core.execution_receipts(&view.run.id).unwrap()[0];
        assert_eq!(receipt.kind, KIND_NOT_SENT);
        assert_eq!(receipt.evidence_id, "authority-lost-before-send");
    }
    let _ = std::fs::remove_file(&path);
}

struct ProbeRec {
    path: std::path::PathBuf,
    request_id: String,
    saw_outcome: Option<String>,
    saw_run_state: Option<String>,
    lookup_result: Option<ReceiptObservation>,
}

impl ReconcilePort for ProbeRec {
    fn supports_reconcile(&self, _request: &ReconcileRequest) -> bool {
        true
    }

    fn lookup(&mut self, _request: &ReconcileRequest) -> Option<ReceiptObservation> {
        let conn = rusqlite::Connection::open(&self.path).unwrap();
        self.saw_outcome = conn
            .query_row(
                "SELECT outcome FROM dispatch_request WHERE request_id=?",
                [&self.request_id],
                |row| row.get::<_, String>(0),
            )
            .ok();
        self.saw_run_state = conn
            .query_row("SELECT state FROM dispatch_run LIMIT 1", [], |row| {
                row.get::<_, String>(0)
            })
            .ok();
        self.lookup_result.clone()
    }

    fn supports_return(&self, _request: &ReturnReconcileRequest) -> bool {
        false
    }

    fn lookup_return(&mut self, _request: &ReturnReconcileRequest) -> Option<ReturnProof> {
        None
    }
}

#[test]
fn reconcile_registers_pending_before_lookup_visible_to_second_connection() {
    let path = temp_dispatch_db("m4-pending");
    {
        let mut core = Core::open(&path).unwrap();
        let c = caller();
        granted_scope(&mut core, &c, "s1", "edit", "route-1");
        let run = submit_lost(&mut core, &c, "s1", "sub-1");
        core.execution_register_read_grant("rg1", "srcA", "acct", "prof", EXP)
            .unwrap();
        let mut probe = ProbeRec {
            path: path.clone(),
            request_id: "M4-Q".into(),
            saw_outcome: None,
            saw_run_state: None,
            lookup_result: Some(obs_for(&run, "accept-1", KIND_ACCEPTED)),
        };
        let view = core
            .execution_reconcile_run(&c, NOW, &reconcile_req("M4-Q", 1, &run.id), &mut probe)
            .unwrap();
        assert_eq!(probe.saw_outcome.as_deref(), Some("pending"));
        assert_eq!(probe.saw_run_state.as_deref(), Some(RUN_UNKNOWN));
        assert_eq!(view.run.state, RUN_ACCEPTED);
        let recorded = store::request(&core.db, "M4-Q").unwrap().unwrap();
        assert_ne!(recorded.outcome, "pending");
        assert!(recorded.outcome.contains("ok"));
    }
    let _ = std::fs::remove_file(&path);
}

struct ReturnRaceExec {
    path: std::path::PathBuf,
    return_calls: usize,
    send_calls: usize,
}

impl ExecutionPort for ReturnRaceExec {
    fn acquire(&mut self, _request: &AcquireRequest) -> Option<Lease> {
        None
    }

    fn start(&mut self, _lease: &Lease, _request: &StartRequest) -> StartAck {
        StartAck::ZeroSend("unused".into())
    }

    fn send(&mut self, _lease: &Lease, _request: &SendRequest) -> SendAck {
        self.send_calls += 1;
        SendAck::Unknown
    }

    fn release(&mut self, _lease: &Lease) {}

    fn answer_approval(&mut self, _request: &ApprovalAnswerRequest) -> AnswerAck {
        AnswerAck::Unknown
    }

    fn stop(&mut self, _request: &StopRequest) -> StopAck {
        StopAck::Unknown
    }

    fn return_result(&mut self, request: &ToolReturnRequest) -> ReturnAck {
        self.return_calls += 1;
        // Simulate another trusted transaction already recording received
        // before this ack is applied.
        let conn = rusqlite::Connection::open(&self.path).unwrap();
        conn.execute(
            "UPDATE dispatch_tool_return SET state='received', revision=2 WHERE id=?",
            [&request.return_id],
        )
        .unwrap();
        ReturnAck::Received(ReturnProof {
            source_id: request.source_id.clone(),
            account_id: request.account_id.clone(),
            profile_id: request.profile_id.clone(),
            route_id: request.route_id.clone(),
            generation: request.generation,
            run_id: request.run_id.clone(),
            call_id: request.call_id.clone(),
            review_run_id: request.review_run_id.clone(),
            delivery_id: request.delivery_id.clone(),
            version: request.version.clone(),
        })
    }
}

#[test]
fn tool_return_received_ack_does_not_duplicate_after_concurrent_update() {
    let path = temp_dispatch_db("return-race");
    {
        let mut core = Core::open(&path).unwrap();
        let c = caller();
        let (t1, t2) = tool_return_context(&mut core, &c);
        let mut port = ReturnRaceExec {
            path: path.clone(),
            return_calls: 0,
            send_calls: 0,
        };
        let view = core
            .execution_return_tool_result(&c, NOW, &return_req(&t1, &t2, "ret-1"), &mut port)
            .unwrap();
        assert_eq!(port.return_calls, 1);
        assert_eq!(port.send_calls, 0);
        // Already received at revision 2: core must not bump to 3 or emit a
        // duplicate received event.
        assert_eq!(view.tool_return.state, "received");
        assert_eq!(view.tool_return.revision, 2);
        let received_events = core
            .execution_events()
            .unwrap()
            .into_iter()
            .filter(|e| matches!(e, ExecutionEvent::ToolReturnChanged(t) if t.state == "received"))
            .count();
        assert_eq!(received_events, 0);
    }
    let _ = std::fs::remove_file(&path);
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

#[test]
fn missing_receipt_reopens_with_one_lookup_per_query_and_no_second_send() {
    let path = temp_dispatch_db("lost");
    let c = caller();
    let req = submit_req("s1", "once");
    let mut port = MockExec::ready();
    let mut rec = MockRec {
        capable: true,
        ..Default::default()
    };
    let run = {
        let mut core = Core::open(&path).unwrap();
        granted_scope(&mut core, &c, "s1", "edit", "route-1");
        core.execution_register_read_grant("rg", "srcA", "acct", "prof", EXP)
            .unwrap();
        let run = core
            .execution_submit_run(&c, NOW, &req, &mut port)
            .unwrap()
            .run;
        assert_eq!(run.state, RUN_UNKNOWN);
        let q = reconcile_req("q", run.revision, &run.id);
        let missing = core.execution_reconcile_run(&c, NOW, &q, &mut rec).unwrap();
        assert_eq!(rec.lookup_calls, 1);
        assert!(missing.queried);
        assert_eq!(missing.run, run);
        run
    };
    {
        let core = Core::open(&path).unwrap();
        rec.lookup_result = Some(obs_for(&run, "accept", KIND_ACCEPTED));
        let replay = core.execution_submit_run(&c, NOW, &req, &mut port).unwrap();
        assert!(replay.replayed);
        assert_eq!(replay.run, run);
        let q = reconcile_req("q", run.revision, &run.id);
        let local = core.execution_reconcile_run(&c, NOW, &q, &mut rec).unwrap();
        assert!(local.replayed && !local.queried);
        assert_eq!(local.run, run);
        assert_eq!(rec.lookup_calls, 1);
        let fresh = reconcile_req("fresh", run.revision, &run.id);
        let found = core
            .execution_reconcile_run(&c, NOW, &fresh, &mut rec)
            .unwrap();
        assert_eq!(found.run.state, RUN_ACCEPTED);
        assert_eq!(rec.lookup_calls, 2);
        assert_eq!(
            (
                port.acquire_calls,
                port.start_calls,
                port.send_calls,
                port.release_calls
            ),
            (1, 1, 1, 1)
        );
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn stop_preserves_a_second_active_run_and_its_writer() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let a = accepted_setup(&mut core, &c, "s1", "route-1");
    granted_scope(&mut core, &c, "s2", "review", "route-2");
    let mut port = MockExec::ready();
    port.send_accept = true;
    let b = core
        .execution_submit_run(&c, NOW, &submit_req("s2", "b"), &mut port)
        .unwrap()
        .run;
    assert_eq!(b.state, RUN_ACCEPTED);
    let before = store::run(&core.db, &b.id).unwrap().unwrap();
    assert!(before.writer_held);
    port.stop_ack = Some(StopAck::Confirmed { effects_ref: None });
    let req = StopRun {
        request_id: "stop-a".into(),
        expected_revision: a.revision,
        run_id: a.id.clone(),
    };
    core.execution_stop_run(&c, NOW, &req, &mut port).unwrap();
    assert_eq!(port.stop_calls, 1);
    assert_eq!(port.stops[0].run_id, a.id);
    assert_eq!(port.stops[0].route_id, "route-1");
    assert_eq!(store::run(&core.db, &b.id).unwrap().unwrap(), before);
    assert!(store::stop_for_run(&core.db, &b.id).unwrap().is_none());
}

#[test]
fn late_request_failure_rolls_back_the_entire_registration() {
    for chat in [false, true] {
        let mut core = Core::memory().unwrap();
        let c = caller();
        let grant = granted_scope(&mut core, &c, "s1", "edit", "route-1");
        core.execution_set_budget_pool("pool", 1).unwrap();
        core.execution_bind_scope_pool("s1", Some("pool")).unwrap();
        let before = core.execution_events().unwrap();
        let original = store::grant(&core.db, &grant.id).unwrap().unwrap();
        let req = submit_req("s1", "fail-late");
        let meta = ChatRunLinkMeta {
            chat_request_id: "chat-q",
            chat_id: "chat",
            message_id: "msg",
            harness_id: "h",
        };
        let submit = |port: &mut MockExec| {
            if chat {
                core.execution_submit_run_for_chat(&c, NOW, &req, port, &meta)
            } else {
                core.execution_submit_run(&c, NOW, &req, port)
            }
        };
        let mut port = MockExec::ready();
        core.db
            .execute_batch(
                "CREATE TEMP TRIGGER fail_registration AFTER INSERT ON dispatch_request
            WHEN NEW.action='SubmitRun' AND EXISTS(SELECT 1 FROM dispatch_run WHERE writer_held=1)
            BEGIN SELECT RAISE(ABORT,'late request fault'); END;",
            )
            .unwrap();
        let err = submit(&mut port).unwrap_err();
        assert_eq!(err.code, code::TEMPORARILY_UNAVAILABLE);
        assert!(err.reason.contains("late request fault"));
        assert_eq!(port.external_calls(), 0);
        assert_eq!(
            store::grant(&core.db, &grant.id).unwrap().unwrap(),
            original
        );
        assert_eq!(core.execution_events().unwrap(), before);
        assert!(store::request(&core.db, &req.request_id).unwrap().is_none());
        let facts = || {
            core.db.query_row("SELECT (SELECT count(*) FROM dispatch_run),
            (SELECT count(*) FROM compose_attempt_link), remaining FROM dispatch_budget_pool WHERE pool_id='pool'",
            [],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?))).unwrap()
        };
        assert_eq!(facts(), (0, 0, 1));
        core.db
            .execute_batch("DROP TRIGGER fail_registration")
            .unwrap();
        let run = submit(&mut port).unwrap().run;
        assert_eq!(facts(), (1, i64::from(chat), 0));
        assert_eq!(
            store::grant(&core.db, &grant.id).unwrap().unwrap().spent_by,
            Some(run.id.clone())
        );
        assert!(store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
        assert!(submit(&mut port).unwrap().replayed);
        assert_eq!(port.send_calls, 1);
    }
}
