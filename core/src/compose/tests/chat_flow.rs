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
