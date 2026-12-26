use super::super::{
    store, AcquireRequest, AnswerAck, ApprovalAnswerRequest, DispatchCaller, ExecutionEvent,
    ExecutionPort, Lease, ReturnAck, ReturnProof, SendAck, SendRequest, StartAck, StartRequest,
    StopAck, StopRequest, ToolReturnRequest, RUN_ACCEPTED,
};
use super::{
    caller, return_proof, return_req, temp_dispatch_db, tool_return_context, tool_return_setup,
    MockRec, EXP, NOW,
};
use crate::Core;
use handoff::api::code;
use handoff::api::execution::ReconcileToolReturn;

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
