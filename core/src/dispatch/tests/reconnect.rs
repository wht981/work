use super::super::{
    store, AnswerAck, APPROVAL_RESOLVED, DECISION_ALLOW, DECISION_DENY, KIND_FAILED,
};
use super::{
    caller, granted_scope, obs_for, setup_accepted_with_approval, submit_req, MockExec, NOW,
};
use crate::Core;
use handoff::api::code;
use handoff::api::execution::{AnswerRunApproval, RunApproval, StopRun};

fn answer(approval: &RunApproval) -> AnswerRunApproval {
    AnswerRunApproval {
        request_id: "answer".into(),
        approval_id: approval.id.clone(),
        expected_revision: approval.revision,
        decision: DECISION_ALLOW.into(),
    }
}

#[test]
fn reconnect_cannot_reinstate_old_approval_or_stop_authority() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let (run, approval) = setup_accepted_with_approval(&mut core, &c);
    assert_eq!(
        core.execution_advance_route_generation("route-1").unwrap(),
        2
    );
    core.execution_register_route_generation("route-1", 2)
        .unwrap();
    let old = core.execution_register_route_generation("route-1", 1);
    let mut port = MockExec::ready();
    let stop = StopRun {
        run_id: run.id,
        expected_revision: run.revision,
        request_id: "stop".into(),
    };
    let stopped = core.execution_stop_run(&c, NOW, &stop, &mut port);
    let answered = core.execution_answer_approval(&c, NOW, &answer(&approval), &mut port);
    assert_eq!(port.external_calls(), 0);
    assert_eq!(old.unwrap_err().code, code::REVISION_MISMATCH);
    assert_eq!(answered.unwrap_err().code, code::TARGET_MISMATCH);
    assert_eq!(stopped.unwrap_err().code, code::TARGET_MISMATCH);
    assert_eq!(store::generation(&core.db, "route-1").unwrap(), Some(2));
}

#[test]
fn stale_or_missing_generation_cannot_spend_or_acquire() {
    for missing in [false, true] {
        let mut core = Core::memory().unwrap();
        let c = caller();
        let grant = granted_scope(&mut core, &c, "s", "send", "route-1");
        if missing {
            core.db
                .execute("DELETE FROM dispatch_generation", [])
                .unwrap();
        } else {
            core.execution_advance_route_generation("route-1").unwrap();
        }
        let mut port = MockExec::ready();
        let result = core.execution_submit_run(&c, NOW, &submit_req("s", "k"), &mut port);
        assert_eq!(port.external_calls(), 0);
        assert_eq!(result.unwrap_err().code, code::REVISION_MISMATCH);
        assert!(store::grant(&core.db, &grant.id)
            .unwrap()
            .unwrap()
            .spent_by
            .is_none());
        assert!(store::request(&core.db, "k").unwrap().is_none());
    }
}

#[test]
fn terminal_or_changed_target_never_answers_pending_approval() {
    for terminal in [false, true] {
        let mut core = Core::memory().unwrap();
        let c = caller();
        let (run, approval) = setup_accepted_with_approval(&mut core, &c);
        if terminal {
            core.execution_observe_receipt(NOW, &obs_for(&run, "end", KIND_FAILED))
                .unwrap();
        } else {
            core.execution_set_target_version(super::TARGET, "D")
                .unwrap();
        }
        let mut port = MockExec::ready();
        let result = core.execution_answer_approval(&c, NOW, &answer(&approval), &mut port);
        assert_eq!(port.answer_calls, 0);
        assert!(result.is_err());
        assert!(store::request(&core.db, "answer").unwrap().is_none());
        assert!(store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
        core.execution_resolve_approval_externally(NOW, &approval.id, DECISION_DENY)
            .unwrap();
        assert_eq!(
            store::run(&core.db, &run.id).unwrap().unwrap().writer_held,
            !terminal
        );
    }
}

#[test]
fn external_resolution_during_answer_wins_over_late_ack() {
    for ack in [AnswerAck::Resolved, AnswerAck::Rejected, AnswerAck::Unknown] {
        let path = super::temp_dispatch_db("answer");
        let mut core = Core::open(&path).unwrap();
        let c = caller();
        let (_, approval) = setup_accepted_with_approval(&mut core, &c);
        let req = answer(&approval);
        let mut port = MockExec::ready();
        let peer = Core::open(&path).unwrap();
        let id = approval.id.clone();
        port.on_answer = Some(Box::new(move || {
            peer.execution_resolve_approval_externally(NOW, &id, DECISION_DENY)
                .unwrap();
        }));
        port.answer_ack = Some(ack);
        let view = core
            .execution_answer_approval(&c, NOW, &req, &mut port)
            .unwrap();
        assert_eq!(view.approval.state, APPROVAL_RESOLVED);
        assert_eq!(view.approval.revision, 3);
        let row = store::approval(&core.db, &approval.id).unwrap().unwrap();
        assert_eq!(row.decision.as_deref(), Some(DECISION_DENY));
        let replay = core
            .execution_answer_approval(&c, NOW, &req, &mut port)
            .unwrap();
        assert!(replay.replayed);
        assert_eq!(replay.approval, view.approval);
        assert_eq!(port.answer_calls, 1);
        drop(core);
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn missing_generation_never_falls_back_to_frozen_authority() {
    let mut core = Core::memory().unwrap();
    let (c, run) = super::unknown_with_read(&mut core);
    core.db
        .execute("DELETE FROM dispatch_generation", [])
        .unwrap();
    let mut rec = super::MockRec {
        capable: true,
        ..Default::default()
    };
    let query = super::reconcile_req("q", run.revision, &run.id);
    let result = core.execution_reconcile_run(&c, NOW, &query, &mut rec);
    assert_eq!(result.unwrap_err().code, code::REVISION_MISMATCH);
    assert_eq!(rec.lookup_calls, 0);

    let mut core = Core::memory().unwrap();
    let (a, approval) = setup_accepted_with_approval(&mut core, &c);
    core.db
        .execute("DELETE FROM dispatch_generation", [])
        .unwrap();
    let mut port = MockExec::ready();
    let stop = StopRun {
        run_id: a.id.clone(),
        expected_revision: a.revision,
        request_id: "stop".into(),
    };
    assert!(core.execution_stop_run(&c, NOW, &stop, &mut port).is_err());
    assert!(core
        .execution_answer_approval(&c, NOW, &answer(&approval), &mut port)
        .is_err());
    assert!(core
        .execution_record_waiting_call("call", &a.id, "route-1", 1)
        .is_err());
    assert_eq!(port.external_calls(), 0);
}

#[test]
fn generation_exhaustion_never_wraps_or_reactivates_an_old_writer() {
    let core = Core::memory().unwrap();
    assert!(core.execution_advance_route_generation(" ").is_err());
    core.execution_register_route_generation("route-1", i64::MAX)
        .unwrap();
    assert!(core.execution_advance_route_generation("route-1").is_err());
    assert_eq!(
        store::generation(&core.db, "route-1").unwrap(),
        Some(i64::MAX)
    );
}

#[test]
fn v6_j09_reject() {
    use super::super::{KIND_INTERRUPTED, KIND_SUCCEEDED, RUN_ACCEPTED};
    let path = super::temp_dispatch_db("stop-reopen");
    let mut core = Core::open(&path).unwrap();
    let c = caller();
    let (run, approval) = setup_accepted_with_approval(&mut core, &c);
    let next = granted_scope(&mut core, &c, "next", "send", "route-1");
    let stop = StopRun {
        request_id: "stop".into(),
        run_id: run.id.clone(),
        expected_revision: run.revision,
    };
    let mut port = MockExec::ready();
    let view = core.execution_stop_run(&c, NOW, &stop, &mut port).unwrap();
    assert_eq!(view.stop.state, "confirmed");
    assert_eq!(port.stops[0].run_id, run.id);
    drop(core);

    let core = Core::open(&path).unwrap();
    assert!(
        core.execution_stop_run(&c, NOW, &stop, &mut port)
            .unwrap()
            .replayed
    );
    assert_eq!(port.stop_calls, 1);
    let accepted = store::run(&core.db, &run.id).unwrap().unwrap();
    assert_eq!(accepted.state, RUN_ACCEPTED);
    assert!(accepted.writer_held);
    let end = obs_for(&run, "end", KIND_SUCCEEDED);
    let mut wrong = end.clone();
    wrong.account_id = "other".into();
    let events = core.execution_events().unwrap();
    assert!(
        !core
            .execution_observe_receipt(NOW, &wrong)
            .unwrap()
            .recorded
    );
    assert_eq!(store::run(&core.db, &run.id).unwrap().unwrap(), accepted);
    assert_eq!(core.execution_events().unwrap(), events);

    // The stop ACK cannot preempt natural completion. Neither a duplicate
    // nor a late interruption can resolve the outstanding approval.
    assert!(core.execution_observe_receipt(NOW, &end).unwrap().recorded);
    let events = core.execution_events().unwrap();
    drop(core);
    let core = Core::open(&path).unwrap();
    for late in [end, obs_for(&run, "late-stop", KIND_INTERRUPTED)] {
        assert!(!core.execution_observe_receipt(NOW, &late).unwrap().recorded);
    }
    assert_eq!(core.execution_events().unwrap(), events);
    assert_eq!(core.execution_receipts(&run.id).unwrap().len(), 2);
    let terminal = store::run(&core.db, &run.id).unwrap().unwrap();
    assert_eq!(terminal.state, KIND_SUCCEEDED);
    assert_eq!(terminal.revision, run.revision + 1);
    assert!(terminal.writer_held);

    let peer = Core::open(&path).unwrap();
    let req = submit_req("next", "take");
    let err = peer
        .execution_submit_run(&c, NOW, &req, &mut port)
        .unwrap_err();
    assert_eq!(err.code, code::WRITE_LOCK_HELD);
    assert!(store::grant(&peer.db, &next.id)
        .unwrap()
        .unwrap()
        .spent_by
        .is_none());
    assert_eq!((port.acquire_calls, port.send_calls), (0, 0));
    core.execution_resolve_approval_externally(NOW, &approval.id, DECISION_DENY)
        .unwrap();
    let new = peer.execution_submit_run(&c, NOW, &req, &mut port).unwrap();
    assert_ne!(new.run.id, run.id);
    assert_eq!(
        (port.acquire_calls, port.send_calls, port.release_calls),
        (1, 1, 1)
    );
    assert!(
        store::run(&core.db, &new.run.id)
            .unwrap()
            .unwrap()
            .writer_held
    );
    assert!(!store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
    drop(peer);
    drop(core);
    std::fs::remove_file(path).unwrap();
}
