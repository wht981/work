use super::super::{
    store, AcquireRequest, AnswerAck, ApprovalAnswerRequest, ExecutionEvent, ExecutionPort, Lease,
    ReturnAck, SendAck, SendRequest, StartAck, StartRequest, StopAck, StopRequest,
    ToolReturnRequest, KIND_ACCEPTED, KIND_NOT_SENT, RUN_ACCEPTED, RUN_NOT_SENT, RUN_UNKNOWN,
};
use super::{
    caller, granted_scope, obs_for, reconcile_req, submit_lost, submit_req, temp_dispatch_db,
    MockExec, MockRec, EXP, NOW,
};
use crate::Core;
use handoff::api::code;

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

#[test]
fn v6_j08_normal() {
    let path = temp_dispatch_db("zero-proof");
    let c = caller();
    let req = submit_req("s", "once");
    let mut core = Core::open(&path).unwrap();
    granted_scope(&mut core, &c, "s", "send", "route-1");
    let mut refused = MockExec::default();
    let run = core
        .execution_submit_run(&c, NOW, &req, &mut refused)
        .unwrap()
        .run;
    assert_eq!(
        (
            refused.acquire_calls,
            refused.start_calls,
            refused.send_calls
        ),
        (1, 0, 0)
    );
    drop(core);

    let core = Core::open(&path).unwrap();
    let mut live = MockExec::ready();
    let replay = core.execution_submit_run(&c, NOW, &req, &mut live).unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.run, run);
    assert_eq!(run.state, RUN_NOT_SENT);
    let receipts = core.execution_receipts(&run.id).unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].evidence_id, "acquire-failed");
    assert!(!store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
    core.execution_register_read_grant("read", "srcA", "acct", "prof", EXP)
        .unwrap();
    let mut rec = MockRec {
        capable: true,
        ..Default::default()
    };
    let view = core
        .execution_reconcile_run(
            &c,
            NOW,
            &reconcile_req("q", run.revision, &run.id),
            &mut rec,
        )
        .unwrap();
    assert_eq!(view.run, run);
    assert!(!view.queried);
    assert_eq!((rec.lookup_calls, live.external_calls()), (0, 0));
    drop(core);
    std::fs::remove_file(path).unwrap();
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Interruption {
    BeforeRegistration,
    Registered,
    Written,
    BeforeReceipt,
}

fn interrupt_submission(core: &Core, cut: Interruption, port: &mut MockExec) {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    match cut {
        Interruption::BeforeRegistration => core
            .db
            .execute_batch(
                "CREATE TEMP TRIGGER cut BEFORE INSERT ON dispatch_run
             BEGIN SELECT RAISE(ABORT,'no-registration'); END;",
            )
            .unwrap(),
        Interruption::Registered => port.on_acquire = Some(|_| panic!("registered")),
        Interruption::Written => port.on_send = Some(Box::new(|| panic!("written"))),
        Interruption::BeforeReceipt => {
            port.send_accept = true;
            core.db
                .execute_batch(
                    "CREATE TEMP TRIGGER cut BEFORE INSERT ON dispatch_receipt
                 BEGIN SELECT RAISE(ABORT,'no-receipt'); END;",
                )
                .unwrap();
        }
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        core.execution_submit_run(&caller(), NOW, &submit_req("s", "once"), port)
    }));
    match cut {
        Interruption::BeforeRegistration => assert!(result
            .unwrap()
            .unwrap_err()
            .reason
            .contains("no-registration")),
        Interruption::BeforeReceipt => {
            assert!(result.unwrap().unwrap_err().reason.contains("no-receipt"))
        }
        Interruption::Registered => assert_eq!(
            result.unwrap_err().downcast_ref::<&str>(),
            Some(&"registered")
        ),
        Interruption::Written => {
            assert_eq!(result.unwrap_err().downcast_ref::<&str>(), Some(&"written"))
        }
    }
}

#[test]
fn v6_j08_reject() {
    use Interruption::*;
    for (cut, counts) in [
        (BeforeRegistration, (0, 0, 0, 0)),
        (Registered, (1, 0, 0, 0)),
        (Written, (1, 1, 1, 1)),
        (BeforeReceipt, (1, 1, 1, 1)),
    ] {
        let path = temp_dispatch_db("interrupted");
        let mut core = Core::open(&path).unwrap();
        let c = caller();
        let grant = granted_scope(&mut core, &c, "s", "send", "route-1");
        granted_scope(&mut core, &c, "next", "edit", "route-1");
        core.execution_set_scope_limit("s", 1).unwrap();
        core.execution_register_read_grant("read", "srcA", "acct", "prof", EXP)
            .unwrap();
        let mut port = MockExec::ready();
        interrupt_submission(&core, cut, &mut port);
        drop(core);
        let core = Core::open(&path).unwrap();
        let view = core
            .execution_read_run(
                &c,
                &handoff::api::execution::ReadRun {
                    request_id: Some("once".into()),
                    run_id: None,
                    message_id: None,
                },
            )
            .unwrap();
        let spent = store::grant(&core.db, &grant.id).unwrap().unwrap().spent_by;
        if cut == BeforeRegistration {
            // An aborted insert has no attempt, not a fabricated not_sent Run.
            assert!(view.runs.is_empty());
            assert!(spent.is_none());
            assert!(store::request(&core.db, "once").unwrap().is_none());
            assert_eq!(store::scope_limit(&core.db, "s").unwrap(), Some(1));
            assert!(!store::writer_by_route(&core.db, "srcA", "acct", "prof", "route-1").unwrap());
        } else {
            assert_eq!(view.runs.len(), 1);
            let run = &view.runs[0];
            assert_eq!(spent.as_ref(), Some(&run.id));
            assert_eq!(store::scope_limit(&core.db, "s").unwrap(), Some(0));
            assert_eq!((run.state.as_str(), run.revision), (RUN_UNKNOWN, 1));
            assert!(core.execution_receipts(&run.id).unwrap().is_empty());
            let replay = core
                .execution_submit_run(&c, NOW, &submit_req("s", "once"), &mut port)
                .unwrap();
            assert!(replay.replayed);
            assert_eq!(&replay.run, run);
            let mut rec = MockRec {
                capable: true,
                ..Default::default()
            };
            let q = reconcile_req("only", 1, &run.id);
            let missing = core.execution_reconcile_run(&c, NOW, &q, &mut rec).unwrap();
            assert!(missing.queried);
            assert_eq!(&missing.run, run);
            assert!(
                core.execution_reconcile_run(&c, NOW, &q, &mut rec)
                    .unwrap()
                    .replayed
            );
            assert_eq!(rec.lookup_calls, 1);
            let err = core
                .execution_submit_run(&c, NOW, &submit_req("next", "take"), &mut port)
                .unwrap_err();
            assert_eq!(err.code, code::WRITE_LOCK_HELD);
            assert!(store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
        }
        assert_eq!(
            (
                port.acquire_calls,
                port.start_calls,
                port.send_calls,
                port.release_calls
            ),
            counts,
            "{cut:?}"
        );
        drop(core);
        std::fs::remove_file(path).unwrap();
    }
}

fn registered_chat(
    path: &std::path::Path,
) -> (
    crate::compose::SessionPrincipal,
    crate::chat::SendRequest,
    String,
    i64,
    MockExec,
) {
    use super::receipts::chat_recovery::{approved_turn, CLOCK};
    use std::panic::{catch_unwind, AssertUnwindSafe};
    let mut core = Core::open(path).unwrap();
    let (s, req, route, selection) = approved_turn(&mut core);
    let mut exec = MockExec::ready();
    exec.on_acquire = Some(|_| panic!("registered"));
    let stopped = catch_unwind(AssertUnwindSafe(|| {
        core.with_chat(&s, CLOCK, Some(&mut exec), None, |chat| {
            chat.send_message(&s.chat_auth(), &req)
        })
    }));
    assert_eq!(
        stopped.unwrap_err().downcast_ref::<&str>(),
        Some(&"registered")
    );
    assert_eq!(
        (exec.acquire_calls, exec.start_calls, exec.send_calls),
        (1, 0, 0)
    );
    (s, req, route, selection, exec)
}

// Dispatch owns the durable zero-send proof. Drive its query through the
// original Chat so the test also covers the request-to-Run mapping.
#[test]
fn v6_j08_zero_proof_reopen() {
    use super::receipts::chat_recovery::{save_new_draft, CLOCK};

    let path = temp_dispatch_db("registered-chat");
    let (s, req, route, selection, mut exec) = registered_chat(&path);
    let auth = s.chat_auth();

    let core = Core::open(&path).unwrap();
    let runs = core
        .execution_read_run(
            &caller(),
            &handoff::api::execution::ReadRun {
                request_id: Some(format!("{}:submit", req.request_id)),
                run_id: None,
                message_id: None,
            },
        )
        .unwrap()
        .runs;
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(run.state, RUN_UNKNOWN);
    assert!(store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
    let draft = save_new_draft(&core, &s, &req.chat_id);
    let proof = super::ReceiptObservation {
        target_version: run.target_version.clone(),
        ..super::obs_at(run, &route, "zero-proof", KIND_NOT_SENT)
    };
    let mut look = MockRec {
        capable: true,
        lookup_result: Some(proof.clone()),
        ..Default::default()
    };
    let projected = core.with_chat(&s, CLOCK, None, Some(&mut look), |chat| {
        let prior = chat.attempt(&req.request_id).unwrap().unwrap();
        assert!(prior.writer);
        assert_eq!(prior.state, RUN_UNKNOWN);
        let first = chat
            .reconcile(&auth, &req.request_id, "prove-zero")
            .unwrap();
        assert!(first.queried);
        let attempt = chat.attempt(&req.request_id).unwrap().unwrap();
        assert_eq!(first.state.as_str(), attempt.state);
        assert!(matches!(attempt.state.as_str(), RUN_UNKNOWN | RUN_NOT_SENT));
        assert_eq!(attempt.writer, first.state.live());
        attempt
    });
    assert_eq!(look.lookup_calls, 1);
    let row = store::run(&core.db, &run.id).unwrap().unwrap();
    assert_eq!(
        (row.state.as_str(), row.revision, row.writer_held),
        (RUN_NOT_SENT, run.revision + 1, false)
    );
    let receipts = core.execution_receipts(&run.id).unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].kind, KIND_NOT_SENT);
    assert_eq!(receipts[0].event_id, proof.event_id);
    assert_eq!(receipts[0].evidence_id, proof.evidence_id);
    let events = core.execution_events().unwrap();
    drop(core);

    let core = Core::open(&path).unwrap();
    core.with_chat(&s, CLOCK, Some(&mut exec), Some(&mut look), |chat| {
        for q in ["prove-zero", "after-reopen"] {
            let result = chat.reconcile(&auth, &req.request_id, q).unwrap();
            let attempt = chat.attempt(&req.request_id).unwrap().unwrap();
            assert_eq!(attempt.route_id, route);
            assert_eq!(attempt.selection, selection);
            assert_eq!(attempt, projected);
            assert_eq!(result.state.as_str(), attempt.state);
            assert_eq!(
                chat.send_message(&auth, &req).unwrap(),
                crate::chat::SendVerdict::Attempt(result.state)
            );
        }
        assert_eq!(chat.open_draft(&auth, &req.chat_id).unwrap(), draft);
    });
    assert!(
        !core
            .execution_observe_receipt(NOW, &proof)
            .unwrap()
            .recorded
    );
    assert_eq!(look.lookup_calls, 1);
    assert_eq!(exec.external_calls(), 1);
    assert_eq!(core.execution_receipts(&run.id).unwrap(), receipts);
    assert_eq!(core.execution_events().unwrap(), events);
    assert_eq!(store::run(&core.db, &run.id).unwrap().unwrap(), row);
    // The combined V2/V3/V6 check also compares the Chat projection to
    // Dispatch. The pre-bridge Chat on the standalone base cannot project it.
    eprintln!(
        "zero-proof dispatch={}/{} chat={}/{}",
        row.state, row.writer_held, projected.state, projected.writer
    );
    assert_eq!(
        store::grant(&core.db, &run.grant_id)
            .unwrap()
            .unwrap()
            .spent_by,
        Some(run.id.clone())
    );
    drop(core);
    std::fs::remove_file(path).unwrap();
}
