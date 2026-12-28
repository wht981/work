use super::super::{
    store, ReceiptObservation, ReconcilePort, ReconcileRequest, ReturnProof,
    ReturnReconcileRequest, KIND_ACCEPTED, RUN_ACCEPTED, RUN_UNKNOWN,
};
use super::{
    caller, granted_scope, obs_for, reconcile_req, submit_lost, submit_req, temp_dispatch_db,
    MockExec, MockRec, EXP, NOW,
};
use crate::Core;
use handoff::api::code;
use handoff::api::execution::{ReconcileRun, Run};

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

// The second connection changes authority after Q is durable, before its
// directed reply reaches the receipt transaction.
struct RevokingLookup {
    peer: Core,
    renew: bool,
    calls: usize,
    reply: ReceiptObservation,
}

impl ReconcilePort for RevokingLookup {
    fn supports_reconcile(&self, _: &ReconcileRequest) -> bool {
        true
    }

    fn lookup(&mut self, request: &ReconcileRequest) -> Option<ReceiptObservation> {
        self.calls += 1;
        assert_eq!(request.run_id, self.reply.run_id);
        assert!(self.peer.execution_revoke_read_grant("rg1").unwrap());
        if self.renew {
            self.peer
                .execution_register_read_grant("during", "srcA", "acct", "prof", EXP)
                .unwrap();
        }
        Some(self.reply.clone())
    }

    fn supports_return(&self, _: &ReturnReconcileRequest) -> bool {
        false
    }

    fn lookup_return(&mut self, _: &ReturnReconcileRequest) -> Option<ReturnProof> {
        panic!("unexpected tool lookup")
    }
}

#[test]
fn v6_j10_reject() {
    for renew in [false, true] {
        revoke_before_reply(renew);
    }
}

fn revoke_before_reply(renew: bool) {
    let path = temp_dispatch_db("revoke-in-flight");
    let mut core = Core::open(&path).unwrap();
    let (c, run) = super::unknown_with_read(&mut core);
    let mut port = RevokingLookup {
        peer: Core::open(&path).unwrap(),
        renew,
        calls: 0,
        reply: obs_for(&run, "late", super::super::KIND_SUCCEEDED),
    };
    let query = reconcile_req("in-flight", 1, &run.id);
    let events = core.execution_events().unwrap();
    let result = core.execution_reconcile_run(&c, NOW, &query, &mut port);
    assert_eq!(port.calls, 1);
    assert_eq!(result.unwrap_err().code, code::AUTHORIZATION_WITHDRAWN);
    if renew {
        assert!(core.execution_revoke_read_grant("during").unwrap());
    }
    drop(port);
    drop(core);

    let core = Core::open(&path).unwrap();
    let mut denied = MockRec {
        capable: true,
        lookup_result: Some(obs_for(&run, "late", KIND_ACCEPTED)),
        ..Default::default()
    };
    for q in [&query, &reconcile_req("after-revoke", 1, &run.id)] {
        let err = core
            .execution_reconcile_run(&c, NOW, q, &mut denied)
            .unwrap_err();
        assert_eq!(err.code, code::AUTHORIZATION_WITHDRAWN);
    }
    assert_eq!(denied.lookup_calls, 0);
    assert_eq!(core.execution_events().unwrap(), events);
    assert!(core.execution_receipts(&run.id).unwrap().is_empty());
    let row = store::run(&core.db, &run.id).unwrap().unwrap();
    assert_eq!(
        (row.state.as_str(), row.revision, row.writer_held),
        (RUN_UNKNOWN, 1, true)
    );

    // Revocation must not leave a permanent pending query or resurrect its reply.
    core.execution_register_read_grant("new", "srcA", "acct", "prof", EXP)
        .unwrap();
    let replay = core
        .execution_reconcile_run(&c, NOW, &query, &mut denied)
        .unwrap();
    assert!(replay.replayed && !replay.queried);
    assert_eq!(replay.run, run);
    assert_eq!(denied.lookup_calls, 0);
    let fresh = core
        .execution_reconcile_run(&c, NOW, &reconcile_req("new", 1, &run.id), &mut denied)
        .unwrap();
    assert_eq!(
        (fresh.run.state.as_str(), denied.lookup_calls),
        (RUN_ACCEPTED, 1)
    );
    drop(core);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn v6_j10_normal() {
    let mut core = Core::memory().unwrap();
    let (c, run) = super::unknown_with_read(&mut core);
    let mut rec = MockRec {
        capable: true,
        lookup_result: Some(obs_for(&run, "accept", KIND_ACCEPTED)),
        ..Default::default()
    };
    let q = reconcile_req("same-id", 1, &run.id);
    let mut other = c.clone();
    other.account_id = "other".into();
    granted_scope(&mut core, &other, "s2", "edit", "route-1");
    let foreign = submit_lost(&mut core, &other, "s2", "sub-2");
    core.execution_register_read_grant("rg2", "srcA", "other", "prof", EXP)
        .unwrap();
    let first = core.execution_reconcile_run(&c, NOW, &q, &mut rec).unwrap();
    assert_eq!(first.run.state, RUN_ACCEPTED);
    assert!(first.queried);
    let collision = reconcile_req("same-id", 1, &foreign.id);
    let err = core
        .execution_reconcile_run(&other, NOW, &collision, &mut rec)
        .unwrap_err();
    assert_eq!(err.code, code::REQUEST_MISMATCH);
    let replay = core.execution_reconcile_run(&c, NOW, &q, &mut rec).unwrap();
    assert!(replay.replayed && !replay.queried);
    assert_eq!(replay.run, first.run);

    // A mismatched persisted result must never redirect this authorized read.
    store::request_finish(
        &core.db,
        &q.request_id,
        &super::super::request::ok_outcome("run", &foreign.id),
    )
    .unwrap();
    let err = core
        .execution_reconcile_run(&c, NOW, &q, &mut rec)
        .unwrap_err();
    assert_eq!(err.code, code::REQUEST_MISMATCH);
    assert_eq!(rec.lookup_calls, 1);
    assert!(core.execution_receipts(&foreign.id).unwrap().is_empty());
    assert_eq!(core.execution_receipts(&run.id).unwrap().len(), 1);
}
