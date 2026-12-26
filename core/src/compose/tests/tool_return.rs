use super::approve_scope;
use super::exp_iso;
use super::full_session;
use super::now_iso;
use super::open_core;
use super::sql_count;
use super::FixedClock;
use super::MockExecPort;
use super::MockRecPort;
use crate::compose::CoordFactsAdapter;
use crate::compose::CoordHostInputs;

use crate::coordination::CoordinationDomain;
use crate::delivery::DeliveryApi;
use crate::dispatch::AcquireRequest;
use crate::dispatch::AnswerAck;
use crate::dispatch::ApprovalAnswerRequest;
use crate::dispatch::ExecutionPort;
use crate::dispatch::Lease;
use crate::dispatch::ReceiptObservation;
use crate::dispatch::ReturnAck;
use crate::dispatch::RunContext;
use crate::dispatch::SendAck;
use crate::dispatch::SendRequest as DSendRequest;
use crate::dispatch::StartAck;
use crate::dispatch::StartRequest;
use crate::dispatch::StopAck;
use crate::dispatch::StopRequest;
use crate::dispatch::ToolReturnRequest;
use handoff::api::coordination::ProposeCoordination;
use handoff::api::coordination::SelectCoordination;
use handoff::api::delivery::RegisterDelivery;
use handoff::api::execution::ReadRun;
use handoff::api::execution::ReturnToolResult;
use handoff::api::execution::SubmitRun;

#[test]
fn coord_three_phase_link_return_reconcile_bridge_on_real_core() {
    let mut core = open_core();
    let session = full_session();
    core.execution_register_read_grant("rg-ret-bridge", "srcA", "acctA", "profA", &exp_iso())
        .unwrap();

    // Origin waiting Run W (state accepted, writer held).
    let _sw = approve_scope(
        &core,
        &session,
        "sc-wait-W",
        "tool-wait",
        "route-wait",
        "T-wait",
        "V-w",
        1,
    );
    let mut pw = MockExecPort::default();
    let w0 = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "sub-wait-W".into(),
                expected_revision: 1,
                scope_id: "sc-wait-W".into(),
            },
            &mut pw,
        )
        .unwrap()
        .run;
    let w1 = core
        .execution_observe_receipt(
            &now_iso(),
            &ReceiptObservation {
                run_id: w0.id.clone(),
                source_id: "srcA".into(),
                account_id: "acctA".into(),
                profile_id: "profA".into(),
                route_id: "route-wait".into(),
                generation: 1,
                native_object_id: "n-w".into(),
                native_run_id: None,
                event_id: "ev-w-acc".into(),
                target_version: "V-w".into(),
                kind: "accepted".into(),
                evidence_id: "evd-w-acc".into(),
                observed_at: now_iso(),
                run_revision: None,
            },
        )
        .unwrap()
        .run
        .unwrap();
    assert_eq!(w1.state, crate::dispatch::RUN_ACCEPTED);
    core.execution_record_waiting_call("call-1", &w1.id, "route-wait", 1)
        .unwrap();

    // Proposal tool origin -> select -> review child Run R -> three-phase link.
    core.execution_set_budget_pool("pool-ret-step", 5).unwrap();
    let mut inputs = CoordHostInputs::default();
    inputs.users.push(handoff::api::coordination::User {
        id: "user-1".into(),
        name: "u1".into(),
        revision: 1,
    });
    inputs.return_scopes.insert("rs-1".into());
    inputs.targets.insert(
        "target-step".into(),
        crate::coordination::TargetRefFact {
            valid: true,
            version: Some("C".into()),
        },
    );
    let draft = crate::coordination::ProposalDraft {
        user_id: "user-1".into(),
        scope_ref: session.scope().into(),
        origin_ref: w1.id.clone(),
        origin_kind: "tool".into(),
        bot_id: None,
        config_version: None,
        director_revision: None,
        chat_id: None,
        task_id: None,
        reason: "原工具交还".into(),
        impact: "复核".into(),
        uncertainty: None,
        evidence_refs: vec![],
        as_of: now_iso(),
        expires_at: exp_iso(),
        steps: vec![crate::coordination::StepDraft {
            key: "rs1".into(),
            purpose: "复核".into(),
            target_ref: "target-step".into(),
            input_refs: vec![],
            after: vec![],
            return_scope_ref: "rs-1".into(),
            limit_ref: "pool-ret-step".into(),
            expires_at: exp_iso(),
        }],
    };
    inputs.proposal_drafts.insert("pd-ret".into(), draft);
    let facts = CoordFactsAdapter {
        db: &core.db,
        session: &session,
        inputs: &inputs,
    };
    let cd = CoordinationDomain::new(&facts);
    let prop = cd
        .propose_coordination(
            &core.db,
            &session.actor_context(),
            &now_iso(),
            &ProposeCoordination {
                request_id: "prop-ret-1".into(),
                draft_ref: "pd-ret".into(),
                supersedes_id: None,
                expected_revision: 0,
            },
        )
        .unwrap();
    let sel = cd
        .select_coordination(
            &core.db,
            &session.actor_context(),
            &now_iso(),
            &SelectCoordination {
                request_id: "sel-ret-1".into(),
                proposal_id: prop.proposal.id.clone(),
                expected_revision: prop.proposal.revision,
                choice: "select".into(),
            },
        )
        .unwrap();
    assert_eq!(sel.proposal.state, crate::coordination::PROP_SELECTED);
    let step_id = sel_step_id(&core, &prop.proposal.id);
    drop(cd); // release facts borrow before &mut core? core methods below take &self so shared fine

    // Review child Run R (target_version = delivery version "C").
    let _sr = approve_scope(
        &core,
        &session,
        "sc-review-R",
        "review-run",
        "route-review",
        "T-review",
        "C",
        1,
    );
    let mut pr = MockExecPort::default();
    let r0 = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "sub-review-R".into(),
                expected_revision: 1,
                scope_id: "sc-review-R".into(),
            },
            &mut pr,
        )
        .unwrap()
        .run;
    assert_eq!(r0.state, crate::dispatch::RUN_UNKNOWN);

    // Three-phase link via Core facade and CoreExecutionBridge.
    let link_view = core
        .compose_coord_link_step_run(
            &session,
            &inputs,
            &now_iso(),
            &prop.proposal.id,
            &step_id,
            &r0.id,
            None,
        )
        .unwrap();
    assert!(!link_view.child_run_id.is_empty());
    let linked_step: String = core
        .db
        .query_row(
            "SELECT step_id FROM coordination_step_run WHERE child_run_id=?1",
            [&r0.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(linked_step, step_id);
    let r_parent: Option<String> = core
        .db
        .query_row(
            "SELECT parent_run_id FROM dispatch_run WHERE id=?1",
            [&r0.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        r_parent.as_deref(),
        Some(w1.id.as_str()),
        "bridge set Run.parentRunId to verified origin Run"
    );
    // Also bind Run context (chat/session) once and confirm read via bridge-visible execution_read_run.
    core.execution_bind_run_context(
        &r0.id,
        &RunContext {
            chat_id: Some("chat-origin-9".into()),
            session_id: Some("sess-9".into()),
            ..Default::default()
        },
    )
    .unwrap();

    // Make review run R succeeded (accepted -> succeeded receipts).
    core.execution_observe_receipt(
        &now_iso(),
        &ReceiptObservation {
            run_id: r0.id.clone(),
            source_id: "srcA".into(),
            account_id: "acctA".into(),
            profile_id: "profA".into(),
            route_id: "route-review".into(),
            generation: 1,
            native_object_id: "n-r1".into(),
            native_run_id: None,
            event_id: "ev-r-acc".into(),
            target_version: "C".into(),
            kind: "accepted".into(),
            evidence_id: "evd-r-acc".into(),
            observed_at: now_iso(),
            run_revision: None,
        },
    )
    .unwrap();
    core.execution_observe_receipt(
        &now_iso(),
        &ReceiptObservation {
            run_id: r0.id.clone(),
            source_id: "srcA".into(),
            account_id: "acctA".into(),
            profile_id: "profA".into(),
            route_id: "route-review".into(),
            generation: 1,
            native_object_id: "n-r2".into(),
            native_run_id: None,
            event_id: "ev-r-succ".into(),
            target_version: "C".into(),
            kind: "succeeded".into(),
            evidence_id: "evd-r-succ".into(),
            observed_at: now_iso(),
            run_revision: None,
        },
    )
    .unwrap();

    // Disclose grant bound to reviewRunId and version C.
    let _sd = approve_scope(
        &core,
        &session,
        "sc-disclose-1",
        "disclose",
        "route-disclose",
        &r0.id,
        "C",
        1,
    );

    // Real delivery row with version C so facts.delivery_version(delivery_id) == "C".
    let api = DeliveryApi::new("user-1");
    api.ingest_artifact(&mut core.db, "art-ret").unwrap();
    api.ingest_artifact_version(&mut core.db, "av-ret-C", "art-ret", "C", None, None)
        .unwrap();
    api.confirm_current_version(&mut core.db, "art-ret", "C")
        .unwrap();
    api.ingest_report(
        &mut core.db,
        &handoff::api::delivery::Report {
            id: "rep-ret".into(),
            source_id: "srcA".into(),
            account_id: "acctA".into(),
            external_id: "ext-ret".into(),
            event_id: "ev-ret".into(),
            observed_at: now_iso(),
            recorded_at: now_iso(),
            text_ref: None,
            state: "available".into(),
            revision: 1,
        },
    )
    .unwrap();
    let del = core
        .compose_delivery_register(
            &session,
            &FixedClock,
            &RegisterDelivery {
                request_id: "reg-del-ret".into(),
                report_ids: vec!["rep-ret".into()],
                artifact_version_ids: vec!["av-ret-C".into()],
                recipient_id: "user-1".into(),
                criteria: "c-ret".into(),
                task_ids: vec![],
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap();
    assert_eq!(del.delivery.version, "C");

    let mut inputs2 = inputs.clone();
    inputs2.allowed_returns.push((
        "rs-1".into(),
        w1.id.clone(),
        "call-1".into(),
        r0.id.clone(),
        del.delivery.id.clone(),
        "C".into(),
    ));

    // ReturnToolResult req with fresh business requestId; first run returns Unknown -> stays unknown so reconcile queries once.
    let w_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dispatch_run WHERE id=?1",
            [&w1.id],
            |r| r.get(0),
        )
        .unwrap();
    let ret_req = ReturnToolResult {
        request_id: "biz-ret-req-1".into(),
        expected_revision: w_rev,
        run_id: w1.id.clone(),
        call_id: "call-1".into(),
        review_run_id: r0.id.clone(),
        delivery_id: del.delivery.id.clone(),
        version: "C".into(),
    };
    // MockExecPort::return_result returns Received -> state received. For reconcile query path use a custom port returning Unknown.
    struct UnknownReturnExec<'a> {
        inner: MockExecPort<'a>,
        unknown_once: bool,
    }
    impl ExecutionPort for UnknownReturnExec<'_> {
        fn acquire(&mut self, r: &AcquireRequest) -> Option<Lease> {
            self.inner.acquire(r)
        }
        fn start(&mut self, l: &Lease, r: &StartRequest) -> StartAck {
            self.inner.start(l, r)
        }
        fn send(&mut self, l: &Lease, r: &DSendRequest) -> SendAck {
            self.inner.send(l, r)
        }
        fn release(&mut self, l: &Lease) {
            self.inner.release(l)
        }
        fn answer_approval(&mut self, r: &ApprovalAnswerRequest) -> AnswerAck {
            self.inner.answer_approval(r)
        }
        fn stop(&mut self, r: &StopRequest) -> StopAck {
            self.inner.stop(r)
        }
        fn return_result(&mut self, r: &ToolReturnRequest) -> ReturnAck {
            if self.unknown_once {
                self.unknown_once = false;
                self.inner.return_calls += 1;
                ReturnAck::Unknown
            } else {
                self.inner.return_result(r)
            }
        }
    }
    let mut uexec = UnknownReturnExec {
        inner: MockExecPort::default(),
        unknown_once: true,
    };
    let ret_view = core
        .compose_coord_return_to_origin(
            &session,
            &inputs2,
            &now_iso(),
            &step_id,
            &ret_req,
            &mut uexec,
        )
        .unwrap();
    assert_eq!(ret_view.tool_return.run_id, w1.id);
    assert_eq!(ret_view.tool_return.review_run_id, r0.id);
    assert_eq!(ret_view.tool_return.version, "C");
    assert_eq!(ret_view.tool_return.state, "unknown");
    assert_eq!(uexec.inner.return_calls, 1);

    // ReconcileToolReturn via three-phase bridge -> one external lookup_return, state becomes received.
    let tr_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dispatch_tool_return WHERE id=?1",
            [&ret_view.tool_return.id],
            |r| r.get(0),
        )
        .unwrap();
    let rec_req = handoff::api::execution::ReconcileToolReturn {
        request_id: "biz-ret-reconcile-1".into(),
        return_id: ret_view.tool_return.id.clone(),
        expected_revision: tr_rev,
    };
    let mut rec_port = MockRecPort {
        supports: true,
        ..Default::default()
    };
    let rec_view = core
        .compose_coord_reconcile_tool_return(
            &session,
            &inputs2,
            &now_iso(),
            &rec_req,
            &mut rec_port,
        )
        .unwrap();
    assert!(rec_view.queried);
    assert_eq!(rec_port.return_lookup_calls, 1);
    // Replaying same reconcile requestId hits local dedup -> zero new external lookups.
    let rec_replay = core
        .compose_coord_reconcile_tool_return(
            &session,
            &inputs2,
            &now_iso(),
            &rec_req,
            &mut rec_port,
        )
        .unwrap();
    assert!(rec_replay.replayed);
    assert!(!rec_replay.queried);
    assert_eq!(rec_port.return_lookup_calls, 1);

    // ReturnToolResult request namespace did not collide with reconcile namespace in dispatch_request.
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM dispatch_request WHERE request_id='biz-ret-req-1:return'"
        ),
        1
    );
    assert_eq!(sql_count(&core.db, "SELECT count(*) FROM dispatch_request WHERE request_id='biz-ret-reconcile-1:reconcile-return'"), 1);
    let bound_chat = core
        .execution_read_run(
            &session.dispatch_caller("srcA"),
            &ReadRun {
                request_id: None,
                run_id: Some(r0.id.clone()),
                message_id: None,
            },
        )
        .unwrap();
    let r_full = bound_chat.runs.iter().find(|r| r.id == r0.id).unwrap();
    assert_eq!(r_full.chat_id.as_deref(), Some("chat-origin-9"));
    assert_eq!(r_full.session_id.as_deref(), Some("sess-9"));
}

fn sel_step_id(core: &crate::Core, proposal_id: &str) -> String {
    core.db
        .query_row(
            "SELECT id FROM coordination_step WHERE proposal_id=?1 ORDER BY pos LIMIT 1",
            [proposal_id],
            |r| r.get(0),
        )
        .unwrap()
}
