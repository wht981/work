use super::full_session;
use super::now_iso;
use super::now_s;
use super::ready_chat;

use super::sql_count;
use super::temp_db_path;
use super::view_query;
use super::MockExecPort;
use super::MockRecPort;
use super::SendMode;
use crate::chat::SendRequest;
use crate::dispatch::ReceiptObservation;

use crate::events::IncomingEvent;
use crate::events::IngestOutcome;
use handoff::api::events::QueryView;
use handoff::api::execution::ReadRun;

use serde_json::json;

// ===========================================================================
// 6. Three cross-domain end-to-end loops (zero real calls).
// ===========================================================================

#[test]
fn e2e_loop1_chat_draft_grant_attempt_receipt_replay_and_events_query() {
    let file = temp_db_path("e2e-chat");
    let mut core = crate::Core::open(&file).unwrap();
    let session = full_session();
    let ready = ready_chat(&mut core, &session, "H-E2E1", "e2e1");

    // Draft explicitly opened and verified via module action.
    let draft = core.with_chat(&session, now_s(), None, None, |c| {
        c.open_draft(&session.chat_auth(), &ready.chat_id).unwrap()
    });
    assert_eq!(draft.chat_id, ready.chat_id);

    let req_id = "e2e-send-req-1";
    let mut port = MockExecPort {
        send_mode: SendMode::Unknown,
        ..Default::default()
    };
    let v = core.with_chat(&session, now_s(), Some(&mut port), None, |c| {
        c.send_message(
            &session.chat_auth(),
            &SendRequest {
                request_id: req_id.into(),
                chat_id: ready.chat_id.clone(),
                message_id: ready.message_id.clone(),
                thread: ready.thread.clone(),
            },
        )
        .unwrap()
    });
    assert_eq!(
        v,
        crate::chat::SendVerdict::Attempt(crate::chat::AttemptState::Unknown)
    );
    assert_eq!(
        (
            port.acquire_calls,
            port.start_calls,
            port.send_calls,
            port.release_calls
        ),
        (1, 1, 1, 1)
    );
    let run_id: String = core
        .db
        .query_row(
            "SELECT run_id FROM compose_attempt_link WHERE chat_request_id=?1",
            [req_id],
            |r| r.get(0),
        )
        .unwrap();
    let (dstate, chat_col, msg_col): (String, Option<String>, Option<String>) = core
        .db
        .query_row(
            "SELECT state, chat_id, message_id FROM dispatch_run WHERE id=?1",
            [&run_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(dstate, "unknown");
    assert_eq!(chat_col.as_deref(), Some(ready.chat_id.as_str()));
    assert_eq!(msg_col.as_deref(), Some(ready.message_id.as_str()));
    // Run linked by messageId too (Run.messageId bound).
    let by_msg = core
        .execution_read_run(
            &session.dispatch_caller("srcA"),
            &ReadRun {
                request_id: None,
                run_id: None,
                message_id: Some(ready.message_id.clone()),
            },
        )
        .unwrap();
    assert!(by_msg.runs.iter().any(|r| r.id == run_id));

    // Disconnect (drop Core, reopen same SQLite file) and replay identical requestId:
    // zero new external calls, zero duplicate grant spend.
    drop(port);
    drop(core);
    let core = crate::Core::open(&file).unwrap();
    let mut replay_port = MockExecPort::default();
    let replay_v = core.with_chat(&session, now_s(), Some(&mut replay_port), None, |c| {
        c.send_message(
            &session.chat_auth(),
            &SendRequest {
                request_id: req_id.into(),
                chat_id: ready.chat_id.clone(),
                message_id: ready.message_id.clone(),
                thread: ready.thread.clone(),
            },
        )
        .unwrap()
    });
    assert_eq!(
        replay_v,
        crate::chat::SendVerdict::Attempt(crate::chat::AttemptState::Unknown)
    );
    assert_eq!(replay_port.acquire_calls + replay_port.send_calls, 0);
    assert_eq!(sql_count(&core.db, "SELECT count(*) FROM dispatch_run"), 1);

    // Read grant already registered by setup_harness_route -> reconcile unknown via ReconcilePort.
    let mut rp = MockRecPort {
        supports: true,
        kind: "accepted".into(),
        ..Default::default()
    };
    let rec1 = core.with_chat(&session, now_s(), None, Some(&mut rp), |c| {
        c.reconcile(&session.chat_auth(), req_id, "Q-e2e-1")
            .unwrap()
    });
    assert_eq!(rec1.state, crate::chat::AttemptState::Accepted);
    assert!(rec1.queried);
    assert_eq!(rp.lookup_calls, 1);
    let dr_state: String = core
        .db
        .query_row(
            "SELECT state FROM dispatch_run WHERE id=?1",
            [&run_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        dr_state, "accepted",
        "dispatch run and chat attempt share one state truth"
    );
    // Reconcile request used its own derived namespace, not SubmitRun request id.
    assert_eq!(sql_count(&core.db, &format!("SELECT count(*) FROM dispatch_request WHERE request_id='{}:reconcile:Q-e2e-1' AND action='ReconcileRun'", req_id)), 1);
    assert_eq!(sql_count(&core.db, &format!("SELECT count(*) FROM dispatch_request WHERE request_id='{}:submit' AND action='SubmitRun'", req_id)), 1);
    // Accepted attempt is never re-queried.
    let rec2 = core.with_chat(&session, now_s(), None, Some(&mut rp), |c| {
        c.reconcile(&session.chat_auth(), req_id, "Q-e2e-2")
            .unwrap()
    });
    assert_eq!(rec2.state, crate::chat::AttemptState::Accepted);
    assert!(!rec2.queried);
    assert_eq!(rp.lookup_calls, 1);

    // Terminal receipt via trusted observation -> push to chat apply_receipt.
    let r_row = core
        .execution_read_run(
            &session.dispatch_caller("srcA"),
            &ReadRun {
                request_id: None,
                run_id: Some(run_id.clone()),
                message_id: None,
            },
        )
        .unwrap()
        .runs[0]
        .clone();
    assert_eq!(r_row.native_run_id.as_deref(), Some("native-run-1"));
    let outcome = core
        .execution_observe_receipt(
            &now_iso(),
            &ReceiptObservation {
                run_id: run_id.clone(),
                source_id: r_row_request_source(&core, &run_id),
                account_id: session.account_id().into(),
                profile_id: session.profile_id().into(),
                route_id: r_row_request_route(&core, &run_id),
                generation: 1,
                native_object_id: "native-term".into(),
                native_run_id: r_row.native_run_id.clone(),
                event_id: "ev-term-succ".into(),
                target_version: r_row.target_version.clone(),
                kind: "succeeded".into(),
                evidence_id: "evd-term-succ".into(),
                observed_at: now_iso(),
                run_revision: None,
            },
        )
        .unwrap();
    assert!(outcome.recorded);
    let final_run = outcome.run.unwrap();
    assert_eq!(final_run.state, crate::dispatch::RUN_SUCCEEDED);
    assert_eq!(final_run.native_run_id, r_row.native_run_id);
    let receipts = core.execution_receipts(&run_id).unwrap();
    let succ_receipt = receipts
        .iter()
        .find(|r| r.kind == "succeeded")
        .unwrap()
        .clone();
    let verdict = core.with_chat(&session, now_s(), None, None, |c| {
        c.apply_receipt(&crate::chat::IncomingReceipt {
            request_id: req_id.into(),
            chat_id: ready.chat_id.clone(),
            message_id: ready.message_id.clone(),
            route_id: ready.route_id.clone(),
            selection: 1,
            generation: 1,
            thread: ready.thread.clone(),
            revision: succ_receipt.run_revision.max(1),
            kind: crate::chat::ReceiptKind::Succeeded,
            harness_id: ready.harness_id.clone(),
            source_id: ready_route_source(&core, &ready.route_id),
            account_id: session.account_id().into(),
            profile_id: session.profile_id().into(),
            evidence_id: succ_receipt.evidence_id.clone(),
        })
        .unwrap()
    });
    assert_eq!(
        verdict,
        crate::chat::ReceiptVerdict::Applied(crate::chat::AttemptState::Succeeded)
    );

    // Queryable locally and in #73 events projection from real chat events.
    let chg_events = core.with_chat(&session, now_s(), None, None, |c| c.events(0).unwrap());
    let mut mapped = Vec::new();
    for row in chg_events.iter().filter(|r| r.kind == "ChatChanged") {
        mapped.push(IncomingEvent::new("archive-1", "chat", "acctA", "ChatChanged", json!({
            "eventId": row.event_id, "chatId": row.chat_id, "revision": row.revision, "change": row.detail.clone().unwrap_or_else(|| "update".into())
        })));
    }
    assert!(!mapped.is_empty());
    let ing = core
        .compose_ingest_events(&session, now_s(), mapped)
        .unwrap();
    assert!(ing
        .iter()
        .all(|o| !matches!(o, IngestOutcome::Quarantined { .. })));
    let q = view_query(
        "q-e2e-chat",
        &ready.chat_id,
        session.scope(),
        "progress",
        "Chat",
    );
    let page = core
        .compose_query_view(
            &session,
            now_s(),
            &QueryView {
                query_id: q.id.clone(),
                page_cursor_id: None,
            },
            &q,
        )
        .unwrap();
    assert_eq!(page.rows.len(), 1);

    for ext in ["", ".v1.bak", ".v2.bak", ".v3.bak"] {
        let p = if ext.is_empty() {
            file.clone()
        } else {
            file.with_extension(&ext[1..])
        };
        let _ = std::fs::remove_file(p);
    }
}

fn r_row_request_source(core: &crate::Core, run_id: &str) -> String {
    core.db
        .query_row(
            "SELECT source_id FROM dispatch_run WHERE id=?1",
            [run_id],
            |r| r.get(0),
        )
        .unwrap()
}
fn r_row_request_route(core: &crate::Core, run_id: &str) -> String {
    core.db
        .query_row(
            "SELECT route_ref FROM dispatch_run WHERE id=?1",
            [run_id],
            |r| r.get(0),
        )
        .unwrap()
}
fn ready_route_source(core: &crate::Core, route_id: &str) -> String {
    core.db.query_row("SELECT e.source_id FROM harness_route r JOIN harness_env e ON e.id=r.harness_id WHERE r.id=?1", [route_id], |r| r.get(0)).unwrap()
}

use super::{exp_iso, open_core, read_chat_req, uniq};
use crate::chat::{AttemptState, CatalogObservation, ReadChatResult, SendVerdict};
use crate::compose::SessionPrincipal;
use crate::dispatch as wire;
use handoff::api::chat::{CreateChat, SaveCheckpoint, SaveMessage, SelectChatTarget};
use handoff::api::execution::{DecideExecutionGrant, ExecutionScope, RequestExecutionApproval};
use handoff::api::harness::SessionRoute;

#[derive(Default)]
pub(super) struct Capture {
    pub(super) acquired: Vec<wire::AcquireRequest>,
    pub(super) starts: Vec<wire::StartRequest>,
    pub(super) sent: Vec<(wire::Lease, wire::SendRequest)>,
    pub(super) releases: usize,
    pub(super) interrupt_acquire: bool,
    pub(super) on_start: Option<Box<dyn FnOnce()>>,
}

impl Capture {
    pub(super) fn counts(&self) -> [usize; 4] {
        [
            self.acquired.len(),
            self.starts.len(),
            self.sent.len(),
            self.releases,
        ]
    }
}

impl wire::ExecutionPort for Capture {
    fn acquire(&mut self, req: &wire::AcquireRequest) -> Option<wire::Lease> {
        self.acquired.push(req.clone());
        assert!(!self.interrupt_acquire, "interrupted after registration");
        wire::ExecutionPort::acquire(&mut MockExecPort::default(), req)
    }
    fn start(&mut self, _: &wire::Lease, req: &wire::StartRequest) -> wire::StartAck {
        self.starts.push(req.clone());
        if let Some(change) = self.on_start.take() {
            change();
        }
        wire::StartAck::Started
    }
    fn send(&mut self, lease: &wire::Lease, req: &wire::SendRequest) -> wire::SendAck {
        self.sent.push((lease.clone(), req.clone()));
        wire::SendAck::Unknown
    }
    fn release(&mut self, _: &wire::Lease) {
        self.releases += 1;
    }
    fn answer_approval(&mut self, _: &wire::ApprovalAnswerRequest) -> wire::AnswerAck {
        panic!("unexpected answer")
    }
    fn stop(&mut self, _: &wire::StopRequest) -> wire::StopAck {
        panic!("unexpected stop")
    }
    fn return_result(&mut self, _: &wire::ToolReturnRequest) -> wire::ReturnAck {
        panic!("unexpected tool")
    }
}

pub(super) struct Turn {
    pub(super) request: SendRequest,
    pub(super) route: SessionRoute,
    pub(super) scope: ExecutionScope,
}

pub(super) fn draft(
    core: &mut crate::Core,
    s: &SessionPrincipal,
    env: &str,
    port: &mut Capture,
) -> Turn {
    let auth = s.chat_auth();
    let (chat, draft) = core.with_chat(s, now_s(), Some(port), None, |c| {
        let chat = c
            .create_chat(
                &auth,
                &CreateChat {
                    request_id: uniq("new"),
                    title: "普通对话".into(),
                    source_chat_id: None,
                    expected_revision: None,
                    cutoff_message_id: None,
                    cutoff_revision: None,
                    reference_ids: vec![],
                },
            )
            .unwrap()
            .chat;
        let draft = c.open_draft(&auth, &chat.id).unwrap();
        let saved = c
            .save_checkpoint(
                &auth,
                &SaveCheckpoint {
                    request_id: uniq("draft"),
                    chat_id: chat.id.clone(),
                    draft_id: draft.id,
                    expected_revision: draft.revision,
                    text: "核对第一行".into(),
                    reference_ids: vec![],
                    anchor: 1,
                    focus: 3,
                    scroll_top: 0.,
                    focus_area: "draft".into(),
                    material_id: None,
                    material_version_id: None,
                    position_id: None,
                },
            )
            .unwrap();
        (chat, saved.draft)
    });
    let route = super::chat_replay::model_route(core, s, &chat.id, env);
    let message = core.with_chat(s, now_s(), Some(port), None, |c| {
        let ReadChatResult::Targets(page) = c
            .read_chat(
                &auth,
                &handoff::api::chat::ReadChat {
                    route_id: Some(route.id.clone()),
                    ..read_chat_req("targets", &chat.id)
                },
            )
            .unwrap()
        else {
            panic!("missing target")
        };
        let target = page.target.unwrap();
        let selected = c
            .select_chat_target(
                &auth,
                &SelectChatTarget {
                    request_id: uniq("select"),
                    chat_id: chat.id.clone(),
                    expected_revision: chat.revision,
                    target_id: Some(target.id.clone()),
                    location_id: None,
                },
            )
            .unwrap();
        assert_eq!(
            core.compose_resolve_chat_route(&selected.chat, &target)
                .unwrap(),
            route
        );
        assert!(c
            .observe_catalog(
                &auth,
                &CatalogObservation {
                    chat_id: chat.id.clone(),
                    route_id: route.id.clone(),
                    selection: selected.selection,
                    generation: 1,
                    revision: 1,
                    expires_at: now_s() + 3600,
                    complete: true,
                    model_ids: vec!["m7".into()],
                }
            )
            .unwrap());
        c.save_message(
            &auth,
            &SaveMessage {
                request_id: uniq("save"),
                chat_id: chat.id.clone(),
                expected_revision: selected.chat.revision,
                text: draft.text,
                reference_ids: vec![],
                target_id: None,
                draft_revision: Some(draft.revision),
            },
        )
        .unwrap()
        .message
    });
    let request = SendRequest {
        request_id: uniq("send"),
        chat_id: chat.id.clone(),
        message_id: message.id.clone(),
        thread: route.id.clone(),
    };
    let scope = ExecutionScope {
        id: uniq("scope"),
        revision: 1,
        actor_id: s.actor_id().into(),
        origin_id: chat.id,
        action: "chat.send".into(),
        account_id: s.account_id().into(),
        profile_id: s.profile_id().into(),
        target_id: message.id.clone(),
        target_version: message.revision.to_string(),
        content_ref: format!("{}@{}", message.id, message.revision),
        route_ref: route.id.clone(),
        capability_revision: 1,
        limits_ref: "one".into(),
        expires_at: exp_iso(),
    };
    Turn {
        request,
        route,
        scope,
    }
}

impl Turn {
    pub(super) fn approve(&self, core: &crate::Core, s: &SessionPrincipal) -> String {
        let caller = s.dispatch_caller(s.source_id());
        core.execution_set_target_version(&self.scope.target_id, &self.scope.target_version)
            .unwrap();
        core.execution_freeze_scope(&caller, &self.scope, 1)
            .unwrap();
        core.execution_request_approval(
            &caller,
            &now_iso(),
            &RequestExecutionApproval {
                request_id: uniq("approve"),
                expected_revision: 1,
                scope_id: self.scope.id.clone(),
            },
        )
        .unwrap();
        let grant = core
            .execution_decide_grant(
                &caller,
                &now_iso(),
                &DecideExecutionGrant {
                    request_id: uniq("decide"),
                    expected_revision: 1,
                    scope_id: self.scope.id.clone(),
                    decision: "allow".into(),
                },
            )
            .unwrap()
            .grant
            .unwrap();
        core.compose_bind_chat_grant(
            s,
            &grant.id,
            &self.route.harness_id,
            self.route.model_id.as_deref(),
            1,
        )
        .unwrap();
        grant.id
    }
}

pub(super) fn submit(
    core: &crate::Core,
    s: &SessionPrincipal,
    port: &mut Capture,
    req: &SendRequest,
) -> Result<SendVerdict, handoff::api::ApiError> {
    core.with_chat(s, now_s(), Some(port), None, |c| {
        c.send_message(&s.chat_auth(), req)
    })
}

pub(super) fn ledger(core: &crate::Core) -> [i64; 4] {
    [
        "dispatch_grant WHERE spent_by IS NOT NULL",
        "dispatch_run",
        "compose_attempt_link",
        "dispatch_request WHERE action='SubmitRun'",
    ]
    .map(|table| sql_count(&core.db, &format!("SELECT count(*) FROM {table}")))
}

#[test]
fn v3_j01_normal() {
    let mut core = open_core();
    let s = full_session();
    let mut port = Capture::default();
    let t = draft(&mut core, &s, "A", &mut port);
    assert_eq!(t.route.model_id.as_deref(), Some("m7"));
    for table in [
        "project_projects",
        "project_tasks",
        "coordination_bot",
        "chat_attempts",
    ] {
        assert_eq!(
            sql_count(&core.db, &format!("SELECT count(*) FROM {table}")),
            0
        );
    }
    assert_eq!(port.counts(), [0; 4]);
    assert_eq!(ledger(&core), [0; 4]);
    t.approve(&core, &s);
    assert_eq!(
        submit(&core, &s, &mut port, &t.request),
        Ok(SendVerdict::Attempt(AttemptState::Unknown))
    );
    assert_eq!(port.counts(), [1; 4]);
    assert_eq!(ledger(&core), [1; 4]);
}

#[test]
fn v3_j01_reject() {
    let mut core = open_core();
    let s = full_session();
    let mut port = Capture::default();
    let t = draft(&mut core, &s, "A", &mut port);
    assert_eq!(
        submit(&core, &s, &mut port, &t.request).unwrap_err().code,
        handoff::api::code::NOT_PERMITTED
    );
    let saved = core.with_chat(&s, now_s(), Some(&mut port), None, |c| {
        c.open_draft(&s.chat_auth(), &t.request.chat_id).unwrap()
    });
    assert_eq!(saved.text, "核对第一行");
    assert_eq!(saved.revision, 1);
    assert_eq!(port.counts(), [0; 4]);
    assert_eq!(ledger(&core), [0; 4]);
    assert_eq!(sql_count(&core.db, "SELECT count(*) FROM chat_attempts"), 0);
}

#[test]
fn v3_j02_normal() {
    let mut core = open_core();
    let mut port = Capture::default();
    let a = full_session();
    let b = SessionPrincipal::for_user(
        "user-1",
        "srcB",
        "acctB",
        "profB",
        "archive-1",
        "scope-main",
        &[
            "read",
            "write",
            "execute",
            "approve",
            "external_read",
            "disclose",
        ],
    );
    let first = draft(&mut core, &a, "A", &mut port);
    first.approve(&core, &a);
    let second = draft(&mut core, &b, "B", &mut port);
    second.approve(&core, &b);
    assert_ne!(first.route.id, second.route.id);
    assert_eq!(first.route.model_id, second.route.model_id);
    for (t, s) in [(&second, &b), (&first, &a)] {
        assert_eq!(
            submit(&core, s, &mut port, &t.request),
            Ok(SendVerdict::Attempt(AttemptState::Unknown))
        );
        let (lease, out) = port.sent.last().unwrap();
        let acquire = port.acquired.last().unwrap();
        assert_eq!(
            (&*lease.source_id, &*lease.account_id, &*lease.profile_id),
            (s.source_id(), s.account_id(), s.profile_id())
        );
        assert_eq!(lease.route_id, t.route.id);
        assert_eq!(out.route_ref, t.route.id);
        assert_eq!(out.run_id, acquire.run_id);
        assert_eq!(out.target_id, t.request.message_id);
        assert_eq!(out.target_version, "1");
        assert_eq!(out.content_ref, format!("{}@1", t.request.message_id));
        let basis: (String, String, String, i64) = core
            .db
            .query_row(
                "SELECT r.harness_id,r.model_id,k.id,k.revision FROM harness_route r
             JOIN harness_caps k ON k.id=r.capabilities_id WHERE r.id=?1",
                [&out.route_ref],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            basis,
            (
                t.route.harness_id.clone(),
                "m7".into(),
                t.route.capabilities_id.clone(),
                acquire.capability_revision
            )
        );
    }
    assert_eq!(port.counts(), [2; 4]);
    assert_eq!(ledger(&core), [2; 4]);
}

#[test]
fn v3_j02_reject() {
    let mut core = open_core();
    let s = full_session();
    let mut port = Capture::default();
    let t = draft(&mut core, &s, "A", &mut port);
    t.approve(&core, &s);
    for (source, account, profile) in [
        ("srcB", "acctA", "profA"),
        ("srcA", "acctB", "profA"),
        ("srcA", "acctA", "profB"),
    ] {
        let switched = SessionPrincipal::for_user(
            s.actor_id(),
            source,
            account,
            profile,
            "archive-1",
            "scope-main",
            &["read", "write", "external_read", "execute", "disclose"],
        );
        let result = submit(&core, &switched, &mut port, &t.request);
        assert!(matches!(result, Err(_) | Ok(SendVerdict::Blocked(_))));
        assert_eq!(sql_count(&core.db, "SELECT count(*) FROM chat_attempts"), 0);
        assert_eq!(ledger(&core), [0; 4]);
        assert_eq!(port.counts(), [0; 4]);
    }
    assert_eq!(
        submit(&core, &s, &mut port, &t.request).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(port.counts(), [1; 4]);
    for bad in [
        "route",
        "target",
        "version",
        "content",
        "capability",
        "origin",
        "no-send",
        "partial",
        "expired",
        "model",
        "account",
        "selection",
    ] {
        let mut core = open_core();
        let s = full_session();
        let mut port = Capture::default();
        let mut t = draft(&mut core, &s, "A", &mut port);
        match bad {
            "route" => t.scope.route_ref = "another".into(),
            "target" => t.scope.target_id = "other-message".into(),
            "version" => t.scope.target_version = "2".into(),
            "content" => t.scope.content_ref = "other@1".into(),
            "capability" => t.scope.capability_revision = 2,
            "origin" => t.scope.origin_id = "other-chat".into(),
            _ => {}
        }
        let grant = t.approve(&core, &s);
        assert!(core
            .compose_bind_chat_grant(&s, &grant, "A", Some("other"), 1)
            .is_err());
        let fault = match bad {
            "no-send" => "UPDATE harness_caps SET actions=json_array('new')",
            "partial" => "UPDATE harness_caps SET complete=0",
            "expired" => "UPDATE harness_caps SET expires_at_ms=0",
            "model" => "UPDATE harness_route SET model_id='other'",
            "account" => "UPDATE harness_env SET account_id='other'",
            "selection" => "UPDATE harness_scope SET selection=selection+1",
            _ => "",
        };
        core.db.execute_batch(fault).unwrap();
        let result = submit(&core, &s, &mut port, &t.request);
        assert!(
            !matches!(result, Ok(SendVerdict::Attempt(AttemptState::Unknown))),
            "{bad}"
        );
        assert_eq!(port.counts(), [0; 4], "{bad}");
        assert_eq!(ledger(&core), [0; 4], "{bad}");
    }
}

pub(super) fn interrupted_start(peer: crate::Core, replace: bool) -> Box<dyn FnOnce()> {
    Box::new(move || {
        let revoked = peer
            .execution_revoke_read_grants_for_subject("srcA", "acctA", "profA")
            .unwrap();
        assert!(revoked > 0);
        if replace {
            peer.execution_register_read_grant("replacement", "srcA", "acctA", "profA", &exp_iso())
                .unwrap();
        }
    })
}

pub(super) fn legacy_request(core: &mut crate::Core, s: &SessionPrincipal) -> SendRequest {
    let old = ready_chat(core, s, "H-legacy", "legacy");
    SendRequest {
        request_id: "legacy-revoke".into(),
        chat_id: old.chat_id,
        message_id: old.message_id,
        thread: old.thread,
    }
}
