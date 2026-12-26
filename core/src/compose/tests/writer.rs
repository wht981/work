use super::approve_scope;
use super::full_session;
use super::now_iso;
use super::now_s;
use super::open_core;
use super::ready_chat;
use super::sql_count;
use super::temp_db_path;
use super::MockExecPort;
use crate::chat::SendRequest;
use crate::compose::SessionPrincipal;
use handoff::api::code;
use handoff::api::execution::SubmitRun;

// ===========================================================================
// 2. Unified cross-ledger single writer and read grants.
// ===========================================================================

#[test]
fn cross_ledger_single_writer_v1_dispatch_chat_mutual_exclusion() {
    // Part A: #13 dispatch holds thread writer; #70 execution_submit_run must Busy.
    {
        let file = temp_db_path("dualw1");
        let mut core = crate::Core::open(&file)
            .unwrap()
            .with_ports(mock_pool::PoolStub::default(), mock_codex::Wire::default());
        let req0 = handoff::sample().request;
        let session = SessionPrincipal::for_user(
            "user-1",
            &req0.source,
            &req0.account,
            &req0.profile,
            "archive-1",
            "scope-main",
            &[
                "read",
                "write",
                "execute",
                "approve",
                "external_read",
                "disclose",
                "dispose",
            ],
        );
        let req = req0;
        core.mock_approve(&req, now_s() + 3600).unwrap();
        assert!(matches!(
            core.dispatch(&req, now_s()).unwrap(),
            crate::Outcome::Accepted(_)
        ));

        let grant = approve_scope(
            &core,
            &session,
            "sc-v1",
            "execute-x",
            &req.thread,
            "WK-42",
            "C",
            1,
        );
        assert!(!grant.id.is_empty());
        let mut port = MockExecPort::default();
        let err = core
            .execution_submit_run(
                &session.dispatch_caller(&session.source_id()),
                &now_iso(),
                &SubmitRun {
                    request_id: "dual-req-1".into(),
                    expected_revision: 1,
                    scope_id: "sc-v1".into(),
                },
                &mut port,
            )
            .unwrap_err();
        assert_eq!(err.code, code::WRITE_LOCK_HELD);
        assert_eq!(port.acquire_calls + port.start_calls + port.send_calls, 0);
        assert_eq!(sql_count(&core.db, "SELECT count(*) FROM dispatch_run"), 0);
        drop(port);
        let _ = std::fs::remove_file(&file);
    }
    // Part B: #70 active run blocks #13 dispatch on the same writer.
    {
        let file = temp_db_path("dualw2");
        let mut core = crate::Core::open(&file)
            .unwrap()
            .with_ports(mock_pool::PoolStub::default(), mock_codex::Wire::default());
        let req0 = handoff::sample().request;
        let session = SessionPrincipal::for_user(
            "user-1",
            &req0.source,
            &req0.account,
            &req0.profile,
            "archive-1",
            "scope-main",
            &[
                "read",
                "write",
                "execute",
                "approve",
                "external_read",
                "disclose",
                "dispose",
            ],
        );
        let req = req0;
        let _ = approve_scope(
            &core,
            &session,
            "sc-v2",
            "execute-x",
            &req.thread,
            "WK-42",
            "C",
            1,
        );
        let mut port = MockExecPort::default();
        let submitted = core
            .execution_submit_run(
                &session.dispatch_caller(&session.source_id()),
                &now_iso(),
                &SubmitRun {
                    request_id: "dual-req-2".into(),
                    expected_revision: 1,
                    scope_id: "sc-v2".into(),
                },
                &mut port,
            )
            .unwrap();
        assert_eq!(submitted.run.state, crate::dispatch::RUN_UNKNOWN);
        assert_eq!(core.pool.requests, 0);
        // #13 grant with the same request id and thread -> Busy.
        core.mock_approve(&req, now_s() + 3600).unwrap();
        let v1_out = core.dispatch(&req, now_s()).unwrap();
        assert_eq!(v1_out, crate::Outcome::Busy);
        assert_eq!(
            core.pool.requests, 0,
            "#13 pool must not acquire on cross-ledger Busy"
        );
        let _ = std::fs::remove_file(&file);
    }
    // Part C: chat live attempt blocks #70 submit on the same writer tuple.
    {
        let mut core = open_core();
        let session = full_session();
        let ready = ready_chat(&mut core, &session, "H-CHAT-BLOCK", "cb");
        let mut p1 = MockExecPort::default();
        let v = core.with_chat(&session, now_s(), Some(&mut p1), None, |c| {
            c.send_message(
                &session.chat_auth(),
                &SendRequest {
                    request_id: "cb-req-1".into(),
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
        assert_eq!(p1.send_calls, 1);
        assert_eq!(
            sql_count(
                &core.db,
                "SELECT count(*) FROM chat_attempts WHERE state='unknown' AND writer=1"
            ),
            1
        );
        // Dispatch submit on identical (source, account, profile, thread) is Busy.
        let g2 = approve_scope(
            &core,
            &session,
            "sc-cross-chat",
            "execute-cross",
            &ready.thread,
            "WK-42",
            "C",
            1,
        );
        let mut port2 = MockExecPort::default();
        let err = core
            .execution_submit_run(
                &session.dispatch_caller(&session.source_id()),
                &now_iso(),
                &SubmitRun {
                    request_id: "cross-disp-req".into(),
                    expected_revision: 1,
                    scope_id: "sc-cross-chat".into(),
                },
                &mut port2,
            )
            .unwrap_err();
        assert_eq!(err.code, code::WRITE_LOCK_HELD);
        assert_eq!(port2.acquire_calls, 0);
        assert!(!g2.spent_by.is_some());
    }
}
