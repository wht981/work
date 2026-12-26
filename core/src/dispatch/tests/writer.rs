use super::super::{
    store, ChatRunLinkMeta, ExecutionEvent, SendAck, KIND_ACCEPTED, KIND_NOT_SENT, KIND_SUCCEEDED,
    RUN_NOT_SENT, RUN_UNKNOWN,
};
use super::{
    caller, granted_scope, obs_for, reconcile_req, submit_lost, submit_req, MockExec, MockRec, EXP,
    NOW,
};
use crate::Core;
use handoff::api::code;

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
        let facts = || -> (i64, i64, i64) {
            core.db
                .query_row(
                    "SELECT (SELECT count(*) FROM dispatch_run),
                        (SELECT count(*) FROM compose_attempt_link), remaining
                 FROM dispatch_budget_pool WHERE pool_id='pool'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap()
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
