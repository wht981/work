use super::super::{store, ExecutionEvent, SendAck, KIND_ACCEPTED, RUN_ACCEPTED, RUN_UNKNOWN};
use super::{
    granted_scope, obs_at, reconcile_req, submit_lost, submit_req, unknown_with_read, MockExec,
    MockRec, NOW,
};
use crate::Core;
use handoff::api::code;

#[test]
fn send_b_cannot_record_a_receipt_for_existing_a() {
    let mut core = Core::memory().unwrap();
    let (caller, a) = unknown_with_read(&mut core);
    granted_scope(&mut core, &caller, "s2", "review", "route-2");
    let req = submit_req("s2", "send-b");
    let foreign = obs_at(&a, "route-1", "ack-a", KIND_ACCEPTED);
    let mut port = MockExec::ready();
    port.send_ack = Some(SendAck::Observed(foreign.clone()));

    let original = store::run(&core.db, &a.id).unwrap().unwrap();
    let before = core.execution_events().unwrap().len();
    let b = core
        .execution_submit_run(&caller, NOW, &req, &mut port)
        .unwrap()
        .run;
    assert_ne!(a.id, b.id);
    assert_eq!(b.state, RUN_UNKNOWN);
    assert_eq!(b.revision, 1);
    assert!(store::run(&core.db, &b.id).unwrap().unwrap().writer_held);
    let events = core.execution_events().unwrap();
    let mut changes = 0;
    for event in &events[before..] {
        match event {
            ExecutionEvent::RunChanged(change) => {
                changes += 1;
                assert_eq!(change.run_id, b.id);
                assert_eq!(change.state, RUN_UNKNOWN);
                assert!(change.receipt_id.is_none());
            }
            ExecutionEvent::ReceiptRecorded(_) => panic!("a foreign receipt was emitted"),
            _ => {}
        }
    }
    assert_eq!(changes, 1);
    assert_eq!(store::run(&core.db, &a.id).unwrap().unwrap(), original);
    assert_eq!(core.execution_receipts(&a.id).unwrap().len(), 0);
    assert!(core.execution_receipts(&b.id).unwrap().is_empty());
    let replay = core
        .execution_submit_run(&caller, NOW, &req, &mut port)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.run, b);
    assert_eq!(events, core.execution_events().unwrap());
    assert_eq!(
        (
            port.acquire_calls,
            port.start_calls,
            port.send_calls,
            port.release_calls
        ),
        (1, 1, 1, 1)
    );

    // The same proof is valid for A when independently observed.
    assert!(
        core.execution_observe_receipt(NOW, &foreign)
            .unwrap()
            .recorded
    );
    assert!(
        !core
            .execution_observe_receipt(NOW, &foreign)
            .unwrap()
            .recorded
    );
    assert_eq!(core.execution_receipts(&a.id).unwrap().len(), 1);
}

#[test]
fn lookup_a_cannot_record_a_receipt_for_existing_b() {
    let mut core = Core::memory().unwrap();
    let (caller, a) = unknown_with_read(&mut core);
    granted_scope(&mut core, &caller, "s2", "review", "route-2");
    let b = submit_lost(&mut core, &caller, "s2", "send-b");
    let mut port = MockRec {
        capable: true,
        lookup_result: Some(obs_at(&b, "route-2", "ack-b", KIND_ACCEPTED)),
        ..Default::default()
    };
    let q = reconcile_req("query-a", a.revision, &a.id);
    let original = store::run(&core.db, &b.id).unwrap().unwrap();
    let expected = store::run(&core.db, &a.id).unwrap().unwrap();
    let before = core.execution_events().unwrap();
    let first = core
        .execution_reconcile_run(&caller, NOW, &q, &mut port)
        .unwrap();
    assert!(first.queried);
    assert_eq!(first.run, a);
    assert_eq!(store::run(&core.db, &a.id).unwrap().unwrap(), expected);
    assert_eq!(store::run(&core.db, &b.id).unwrap().unwrap(), original);
    assert_eq!(core.execution_receipts(&b.id).unwrap().len(), 0);
    assert!(core.execution_receipts(&a.id).unwrap().is_empty());
    assert_eq!(core.execution_events().unwrap(), before);
    let replay = core
        .execution_reconcile_run(&caller, NOW, &q, &mut port)
        .unwrap();
    assert!(replay.replayed && !replay.queried);
    assert_eq!(replay.run, a);
    assert_eq!(port.lookup_calls, 1);

    // The exact proof is accepted once under a new query directed at B.
    let qb = reconcile_req("query-b", b.revision, &b.id);
    let matched = core
        .execution_reconcile_run(&caller, NOW, &qb, &mut port)
        .unwrap();
    assert!(matched.queried);
    assert_eq!(matched.run.id, b.id);
    assert_eq!(matched.run.state, RUN_ACCEPTED);
    assert_eq!(core.execution_receipts(&b.id).unwrap().len(), 1);
    assert_eq!(port.lookup_calls, 2);
}

#[test]
fn revoked_grant_still_allows_late_evidence_but_no_external_actions() {
    let mut core = Core::memory().unwrap();
    let (who, a) = unknown_with_read(&mut core);
    let grant = store::grant(&core.db, &a.grant_id).unwrap().unwrap();
    core.execution_revoke_grant(
        &who,
        NOW,
        &handoff::api::execution::RevokeExecutionGrant {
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
    let q = reconcile_req("after-revoke", a.revision, &a.id);
    assert_eq!(
        core.execution_reconcile_run(&who, NOW, &q, &mut rec)
            .unwrap_err()
            .code,
        code::AUTHORIZATION_WITHDRAWN
    );
    assert_eq!(rec.lookup_calls, 0);
    let mut port = MockExec::ready();
    assert_eq!(
        core.execution_submit_run(&who, NOW, &submit_req("s1", "sub-1"), &mut port)
            .unwrap_err()
            .code,
        code::AUTHORIZATION_WITHDRAWN
    );
    assert_eq!(port.external_calls(), 0);
    let mut old = super::obs_for(&a, "late", KIND_ACCEPTED);
    old.generation = 0;
    assert!(!core.execution_observe_receipt(NOW, &old).unwrap().recorded);
    old.generation = 1;
    assert!(core.execution_observe_receipt(NOW, &old).unwrap().recorded);
    assert!(
        store::grant(&core.db, &a.grant_id)
            .unwrap()
            .unwrap()
            .revoked
    );
}

#[test]
fn lookup_storage_failure_retains_writer_and_does_not_repeat_queries() {
    let mut core = Core::memory().unwrap();
    let (who, a) = unknown_with_read(&mut core);
    let mut rec = MockRec {
        capable: true,
        lookup_result: Some(super::obs_for(&a, "match", KIND_ACCEPTED)),
        ..Default::default()
    };
    let q = reconcile_req("lookup", a.revision, &a.id);
    let events = core.execution_events().unwrap();
    let before = store::run(&core.db, &a.id).unwrap().unwrap();
    core.db
        .execute_batch(
            "CREATE TEMP TRIGGER fail_write BEFORE INSERT ON dispatch_receipt
         BEGIN SELECT RAISE(ABORT, 'probe failure'); END;",
        )
        .unwrap();
    assert_eq!(
        core.execution_reconcile_run(&who, NOW, &q, &mut rec)
            .unwrap_err()
            .code,
        code::TEMPORARILY_UNAVAILABLE
    );
    core.db.execute_batch("DROP TRIGGER fail_write;").unwrap();
    assert!(core.execution_receipts(&a.id).unwrap().is_empty());
    assert_eq!(store::run(&core.db, &a.id).unwrap().unwrap(), before);
    assert_eq!(events, core.execution_events().unwrap());
    assert!(store::run(&core.db, &a.id).unwrap().unwrap().writer_held);
    assert_eq!(
        core.execution_reconcile_run(&who, NOW, &q, &mut rec)
            .unwrap_err()
            .code,
        code::OUTCOME_UNCERTAIN
    );
    assert_eq!(rec.lookup_calls, 1);
    let fresh = reconcile_req("fresh", a.revision, &a.id);
    assert_eq!(
        core.execution_reconcile_run(&who, NOW, &fresh, &mut rec)
            .unwrap_err()
            .code,
        code::OUTCOME_UNCERTAIN
    );
    assert_eq!(rec.lookup_calls, 1);
    // A pending lookup does not prevent an independent, late proof.
    assert!(
        core.execution_observe_receipt(NOW, rec.lookup_result.as_ref().unwrap())
            .unwrap()
            .recorded
    );
}

#[test]
fn send_receipt_event_failure_rolls_back_observation_but_never_resends() {
    let mut core = Core::memory().unwrap();
    let who = super::caller();
    granted_scope(&mut core, &who, "s1", "edit", "route-1");
    let req = submit_req("s1", "once");
    let mut port = MockExec::ready();
    port.send_accept = true;
    // Fail after inserting the receipt and updating the Run, before commit.
    core.db
        .execute_batch(
            "CREATE TEMP TRIGGER fail_event BEFORE INSERT ON dispatch_event
         WHEN NEW.kind = 'ReceiptRecorded'
         BEGIN SELECT RAISE(ABORT, 'probe failure'); END;",
        )
        .unwrap();
    assert_eq!(
        core.execution_submit_run(&who, NOW, &req, &mut port)
            .unwrap_err()
            .code,
        code::TEMPORARILY_UNAVAILABLE
    );
    core.db.execute_batch("DROP TRIGGER fail_event;").unwrap();
    let replay = core
        .execution_submit_run(&who, NOW, &req, &mut port)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.run.state, RUN_UNKNOWN);
    assert_eq!(replay.run.revision, 1);
    let id = &replay.run.id;
    assert!(store::run(&core.db, id).unwrap().unwrap().writer_held);
    assert!(core.execution_receipts(id).unwrap().is_empty());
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

#[test]
fn bound_native_attempt_cannot_be_replaced_by_a_new_event() {
    let mut core = Core::memory().unwrap();
    let who = super::caller();
    let a = super::accepted_setup(&mut core, &who, "s1", "route-1");
    let before = store::run(&core.db, &a.id).unwrap().unwrap();
    let events = core.execution_events().unwrap();
    let receipts = core.execution_receipts(&a.id).unwrap();
    let mut good = super::obs_for(&a, "finish", super::KIND_SUCCEEDED);
    good.run_revision = Some(a.revision);
    for wrong in ["previous-turn", "  "] {
        let mut late = good.clone();
        late.native_run_id = Some(wrong.into());
        let outcome = core.execution_observe_receipt(NOW, &late).unwrap();
        let after = store::run(&core.db, &a.id).unwrap().unwrap();
        assert!(
            !outcome.recorded,
            "wrong attempt accepted: state={} native={:?} writer={}",
            after.state, after.native_run_id, after.writer_held
        );
        assert!(after.writer_held);
        assert_eq!(before, after);
        assert_eq!(events, core.execution_events().unwrap());
        assert_eq!(receipts, core.execution_receipts(&a.id).unwrap());
    }
    // A conflicting event did not consume the genuine event key.
    assert!(core.execution_observe_receipt(NOW, &good).unwrap().recorded);
    assert!(!store::run(&core.db, &a.id).unwrap().unwrap().writer_held);
}

#[test]
fn missing_optional_native_id_allows_late_binding_and_never_erases_it() {
    let mut core = Core::memory().unwrap();
    let (_, a) = unknown_with_read(&mut core);
    let mut accept = super::obs_for(&a, "accepted", KIND_ACCEPTED);
    accept.native_run_id = Some(" ".into());
    assert!(
        !core
            .execution_observe_receipt(NOW, &accept)
            .unwrap()
            .recorded
    );
    accept.native_run_id = None;
    let accepted = core
        .execution_observe_receipt(NOW, &accept)
        .unwrap()
        .run
        .unwrap();
    assert!(accepted.native_run_id.is_none());
    let progress = super::obs_for(&a, "progress", super::super::KIND_PROGRESS);
    let bound = core
        .execution_observe_receipt(NOW, &progress)
        .unwrap()
        .run
        .unwrap();
    assert_eq!(bound.native_run_id, progress.native_run_id);
    let mut finish = super::obs_for(&a, "finish", super::KIND_SUCCEEDED);
    finish.native_run_id = None;
    let done = core
        .execution_observe_receipt(NOW, &finish)
        .unwrap()
        .run
        .unwrap();
    assert_eq!(done.native_run_id, progress.native_run_id);
    assert_eq!(done.state, super::KIND_SUCCEEDED);
}

mod controls {
    use super::*;
    use crate::dispatch::{DispatchCaller, RunApprovalObservation};
    use handoff::api::execution::{AnswerRunApproval, RevokeExecutionGrant, Run, StopRun};

    fn controls(core: &mut Core) -> (DispatchCaller, Run, AnswerRunApproval, StopRun) {
        let (who, run) = unknown_with_read(core);
        let accepted = core
            .execution_observe_receipt(NOW, &super::super::obs_for(&run, "accepted", KIND_ACCEPTED))
            .unwrap()
            .run
            .unwrap();
        let approval = core
            .execution_record_run_approval(
                NOW,
                &RunApprovalObservation {
                    run_id: run.id.clone(),
                    scope_id: run.scope_id,
                    route_id: "route-1".into(),
                    generation: 1,
                    item_id: "tool".into(),
                    native_approval_id: "7".into(),
                    expires_at: super::super::EXP.into(),
                },
            )
            .unwrap();
        let answer = AnswerRunApproval {
            request_id: "answer".into(),
            approval_id: approval.id,
            expected_revision: approval.revision,
            decision: "allow".into(),
        };
        let stop = StopRun {
            request_id: "stop".into(),
            run_id: run.id,
            expected_revision: accepted.revision,
        };
        (who, accepted, answer, stop)
    }

    #[test]
    fn v5_j10_normal() {
        let mut core = Core::memory().unwrap();
        let (who, run, answer, stop) = controls(&mut core);
        let mut port = MockExec::ready();
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        let q = reconcile_req("q", run.revision, &run.id);
        assert!(
            !core
                .execution_reconcile_run(&who, NOW, &q, &mut rec)
                .unwrap()
                .queried
        );
        for replay in [false, true] {
            let a = core
                .execution_answer_approval(&who, NOW, &answer, &mut port)
                .unwrap();
            let b = core
                .execution_stop_run(&who, NOW, &stop, &mut port)
                .unwrap();
            assert_eq!((a.replayed, b.replayed), (replay, replay));
            assert_eq!(
                (a.approval.run_id, b.stop.run_id),
                (run.id.clone(), run.id.clone())
            );
        }
        let viewer = DispatchCaller::new("srcA", "user", "acct", "prof", &["read"]);
        for other in [viewer, who.clone().as_manager()] {
            assert_eq!(
                core.execution_answer_approval(&other, NOW, &answer, &mut port)
                    .unwrap_err()
                    .code,
                code::NOT_PERMITTED
            );
            assert_eq!(
                core.execution_stop_run(&other, NOW, &stop, &mut port)
                    .unwrap_err()
                    .code,
                code::NOT_PERMITTED
            );
        }
        assert_eq!(
            (
                port.answer_calls,
                port.stop_calls,
                port.external_calls(),
                rec.lookup_calls
            ),
            (1, 1, 2, 0)
        );
    }

    #[test]
    fn v5_j10_reject() {
        for cached in [false, true] {
            let mut core = Core::memory().unwrap();
            let (who, run, answer, stop) = controls(&mut core);
            let q = reconcile_req("q", run.revision, &run.id);
            let mut rec = MockRec {
                capable: true,
                ..Default::default()
            };
            if cached {
                let mut initial = MockExec::ready();
                core.execution_answer_approval(&who, NOW, &answer, &mut initial)
                    .unwrap();
                core.execution_stop_run(&who, NOW, &stop, &mut initial)
                    .unwrap();
                core.execution_reconcile_run(&who, NOW, &q, &mut rec)
                    .unwrap();
                assert_eq!((initial.answer_calls, initial.stop_calls), (1, 1));
            }
            let grant = store::grant(&core.db, &run.grant_id).unwrap().unwrap();
            core.execution_revoke_grant(
                &who,
                NOW,
                &RevokeExecutionGrant {
                    request_id: "withdraw".into(),
                    grant_id: grant.id,
                    expected_revision: grant.revision,
                },
            )
            .unwrap();
            let before = core.execution_events().unwrap();
            let mut port = MockExec::ready();
            for _ in 0..2 {
                let answer_result = core.execution_answer_approval(&who, NOW, &answer, &mut port);
                let stop_result = core.execution_stop_run(&who, NOW, &stop, &mut port);
                let query = core.execution_reconcile_run(&who, NOW, &q, &mut rec);
                let send =
                    core.execution_submit_run(&who, NOW, &submit_req("s1", "sub-1"), &mut port);
                assert_eq!(
                    (port.external_calls(), port.release_calls, rec.lookup_calls),
                    (0, 0, 0),
                    "cached={cached}"
                );
                for error in [
                    answer_result.unwrap_err(),
                    stop_result.unwrap_err(),
                    query.unwrap_err(),
                    send.unwrap_err(),
                ] {
                    assert_eq!(error.code, code::AUTHORIZATION_WITHDRAWN);
                }
            }
            assert_eq!(before, core.execution_events().unwrap());
            assert!(store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
            for id in ["answer", "stop", "q"] {
                assert_eq!(store::request(&core.db, id).unwrap().is_some(), cached);
            }
        }
    }
}
