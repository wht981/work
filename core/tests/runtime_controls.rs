//! V5 uses the public dispatch entry points and an in-memory protocol peer.
//! A physical connection outlives each short-lived dispatch lease.
use handoff::api::{code, execution::*};
use handoff::{Config, Pool, Route};
use mock_codex::Approvals;
use mock_pool::PoolStub;
use records::{dispatch::*, Core};
use std::{fs, path::PathBuf};

const NOW: &str = "2026-12-25T00:00:00Z";
const EXP: &str = "2026-12-25T01:00:00Z";

struct Scratch(PathBuf);

impl Scratch {
    fn open(name: &str) -> (Self, Core) {
        let dir = std::env::temp_dir().join(format!("controls-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let scratch = Self(dir);
        let core = Core::open(&scratch.0.join("core.db")).unwrap();
        (scratch, core)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn owner() -> DispatchCaller {
    DispatchCaller::new(
        "src",
        "user",
        "acct",
        "profile",
        &["read", "write", "approve", "execute", "disclose"],
    )
}

fn receipt(id: &str, thread: &str, kind: &str) -> ReceiptObservation {
    ReceiptObservation {
        run_id: id.into(),
        source_id: "src".into(),
        account_id: "acct".into(),
        profile_id: "profile".into(),
        route_id: thread.into(),
        generation: 8,
        native_object_id: thread.into(),
        native_run_id: Some(format!("turn-{id}")),
        event_id: kind.into(),
        target_version: "1".into(),
        kind: kind.into(),
        evidence_id: format!("{thread}-{kind}"),
        observed_at: NOW.into(),
        run_revision: None,
    }
}

#[derive(Default)]
struct Port<'a> {
    acquired: Vec<AcquireRequest>,
    starts: usize,
    sends: usize,
    released: Vec<String>,
    answers: Vec<ApprovalAnswerRequest>,
    stops: Vec<StopRequest>,
    peer: Approvals,
    pending: Vec<(String, Route)>,
    delivered: Vec<(Route, String)>,
    on_control: Option<Box<dyn FnOnce() + 'a>>,
}

impl ExecutionPort for Port<'_> {
    fn acquire(&mut self, r: &AcquireRequest) -> Option<Lease> {
        self.acquired.push(r.clone());
        Some(Lease {
            id: r.run_id.clone(),
            source_id: r.source_id.clone(),
            account_id: r.account_id.clone(),
            profile_id: r.profile_id.clone(),
            route_id: r.route_ref.clone(),
            generation: r.generation,
        })
    }
    fn start(&mut self, _: &Lease, _: &StartRequest) -> StartAck {
        self.starts += 1;
        StartAck::Started
    }
    fn send(&mut self, _: &Lease, r: &SendRequest) -> SendAck {
        self.sends += 1;
        SendAck::Observed(receipt(&r.run_id, &r.route_ref, KIND_ACCEPTED))
    }
    fn release(&mut self, lease: &Lease) {
        self.released.push(lease.id.clone());
    }
    fn answer_approval(&mut self, r: &ApprovalAnswerRequest) -> AnswerAck {
        self.answers.push(r.clone());
        let (_, route) = self.pending.iter().find(|(id, _)| id == &r.run_id).unwrap();
        let candidate = Route {
            thread: r.route_id.clone(),
            item: r.item_id.clone(),
            approval: r.native_approval_id.clone(),
            ..route.clone()
        };
        if !self.peer.answer(&candidate) {
            return AnswerAck::Rejected;
        }
        self.delivered.push((candidate, r.decision.clone()));
        if let Some(callback) = self.on_control.take() {
            callback();
        }
        AnswerAck::Resolved
    }
    fn stop(&mut self, r: &StopRequest) -> StopAck {
        self.stops.push(r.clone());
        if let Some(callback) = self.on_control.take() {
            callback();
        }
        StopAck::Confirmed {
            effects_ref: Some("effects-ref".into()),
        }
    }
    fn return_result(&mut self, _: &ToolReturnRequest) -> ReturnAck {
        panic!("no tool return")
    }
}

fn submit(core: &Core, port: &mut Port<'_>, thread: &str) -> Run {
    let c = owner();
    let scope = ExecutionScope {
        id: format!("scope-{thread}"),
        revision: 1,
        actor_id: c.actor_id.clone(),
        origin_id: format!("origin-{thread}"),
        action: "send".into(),
        account_id: c.account_id.clone(),
        profile_id: c.profile_id.clone(),
        target_id: format!("message-{thread}"),
        target_version: "1".into(),
        content_ref: format!("draft-{thread}"),
        route_ref: thread.into(),
        capability_revision: 1,
        limits_ref: "limit".into(),
        expires_at: EXP.into(),
    };
    core.execution_set_target_version(&scope.target_id, "1")
        .unwrap();
    core.execution_freeze_scope(&c, &scope, 8).unwrap();
    core.execution_request_approval(
        &c,
        NOW,
        &RequestExecutionApproval {
            request_id: format!("request-{thread}"),
            expected_revision: 1,
            scope_id: scope.id.clone(),
        },
    )
    .unwrap();
    core.execution_decide_grant(
        &c,
        NOW,
        &DecideExecutionGrant {
            request_id: format!("grant-{thread}"),
            expected_revision: 1,
            scope_id: scope.id.clone(),
            decision: DECISION_ALLOW.into(),
        },
    )
    .unwrap();
    let run = core
        .execution_submit_run(
            &c,
            NOW,
            &SubmitRun {
                request_id: format!("send-{thread}"),
                expected_revision: 1,
                scope_id: scope.id,
            },
            port,
        )
        .unwrap()
        .run;
    assert_eq!(run.state, RUN_ACCEPTED);
    core.execution_bind_run_context(
        &run.id,
        &RunContext {
            chat_id: Some(format!("chat-{thread}")),
            message_id: Some(scope.target_id),
            ..Default::default()
        },
    )
    .unwrap()
}

fn read(core: &Core, id: &str) -> Run {
    let view = core
        .execution_read_run(
            &owner(),
            &ReadRun {
                run_id: Some(id.into()),
                message_id: None,
                request_id: None,
            },
        )
        .unwrap();
    let [run] = view.runs.try_into().unwrap();
    run
}

fn wait_for_approval(
    core: &Core,
    port: &mut Port<'_>,
    run: &Run,
    lease: &handoff::Lease,
) -> AnswerRunApproval {
    let sent = port.acquired.iter().find(|r| r.run_id == run.id).unwrap();
    let route = Route {
        lease: lease.clone(),
        connection: 9,
        thread: sent.route_ref.clone(),
        turn: run.native_run_id.clone().unwrap(),
        item: "tool".into(),
        approval: "7".into(),
    };
    assert!(port.peer.request(route.clone()));
    let obs = RunApprovalObservation {
        run_id: run.id.clone(),
        scope_id: run.scope_id.clone(),
        route_id: route.thread.clone(),
        generation: sent.generation,
        item_id: route.item.clone(),
        native_approval_id: route.approval.clone(),
        expires_at: EXP.into(),
    };
    port.pending.push((run.id.clone(), route));
    let approval = core.execution_record_run_approval(NOW, &obs).unwrap();
    assert_eq!(
        core.execution_record_run_approval(NOW, &obs).unwrap(),
        approval
    );
    AnswerRunApproval {
        request_id: format!("answer-{}", run.id),
        expected_revision: approval.revision,
        approval_id: approval.id,
        decision: DECISION_DENY.into(),
    }
}

fn channel(pool: &mut PoolStub, port: &mut Port<'_>) -> handoff::Lease {
    let lease = pool
        .acquire(Config {
            account: "acct".into(),
            profile: "profile".into(),
            launch: "fixture".into(),
        })
        .unwrap();
    assert!(port.peer.connect(&lease, 9));
    lease
}

#[test]
fn v5_j06_normal() {
    let (_dir, core) = Scratch::open("approval");
    let mut port = Port::default();
    let mut pool = PoolStub::default();
    let lease = channel(&mut pool, &mut port);
    let a = submit(&core, &mut port, "A");
    let answer = wait_for_approval(&core, &mut port, &a, &lease);
    let b = submit(&core, &mut port, "B");
    let progress = receipt(&b.id, "B", KIND_PROGRESS);
    let updated = core
        .execution_observe_receipt(NOW, &progress)
        .unwrap()
        .run
        .unwrap();
    assert_eq!(updated.revision, b.revision + 1);
    assert_eq!(read(&core, &a.id), a);
    let other = wait_for_approval(&core, &mut port, &b, &lease);
    assert_ne!(answer.approval_id, other.approval_id);
    // The foreground conversation is B. Both peers used item "tool" and request "7".
    assert_eq!(read(&core, &b.id).chat_id.as_deref(), Some("chat-B"));
    for replay in [false, true] {
        let result = core
            .execution_answer_approval(&owner(), NOW, &answer, &mut port)
            .unwrap();
        assert_eq!(result.replayed, replay);
        assert_eq!(result.approval.run_id, a.id);
        assert_eq!(result.approval.state, APPROVAL_RESOLVED);
    }
    let changed = AnswerRunApproval {
        decision: DECISION_ALLOW.into(),
        ..answer.clone()
    };
    assert_eq!(
        core.execution_answer_approval(&owner(), NOW, &changed, &mut port)
            .unwrap_err()
            .code,
        code::REQUEST_MISMATCH
    );
    assert_eq!(port.answers.len(), 1);
    assert_eq!(port.answers[0].generation, 8);
    assert_eq!(port.answers[0].approval_id, answer.approval_id);
    assert_eq!(
        port.delivered,
        [(port.pending[0].1.clone(), DECISION_DENY.into())]
    );
    assert!(port.peer.is_pending(&port.pending[1].1));
    assert_eq!(read(&core, &b.id), updated);
    assert_eq!(core.execution_receipts(&b.id).unwrap().len(), 2);
    assert!(port.stops.is_empty());
    pool.release(&lease);
}

#[test]
fn v5_j06_reject() {
    for fault in ["connection", "instance", "turn", "route"] {
        let (_dir, core) = Scratch::open(fault);
        let mut port = Port::default();
        let mut pool = PoolStub::default();
        let lease = channel(&mut pool, &mut port);
        let a = submit(&core, &mut port, "A");
        let answer = wait_for_approval(&core, &mut port, &a, &lease);
        let before = core.execution_events().unwrap();
        for wrong in [
            DispatchCaller::new("foreign", "user", "acct", "profile", &["approve"]),
            DispatchCaller::new("src", "user", "other", "profile", &["approve"]),
            DispatchCaller::new("src", "user", "acct", "other", &["approve"]),
            DispatchCaller::new("src", "other", "acct", "profile", &["approve"]),
        ] {
            assert_eq!(
                core.execution_answer_approval(&wrong, NOW, &answer, &mut port)
                    .unwrap_err()
                    .code,
                code::NOT_PERMITTED
            );
        }
        assert_eq!(core.execution_events().unwrap(), before);
        assert!(port.answers.is_empty());
        match fault {
            "connection" => assert!(port.peer.connect(&lease, 10)),
            "instance" => {
                pool.die(&lease);
                port.peer.exit(&pool.take_exit().unwrap());
                let replacement = channel(&mut pool, &mut port);
                assert_ne!(replacement.generation, lease.generation);
                pool.release(&replacement);
            }
            "turn" => port.pending[0].1.turn = "unrelated".into(),
            _ => {
                core.execution_advance_route_generation("A").unwrap();
            }
        }
        let result = core.execution_answer_approval(&owner(), NOW, &answer, &mut port);
        if fault == "route" {
            assert_eq!(result.unwrap_err().code, code::TARGET_MISMATCH);
            assert!(port.answers.is_empty());
            assert_eq!(core.execution_events().unwrap(), before);
        } else {
            // The adapter alone observed the change after dispatch registered the request.
            assert_eq!(result.unwrap().approval.state, APPROVAL_INVALID);
            assert!(
                core.execution_answer_approval(&owner(), NOW, &answer, &mut port)
                    .unwrap()
                    .replayed
            );
            assert_eq!(port.answers.len(), 1);
        }
        assert!(port.delivered.is_empty());
        assert_eq!(read(&core, &a.id), a);
        if fault != "instance" {
            pool.release(&lease);
        }
    }
}

fn stop_request(run: &Run) -> StopRun {
    StopRun {
        request_id: format!("stop-{}", run.id),
        run_id: run.id.clone(),
        expected_revision: run.revision,
    }
}

fn check_pair(port: &Port<'_>, a: &Run, b: &Run) {
    assert_eq!((port.acquired.len(), port.starts, port.sends), (2, 2, 2));
    assert_eq!(port.released, [a.id.clone(), b.id.clone()]);
    assert_eq!(port.stops.len(), 1);
    assert_eq!(port.stops[0].run_id, b.id);
    assert_eq!(port.stops[0].route_id, "B");
    assert_eq!(port.stops[0].generation, 8);
    assert!(port.answers.is_empty());
}

#[test]
fn v5_j07_normal() {
    let (_dir, core) = Scratch::open("stop");
    let mut port = Port::default();
    let a = submit(&core, &mut port, "A");
    let b = submit(&core, &mut port, "B");
    let stop = stop_request(&b);
    let ack = core
        .execution_stop_run(&owner(), NOW, &stop, &mut port)
        .unwrap();
    assert_eq!(ack.stop.state, "confirmed");
    assert_eq!(read(&core, &b.id), b);
    assert_eq!(core.execution_receipts(&b.id).unwrap().len(), 1);
    let interrupted = receipt(&b.id, "B", KIND_INTERRUPTED);
    let mut wrong = interrupted.clone();
    wrong.native_run_id = a.native_run_id.clone();
    assert!(
        !core
            .execution_observe_receipt(NOW, &wrong)
            .unwrap()
            .recorded
    );
    assert_eq!(read(&core, &b.id), b);
    assert!(
        core.execution_observe_receipt(NOW, &interrupted)
            .unwrap()
            .recorded
    );
    assert!(
        !core
            .execution_observe_receipt(NOW, &interrupted)
            .unwrap()
            .recorded
    );
    assert_eq!(read(&core, &b.id).state, RUN_INTERRUPTED);
    assert_eq!(read(&core, &a.id), a);
    assert!(
        core.execution_observe_receipt(NOW, &receipt(&a.id, "A", KIND_PROGRESS))
            .unwrap()
            .recorded
    );
    assert!(
        core.execution_stop_run(&owner(), NOW, &stop, &mut port)
            .unwrap()
            .replayed
    );
    check_pair(&port, &a, &b);
}

#[test]
fn v5_j07_reject() {
    let (_dir, core) = Scratch::open("race");
    let mut port = Port::default();
    let a = submit(&core, &mut port, "A");
    let b = submit(&core, &mut port, "B");
    let stop = stop_request(&b);
    let done = receipt(&b.id, "B", KIND_SUCCEEDED);
    let observer = &core;
    port.on_control = Some(Box::new(move || {
        assert!(
            observer
                .execution_observe_receipt(NOW, &done)
                .unwrap()
                .recorded
        );
    }));
    let result = core
        .execution_stop_run(&owner(), NOW, &stop, &mut port)
        .unwrap();
    let done = read(&core, &b.id);
    assert_eq!(done.state, RUN_SUCCEEDED);
    assert_eq!(done.revision, b.revision + 1);
    assert_eq!(result.stop.state, "rejected");
    assert_eq!(result.stop.effects_ref.as_deref(), Some("effects-ref"));
    assert!(
        !core
            .execution_observe_receipt(NOW, &receipt(&b.id, "B", KIND_INTERRUPTED))
            .unwrap()
            .recorded
    );
    assert_eq!(read(&core, &b.id), done);
    let replay = core
        .execution_stop_run(&owner(), NOW, &stop, &mut port)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(result.stop, replay.stop);
    let again = StopRun {
        request_id: "again".into(),
        ..stop_request(&done)
    };
    assert_eq!(
        core.execution_stop_run(&owner(), NOW, &again, &mut port)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(read(&core, &a.id), a);
    check_pair(&port, &a, &b);
}

#[test]
fn v5_j10_withdraw_during_control_records_ack_without_disclosing_it() {
    for approval in [false, true] {
        let (_dir, core) = Scratch::open("withdraw");
        let mut port = Port::default();
        let mut pool = PoolStub::default();
        let lease = channel(&mut pool, &mut port);
        let run = submit(&core, &mut port, "A");
        let req = wait_for_approval(&core, &mut port, &run, &lease);
        let scope = core
            .execution_read_scope(
                &owner(),
                NOW,
                &ReadExecutionScope {
                    scope_id: run.scope_id.clone(),
                },
            )
            .unwrap();
        let grant = scope
            .grants
            .into_iter()
            .find(|g| g.id == run.grant_id)
            .unwrap();
        let revoker = &core;
        port.on_control = Some(Box::new(move || {
            revoker
                .execution_revoke_grant(
                    &owner(),
                    NOW,
                    &RevokeExecutionGrant {
                        request_id: "withdraw".into(),
                        grant_id: grant.id,
                        expected_revision: grant.revision,
                    },
                )
                .unwrap();
        }));
        for _ in 0..2 {
            let error = if approval {
                core.execution_answer_approval(&owner(), NOW, &req, &mut port)
                    .unwrap_err()
            } else {
                core.execution_stop_run(&owner(), NOW, &stop_request(&run), &mut port)
                    .unwrap_err()
            };
            assert_eq!(error.code, code::AUTHORIZATION_WITHDRAWN);
        }
        assert_eq!(port.answers.len() + port.stops.len(), 1);
        let events = core.execution_events().unwrap();
        assert!(events.iter().any(|e| match e {
            ExecutionEvent::RunApprovalChanged(a) =>
                approval && a.run_id == run.id && a.state == APPROVAL_RESOLVED,
            ExecutionEvent::RunStopChanged(s) =>
                !approval && s.run_id == run.id && s.state == "confirmed",
            _ => false,
        }));
        pool.release(&lease);
    }
}
