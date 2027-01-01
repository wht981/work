//! Two windows on the same temporary database. Use the real chat, harness
//! and dispatch ledgers, with the ordinary journey's counting ports.
#[path = "conversation_journey/baseline.rs"]
pub mod baseline;
#[path = "conversation_journey/fixture.rs"]
pub mod fixture;
#[path = "conversation_journey/ports.rs"]
pub mod ports;

use fixture::*;
use handoff::api::{code, execution::*};
use ports::Wire;
use records::{compose::SessionPrincipal, dispatch::*, Core};

fn start(core: &mut Core, wire: &mut Wire, s: &SessionPrincipal) -> (Turn, Run) {
    let t = ready(core, s, wire);
    send(core, s, wire, &t.req).unwrap();
    let r = run(core, s, &t);
    (t, r)
}

fn pending(t: &Turn, r: &Run) -> RunApprovalObservation {
    RunApprovalObservation {
        run_id: r.id.clone(),
        scope_id: r.scope_id.clone(),
        route_id: t.route.id.clone(),
        generation: t.obs.generation,
        native_approval_id: "7".into(),
        item_id: "tool".into(),
        expires_at: EXP.into(),
    }
}

fn deny(a: &RunApproval) -> AnswerRunApproval {
    AnswerRunApproval {
        request_id: format!("deny-{}", a.id),
        approval_id: a.id.clone(),
        expected_revision: a.revision,
        decision: DECISION_DENY.into(),
    }
}

fn stop(r: &Run) -> StopRun {
    StopRun {
        request_id: format!("stop-{}", r.id),
        run_id: r.id.clone(),
        expected_revision: r.revision,
    }
}

#[test]
fn wave_a7_reject() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire {
        acknowledge: true,
        ..Wire::default()
    };
    let s = user("a");
    let (t, r) = start(&mut core, &mut wire, &s);
    let obs = pending(&t, &r);
    let a = core.execution_record_run_approval(NOW, &obs).unwrap();
    let events = core.execution_events().unwrap();
    // Only the service changed. The frozen route still has its old counter.
    db.open()
        .harness_advance_generation(&t.route.harness_id, None, NOW)
        .unwrap();
    let who = caller(&s);
    let delta = wire.receipt(0, KIND_PROGRESS);
    for wrong in [
        ReceiptObservation {
            generation: delta.generation + 1,
            ..delta.clone()
        },
        ReceiptObservation {
            native_run_id: Some("other-turn".into()),
            ..delta.clone()
        },
        ReceiptObservation {
            route_id: "other-session".into(),
            ..delta
        },
    ] {
        assert!(
            !core
                .execution_observe_receipt(NOW, &wrong)
                .unwrap()
                .recorded
        );
    }
    let late = core.execution_record_run_approval(
        NOW,
        &RunApprovalObservation {
            native_approval_id: "8".into(),
            ..obs
        },
    );
    let answered = core.execution_answer_approval(&who, NOW, &deny(&a), &mut wire);
    let stopped = core.execution_stop_run(&who, NOW, &stop(&r), &mut wire);
    assert_eq!((wire.answers.len(), wire.stops.len()), (0, 0));
    assert_eq!(late.unwrap_err().code, code::REVISION_MISMATCH);
    assert_eq!(answered.unwrap_err().code, code::TARGET_MISMATCH);
    assert_eq!(stopped.unwrap_err().code, code::TARGET_MISMATCH);
    assert_eq!(core.execution_events().unwrap(), events);
    assert_eq!(run(&core, &s, &t), r);
    assert_eq!(wire.counts(), [1; 4]);
}

#[path = "wave_a7/races.rs"]
mod races;

#[test]
fn wave_a7_normal() {
    let db = Scratch::new();
    let mut first = db.open();
    let mut other = db.open();
    let (a, b) = (user("a"), user("b"));
    let mut wire = Wire {
        acknowledge: true,
        ..Wire::default()
    };
    let (ta, ra) = start(&mut first, &mut wire, &a);
    let obs = pending(&ta, &ra);
    let approval = first.execution_record_run_approval(NOW, &obs).unwrap();
    let (tb, rb) = start(&mut other, &mut wire, &b);
    // Both clients use the same native request number and tool item.
    let second = other
        .execution_record_run_approval(NOW, &pending(&tb, &rb))
        .unwrap();
    assert_ne!(approval.id, second.id);
    let progress = wire.receipt(1, KIND_PROGRESS);
    let updated = first
        .execution_observe_receipt(NOW, &progress)
        .unwrap()
        .run
        .unwrap();
    assert_eq!(updated.revision, rb.revision + 1);
    assert!(
        !other
            .execution_observe_receipt(NOW, &progress)
            .unwrap()
            .recorded
    );
    assert_eq!(
        other.execution_record_run_approval(NOW, &obs).unwrap(),
        approval
    );
    let answer = deny(&approval);
    assert!(other
        .execution_answer_approval(&caller(&b), NOW, &answer, &mut wire)
        .is_err());
    let answered = other
        .execution_answer_approval(&caller(&a), NOW, &answer, &mut wire)
        .unwrap();
    assert_eq!(answered.approval.state, APPROVAL_RESOLVED);
    assert!(
        first
            .execution_answer_approval(&caller(&a), NOW, &answer, &mut wire)
            .unwrap()
            .replayed
    );
    let request = stop(&updated);
    let stopped = first
        .execution_stop_run(&caller(&b), NOW, &request, &mut wire)
        .unwrap();
    assert_eq!(stopped.stop.state, "confirmed");
    assert_eq!(run(&other, &b, &tb), updated);
    let interrupted = wire.receipt(1, KIND_INTERRUPTED);
    assert!(
        other
            .execution_observe_receipt(NOW, &interrupted)
            .unwrap()
            .recorded
    );
    drop(other);
    let reopened = db.open();
    let replay = reopened
        .execution_stop_run(&caller(&b), NOW, &request, &mut wire)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.stop, stopped.stop);
    let events = reopened.execution_events().unwrap();
    assert!(
        !reopened
            .execution_observe_receipt(NOW, &wire.receipt(1, KIND_SUCCEEDED))
            .unwrap()
            .recorded
    );
    assert_eq!(reopened.execution_events().unwrap(), events);
    assert_eq!(run(&reopened, &a, &ta), ra);
    assert_eq!(run(&reopened, &b, &tb).state, RUN_INTERRUPTED);
    assert_eq!(wire.counts(), [2; 4]);
    assert_eq!(
        wire.answers,
        [ApprovalAnswerRequest {
            approval_id: approval.id.clone(),
            run_id: ra.id.clone(),
            generation: obs.generation,
            route_id: obs.route_id,
            native_approval_id: obs.native_approval_id,
            item_id: obs.item_id,
            decision: DECISION_DENY.into()
        }]
    );
    assert_eq!(
        wire.stops,
        [StopRequest {
            stop_id: stopped.stop.id.clone(),
            run_id: rb.id.clone(),
            route_id: tb.route.id,
            generation: tb.obs.generation
        }]
    );
    assert_trace(&events, &approval, &stopped.stop);
}

fn assert_trace(events: &[ExecutionEvent], approval: &RunApproval, stop: &RunStop) {
    let mut answers = vec![];
    let mut stops = vec![];
    for e in events {
        match e {
            ExecutionEvent::RunApprovalChanged(change) if change.approval_id == approval.id => {
                assert_eq!(change.run_id, approval.run_id);
                answers.push(change.state.as_str());
            }
            ExecutionEvent::RunStopChanged(change) => {
                assert_eq!(change.stop_id, stop.id);
                assert_eq!(change.run_id, stop.run_id);
                stops.push(change.state.as_str());
            }
            _ => {}
        }
    }
    assert_eq!(
        answers,
        [APPROVAL_PENDING, APPROVAL_UNKNOWN, APPROVAL_RESOLVED]
    );
    assert_eq!(stops, ["requested", "confirmed"]);
}

// SubmitRun can target a preview directly, without a ChatRunLink.
#[test]
fn direct_route_cannot_query_a_replacement_service() {
    let db = Scratch::new();
    let mut core = db.open();
    let s = user("direct");
    let who = caller(&s);
    let mut wire = Wire::default();
    let mut chat = create(&core, &s, &mut wire, "direct");
    let dir = directory(&mut core, &s, &chat, &mut ports::Catalog::default());
    let t = turn(&mut core, &s, &mut chat, &dir, "A");
    let scope = ExecutionScope {
        action: "send".into(),
        ..scope(&s, &t)
    };
    core.execution_set_target_version(&scope.target_id, &scope.target_version)
        .unwrap();
    core.execution_freeze_scope(&who, &scope, dir.generation)
        .unwrap();
    core.execution_request_approval(
        &who,
        NOW,
        &RequestExecutionApproval {
            request_id: "ask".into(),
            scope_id: scope.id.clone(),
            expected_revision: scope.revision,
        },
    )
    .unwrap();
    core.execution_decide_grant(
        &who,
        NOW,
        &DecideExecutionGrant {
            request_id: "authorize".into(),
            scope_id: scope.id.clone(),
            expected_revision: scope.revision,
            decision: DECISION_ALLOW.into(),
        },
    )
    .unwrap();
    let r = core
        .execution_submit_run(
            &who,
            NOW,
            &SubmitRun {
                request_id: "direct".into(),
                scope_id: scope.id,
                expected_revision: scope.revision,
            },
            &mut wire,
        )
        .unwrap()
        .run;
    assert_eq!(r.harness_id, None);
    assert_eq!(r.state, RUN_UNKNOWN);
    let query = ReconcileRun {
        request_id: "before".into(),
        run_id: r.id.clone(),
        expected_revision: r.revision,
    };
    let mut reader = ports::Lookup::default();
    let result = core
        .execution_reconcile_run(&who, NOW, &query, &mut reader)
        .unwrap();
    assert!(result.queried);
    assert_eq!(result.run, r);
    core.harness_advance_generation(&t.route.harness_id, None, NOW)
        .unwrap();
    let fresh = ReconcileRun {
        request_id: "after".into(),
        ..query
    };
    assert_eq!(
        core.execution_reconcile_run(&who, NOW, &fresh, &mut reader)
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
    assert_eq!(reader.calls.len(), 1);
    assert_eq!(wire.counts(), [1; 4]);
}

fn submit_unbound_alias(core: &Core, s: &SessionPrincipal, t: &Turn, wire: &mut Wire) -> Run {
    let who = caller(s);
    let scope = ExecutionScope {
        action: "send".into(),
        ..scope(s, t)
    };
    core.execution_set_target_version(&scope.target_id, &scope.target_version)
        .unwrap();
    core.execution_freeze_scope(&who, &scope, t.obs.generation)
        .unwrap();
    core.execution_request_approval(
        &who,
        NOW,
        &RequestExecutionApproval {
            request_id: "ask".into(),
            scope_id: scope.id.clone(),
            expected_revision: scope.revision,
        },
    )
    .unwrap();
    core.execution_decide_grant(
        &who,
        NOW,
        &DecideExecutionGrant {
            request_id: "authorize".into(),
            scope_id: scope.id.clone(),
            expected_revision: scope.revision,
            decision: DECISION_ALLOW.into(),
        },
    )
    .unwrap();
    core.execution_submit_run(
        &who,
        NOW,
        &SubmitRun {
            request_id: "alias".into(),
            scope_id: scope.id,
            expected_revision: scope.revision,
        },
        wire,
    )
    .unwrap()
    .run
}

#[test]
fn preview_name_collision_records_local_approval_without_directing_an_answer() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire {
        acknowledge: true,
        ..Wire::default()
    };
    let owner = user("preview");
    let mut chat = create(&core, &owner, &mut wire, "preview");
    let dir = directory(&mut core, &owner, &chat, &mut ports::Catalog::default());
    let t = turn(&mut core, &owner, &mut chat, &dir, "A");
    let other = principal(owner.source_id(), "other", owner.profile_id());
    let run = submit_unbound_alias(&core, &other, &t, &mut wire);
    assert!(run.session_id.is_none() && run.harness_id.is_none());
    let obs = pending(&t, &run);
    let a = core.execution_record_run_approval(NOW, &obs).unwrap();
    assert_eq!(a.run_id, run.id);
    assert_eq!(a.state, APPROVAL_PENDING);
    for s in [&owner, &other] {
        assert!(core
            .execution_answer_approval(&caller(s), NOW, &deny(&a), &mut wire)
            .is_err());
    }
    assert!(wire.answers.is_empty());
    core.harness_advance_generation(&t.route.harness_id, None, NOW)
        .unwrap();
    let late = RunApprovalObservation {
        native_approval_id: "8".into(),
        ..obs
    };
    assert_eq!(
        core.execution_record_run_approval(NOW, &late)
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
}
