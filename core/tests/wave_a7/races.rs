//! Interrupt the external call after registration, before the result transaction.
use super::*;

struct RacingRead {
    during: Option<Box<dyn FnOnce()>>,
    reply: ReceiptObservation,
    calls: usize,
}

impl ReconcilePort for RacingRead {
    fn supports_reconcile(&self, _: &ReconcileRequest) -> bool {
        true
    }
    fn lookup(&mut self, q: &ReconcileRequest) -> Option<ReceiptObservation> {
        self.calls += 1;
        assert_eq!(q.run_id, self.reply.run_id);
        assert_eq!(q.generation, self.reply.generation);
        assert_eq!(q.route_ref, self.reply.route_id);
        self.during.take().expect("one lookup")();
        Some(self.reply.clone())
    }
    fn supports_return(&self, _: &ReturnReconcileRequest) -> bool {
        false
    }
    fn lookup_return(&mut self, _: &ReturnReconcileRequest) -> Option<ReturnProof> {
        panic!("unexpected return lookup")
    }
}

#[test]
fn replacement_during_lookup_cannot_complete_a_lost_send() {
    let db = Scratch::new();
    let mut core = db.open();
    let s = user("lost");
    let mut wire = Wire::default();
    let (t, r) = start(&mut core, &mut wire, &s);
    assert_eq!(r.state, RUN_UNKNOWN);
    let q = ReconcileRun {
        request_id: "lookup".into(),
        run_id: r.id.clone(),
        expected_revision: r.revision,
    };
    let peer = db.open();
    let route = t.route.id.clone();
    let mut reader = RacingRead {
        during: Some(Box::new(move || {
            peer.execution_advance_route_generation(&route).unwrap();
        })),
        reply: wire.receipt(0, KIND_SUCCEEDED),
        calls: 0,
    };
    let before = core.execution_events().unwrap();
    let result = core
        .execution_reconcile_run(&caller(&s), NOW, &q, &mut reader)
        .unwrap();
    assert!(result.queried && !result.replayed);
    assert!(result.reason.is_some());
    assert_eq!(result.run, r);
    drop(core);
    let core = db.open();
    let replay = core
        .execution_reconcile_run(&caller(&s), NOW, &q, &mut reader)
        .unwrap();
    assert!(replay.replayed && !replay.queried);
    assert_eq!(replay.run, r);
    send(&core, &s, &mut wire, &t.req).unwrap();
    assert_eq!(reader.calls, 1);
    assert_eq!(wire.counts(), [1; 4]);
    assert!(core.execution_receipts(&r.id).unwrap().is_empty());
    assert_eq!(core.execution_events().unwrap(), before);
}

#[test]
fn stop_ack_after_service_replacement_stays_unknown() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire {
        acknowledge: true,
        ..Wire::default()
    };
    let s = user("stopping");
    let (t, r) = start(&mut core, &mut wire, &s);
    let mut peer = db.open();
    let env = t.route.harness_id.clone();
    wire.on_stop = Some(Box::new(move || {
        peer.harness_advance_generation(&env, None, NOW).unwrap();
    }));
    let req = stop(&r);
    let view = core
        .execution_stop_run(&caller(&s), NOW, &req, &mut wire)
        .unwrap();
    assert_eq!(view.stop.state, "unknown");
    drop(core);
    let core = db.open();
    let replay = core
        .execution_stop_run(&caller(&s), NOW, &req, &mut wire)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.stop, view.stop);
    assert_eq!(run(&core, &s, &t), r);
    assert_eq!(wire.stops.len(), 1);
    assert_eq!(wire.counts(), [1; 4]);
}

#[test]
fn newer_receipt_or_target_is_not_overwritten_by_inflight_lookup() {
    for change_target in [true, false] {
        let db = Scratch::new();
        let mut core = db.open();
        let s = user("race");
        let mut wire = Wire::default();
        let (t, original) = start(&mut core, &mut wire, &s);
        let peer = db.open();
        let accepted = wire.receipt(0, KIND_ACCEPTED);
        let target = t.message.id.clone();
        let mut reader = RacingRead {
            during: Some(Box::new(move || {
                if change_target {
                    peer.execution_set_target_version(&target, "new").unwrap();
                } else {
                    assert!(
                        peer.execution_observe_receipt(NOW, &accepted)
                            .unwrap()
                            .recorded
                    );
                }
            })),
            reply: wire.receipt(0, KIND_SUCCEEDED),
            calls: 0,
        };
        let query = ReconcileRun {
            request_id: "race".into(),
            run_id: original.id.clone(),
            expected_revision: original.revision,
        };
        let view = core
            .execution_reconcile_run(&caller(&s), NOW, &query, &mut reader)
            .unwrap();
        assert!(view.queried && view.reason.is_some());
        assert_eq!(
            view.run.state,
            if change_target {
                RUN_UNKNOWN
            } else {
                RUN_ACCEPTED
            }
        );
        assert_eq!(view.run, run(&core, &s, &t));
        assert_eq!(
            core.execution_receipts(&original.id).unwrap().len(),
            usize::from(!change_target)
        );
        assert_eq!(reader.calls, 1);
        assert_eq!(wire.counts(), [1; 4]);
    }
}

// The service exits while the port has the single reserved answer.
struct AnswerDuringExit {
    peer: Core,
    calls: Vec<ApprovalAnswerRequest>,
}

impl ExecutionPort for AnswerDuringExit {
    fn answer_approval(&mut self, req: &ApprovalAnswerRequest) -> AnswerAck {
        self.calls.push(req.clone());
        self.peer
            .execution_advance_route_generation(&req.route_id)
            .unwrap();
        AnswerAck::Resolved
    }
    fn acquire(&mut self, _: &AcquireRequest) -> Option<Lease> {
        panic!("unexpected acquisition")
    }
    fn start(&mut self, _: &Lease, _: &StartRequest) -> StartAck {
        panic!("unexpected start")
    }
    fn send(&mut self, _: &Lease, _: &SendRequest) -> SendAck {
        panic!("unexpected send")
    }
    fn release(&mut self, _: &Lease) {
        panic!("unexpected release")
    }
    fn stop(&mut self, _: &StopRequest) -> StopAck {
        panic!("unexpected stop")
    }
    fn return_result(&mut self, _: &ToolReturnRequest) -> ReturnAck {
        panic!("unexpected return")
    }
}

#[test]
fn lost_answer_cannot_be_replayed_into_another_generation() {
    let db = Scratch::new();
    let mut core = db.open();
    let s = user("pending");
    let mut wire = Wire {
        acknowledge: true,
        ..Wire::default()
    };
    let (t, r) = start(&mut core, &mut wire, &s);
    let a = core
        .execution_record_run_approval(NOW, &pending(&t, &r))
        .unwrap();
    let answer = deny(&a);
    let mut port = AnswerDuringExit {
        peer: db.open(),
        calls: vec![],
    };
    let result = core
        .execution_answer_approval(&caller(&s), NOW, &answer, &mut port)
        .unwrap();
    assert_eq!(result.approval.state, APPROVAL_UNKNOWN);
    drop(core);
    let core = db.open();
    let replay = core
        .execution_answer_approval(&caller(&s), NOW, &answer, &mut port)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.approval, result.approval);
    let retry = AnswerRunApproval {
        request_id: "retry".into(),
        ..deny(&result.approval)
    };
    assert_eq!(
        core.execution_answer_approval(&caller(&s), NOW, &retry, &mut port)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(port.calls.len(), 1);
    assert_eq!(port.calls[0].decision, DECISION_DENY);
    assert_eq!(port.calls[0].run_id, r.id);
    assert_eq!(run(&core, &s, &t), r);
    assert_eq!(wire.counts(), [1; 4]);
}
