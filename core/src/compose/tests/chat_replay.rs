use super::full_session;
use super::now_s;
use super::open_core;
use super::read_chat_req;
use super::ready_chat;
use super::sql_count;
use super::MockExecPort;
use super::MockRecPort;
use crate::chat::SendRequest;
use crate::compose::SessionPrincipal;
use handoff::api::chat::ChangeChat;
use handoff::api::chat::CreateChat;
use handoff::api::code;

// ===========================================================================
// 5. Non-blocking fixes from independent reviews (#66/#67/#69/#70/#72/#68).
// ===========================================================================

#[test]
fn chat_r1_dispose_before_replay_r2_cross_principal_reconcile_r3_conflict_dedup() {
    let mut core = open_core();
    let session = full_session();

    // R1: delete then replay with same requestId succeeds with dispose, fails after dispose revoked.
    let chat_id = core.with_chat(&session, now_s(), None, None, |c| {
        c.create_chat(
            &session.chat_auth(),
            &CreateChat {
                request_id: "r1-c1".into(),
                title: "待删".into(),
                source_chat_id: None,
                expected_revision: None,
                cutoff_message_id: None,
                cutoff_revision: None,
                reference_ids: vec![],
            },
        )
        .unwrap()
        .chat
        .id
    });
    let impact_id = core.with_chat(&session, now_s(), None, None, |c| {
        match c
            .read_chat(&session.chat_auth(), &read_chat_req("impact", &chat_id))
            .unwrap()
        {
            crate::chat::ReadChatResult::Impact(di) => di.impact_id,
            other => panic!("impact expected: {other:?}"),
        }
    });
    let cur_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM chat_chats WHERE id=?1",
            [&chat_id],
            |r| r.get(0),
        )
        .unwrap();
    let del_req = ChangeChat {
        request_id: "r1-del-req".into(),
        chat_id: chat_id.clone(),
        expected_revision: cur_rev,
        change: "delete".into(),
        impact_id: Some(impact_id),
    };
    let deleted = core.with_chat(&session, now_s(), None, None, |c| {
        c.change_chat(&session.chat_auth(), &del_req)
    });
    assert!(deleted.is_ok(), "delete should succeed: {deleted:?}");
    // Same requestId same req replay with full auth -> cached success.
    let replay_full = core.with_chat(&session, now_s(), None, None, |c| {
        c.change_chat(&session.chat_auth(), &del_req)
    });
    assert_eq!(
        replay_full.unwrap().delete_receipt,
        deleted.unwrap().delete_receipt
    );
    // Same requestId replay after revoke dispose -> not_permitted, not cached result.
    let no_dispose = session.clone().without_permission("dispose");
    let replay_revoked = core
        .with_chat(&no_dispose, now_s(), None, None, |c| {
            c.change_chat(&no_dispose.chat_auth(), &del_req)
        })
        .unwrap_err();
    assert_eq!(replay_revoked.code, code::NOT_PERMITTED);

    // R2: attempt by session A; session B reconcile must fail before Q registration and external lookup.
    let rc = ready_chat(&mut core, &session, "H-R2", "r2");
    let mut ep = MockExecPort::default();
    let _ = core.with_chat(&session, now_s(), Some(&mut ep), None, |c| {
        c.send_message(
            &session.chat_auth(),
            &SendRequest {
                request_id: "r2-attempt".into(),
                chat_id: rc.chat_id.clone(),
                message_id: rc.message_id.clone(),
                thread: rc.thread.clone(),
            },
        )
        .unwrap()
    });
    let other_session = SessionPrincipal::for_user(
        "user-2",
        "srcA",
        "acctB",
        "profA",
        "archive-1",
        "scope-other",
        &["read", "external_read"],
    );
    let mut recp = MockRecPort {
        supports: true,
        kind: "succeeded".into(),
        ..Default::default()
    };
    let qid = "foreign-query-Q";
    let r2_err = core.with_chat(&other_session, now_s(), None, Some(&mut recp), |c| {
        c.reconcile(&other_session.chat_auth(), "r2-attempt", qid)
            .unwrap_err()
    });
    assert_eq!(r2_err.code, code::REQUEST_MISMATCH);
    assert_eq!(recp.lookup_calls, 0);
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM chat_queries WHERE query_id='foreign-query-Q'"
        ),
        0
    );
    // Owner reconcile works normally (read grant from setup live).
    let mut recp2 = MockRecPort {
        supports: true,
        kind: "succeeded".into(),
        ..Default::default()
    };
    let owner_rec = core.with_chat(&session, now_s(), None, Some(&mut recp2), |c| {
        c.reconcile(&session.chat_auth(), "r2-attempt", "owner-query-Q1")
            .unwrap()
    });
    assert_eq!(owner_rec.state, crate::chat::AttemptState::Succeeded);
    assert_eq!(recp2.lookup_calls, 1);

    // R3: conflicting inbound same requestId retry leaves one trace row.
    let inbound_chat = core.with_chat(&session, now_s(), None, None, |c| {
        c.create_chat(
            &session.chat_auth(),
            &CreateChat {
                request_id: "r3-chat".into(),
                title: "入站".into(),
                source_chat_id: None,
                expected_revision: None,
                cutoff_message_id: None,
                cutoff_revision: None,
                reference_ids: vec![],
            },
        )
        .unwrap()
        .chat
        .id
    });
    let base_in = crate::chat::RegisterInbound {
        request_id: "rin-1".into(),
        chat_id: inbound_chat.clone(),
        source: "bot".into(),
        author_id: Some("b1".into()),
        source_run_id: None,
        source_ref: Some("src-ref-r3".into()),
        text: Some("原始".into()),
        reference_ids: vec![],
    };
    assert!(core
        .with_chat(&session, now_s(), None, None, |c| c
            .register_inbound(&session.chat_auth(), &base_in))
        .is_ok());
    let mut conf = base_in.clone();
    conf.request_id = "rin-conflict-req".into();
    conf.text = Some("不同内容".into());
    for _ in 0..3 {
        let e = core
            .with_chat(&session, now_s(), None, None, |c| {
                c.register_inbound(&session.chat_auth(), &conf)
            })
            .unwrap_err();
        assert_eq!(e.code, code::TARGET_MISMATCH);
    }
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM chat_inbound_conflicts WHERE request_id='rin-conflict-req'"
        ),
        1,
        "same requestId conflict retry must not duplicate trace rows"
    );
}
