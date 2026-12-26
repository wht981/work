use super::approve_scope;
use super::full_session;
use super::now_iso;
use super::open_core;
use super::sql_count;
use super::MockExecPort;
use handoff::api::code;
use handoff::api::execution::SubmitRun;

#[test]
fn n2_chat_link_trigger_failure_rolls_back_spend_run_and_link() {
    let core = open_core();
    let session = full_session();
    let caller = session.dispatch_caller(session.source_id());
    let g = approve_scope(
        &core,
        &session,
        "sc-n2-trig",
        "execute",
        "route-n2-trig",
        "target-n2-trig",
        "v1",
        1,
    );
    core.db
        .execute_batch(
            "CREATE TRIGGER fail_compose_attempt_link BEFORE INSERT ON compose_attempt_link
             BEGIN SELECT RAISE(FAIL, 'injected link failure'); END;",
        )
        .unwrap();
    let req = SubmitRun {
        request_id: "n2-trig-submit".into(),
        expected_revision: 1,
        scope_id: "sc-n2-trig".into(),
    };
    let meta = crate::dispatch::ChatRunLinkMeta {
        chat_request_id: "n2-chat-req-trig",
        chat_id: "chat-n2-1",
        message_id: "msg-n2-1",
        harness_id: "H-N2",
    };
    let mut port = MockExecPort::default();
    let err = core
        .execution_submit_run_for_chat(&caller, &now_iso(), &req, &mut port, &meta)
        .expect_err("link insert failure must fail submit");
    assert_eq!(err.code, code::TEMPORARILY_UNAVAILABLE);
    assert_eq!(port.acquire_calls, 0);
    assert_eq!(port.send_calls, 0);
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM dispatch_run WHERE request_id='n2-trig-submit'"
        ),
        0
    );
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM compose_attempt_link WHERE chat_request_id='n2-chat-req-trig'"
        ),
        0
    );
    let spent: Option<String> = core
        .db
        .query_row(
            "SELECT spent_by FROM dispatch_grant WHERE id=?1",
            [&g.id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        spent.is_none(),
        "grant spend must roll back with link failure"
    );

    core.db
        .execute_batch("DROP TRIGGER fail_compose_attempt_link;")
        .unwrap();
    let ok = core
        .execution_submit_run_for_chat(&caller, &now_iso(), &req, &mut port, &meta)
        .expect("same requestId and permit succeed after trigger removed");
    assert!(!ok.replayed);
    assert_eq!(ok.run.chat_id.as_deref(), Some("chat-n2-1"));
    assert_eq!(ok.run.message_id.as_deref(), Some("msg-n2-1"));
    assert_eq!(ok.run.harness_id.as_deref(), Some("H-N2"));
    let spent_after: Option<String> = core
        .db
        .query_row(
            "SELECT spent_by FROM dispatch_grant WHERE id=?1",
            [&g.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(spent_after.as_deref(), Some(ok.run.id.as_str()));
    let linked_run: String = core
        .db
        .query_row(
            "SELECT run_id FROM compose_attempt_link WHERE chat_request_id='n2-chat-req-trig'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(linked_run, ok.run.id);
}

#[test]
fn n2_chat_link_conflicting_run_rejected_and_rolls_back() {
    let core = open_core();
    let session = full_session();
    let caller = session.dispatch_caller(session.source_id());
    let _g1 = approve_scope(
        &core,
        &session,
        "sc-n2-c1",
        "execute",
        "route-n2-c1",
        "target-n2-c1",
        "v1",
        1,
    );
    let g2 = approve_scope(
        &core,
        &session,
        "sc-n2-c2",
        "execute-alt",
        "route-n2-c2",
        "target-n2-c2",
        "v1",
        1,
    );
    let mut port = MockExecPort::default();
    let meta1 = crate::dispatch::ChatRunLinkMeta {
        chat_request_id: "n2-chat-conflict",
        chat_id: "chat-n2-c1",
        message_id: "msg-n2-c1",
        harness_id: "H-N2-1",
    };
    let first = core
        .execution_submit_run_for_chat(
            &caller,
            &now_iso(),
            &SubmitRun {
                request_id: "n2-conflict-submit-1".into(),
                expected_revision: 1,
                scope_id: "sc-n2-c1".into(),
            },
            &mut port,
            &meta1,
        )
        .unwrap();
    let meta2 = crate::dispatch::ChatRunLinkMeta {
        chat_request_id: "n2-chat-conflict",
        chat_id: "chat-n2-c2",
        message_id: "msg-n2-c2",
        harness_id: "H-N2-2",
    };
    let err = core
        .execution_submit_run_for_chat(
            &caller,
            &now_iso(),
            &SubmitRun {
                request_id: "n2-conflict-submit-2".into(),
                expected_revision: 1,
                scope_id: "sc-n2-c2".into(),
            },
            &mut port,
            &meta2,
        )
        .expect_err("same chatRequestId bound to a different run must conflict");
    assert_eq!(err.code, code::REQUEST_MISMATCH);
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM dispatch_run WHERE request_id='n2-conflict-submit-2'"
        ),
        0
    );
    let spent2: Option<String> = core
        .db
        .query_row(
            "SELECT spent_by FROM dispatch_grant WHERE id=?1",
            [&g2.id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        spent2.is_none(),
        "second permit must not be burned on link conflict"
    );
    let linked_run: String = core
        .db
        .query_row(
            "SELECT run_id FROM compose_attempt_link WHERE chat_request_id='n2-chat-conflict'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(linked_run, first.run.id);
}
