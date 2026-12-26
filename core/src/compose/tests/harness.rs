use super::exp_iso;
use super::full_session;
use super::now_iso;
use super::now_s;
use super::open_core;
use super::read_chat_req;
use super::setup_harness_route;
use super::MockHarnessPort;
use handoff::api::chat::CreateChat;
use handoff::api::chat::ReadChat;
use handoff::api::chat::SelectChatTarget;
use handoff::api::code;
use rusqlite::params;

#[test]
fn harness_advance_generation_port_none_and_bind_run_consistency_and_pins() {
    let mut core = open_core();
    let session = full_session();
    let chat_id = core.with_chat(&session, now_s(), None, None, |c| {
        c.create_chat(
            &session.chat_auth(),
            &CreateChat {
                request_id: "h-chat".into(),
                title: "h".into(),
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
    let _route = setup_harness_route(&mut core, &session, &chat_id, "HH", "m7");

    // harness_register_intent + harness_bind_session Run consistency.
    let scope_id: String = core
        .db
        .query_row(
            "SELECT id FROM harness_scope WHERE harness_id='HH' ORDER BY selection DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let intent_id = core
        .harness_register_intent(
            &chat_id,
            "HH",
            "new",
            None,
            None,
            &scope_id,
            Some("run-intent-A"),
        )
        .unwrap();
    let bad_bind = core.harness_bind_session(&intent_id, "native-t-1", "run-WRONG", true);
    assert!(bad_bind.is_err());
    assert_eq!(
        core.db
            .query_row(
                "SELECT state FROM harness_intent WHERE id=?1",
                [&intent_id],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "pending"
    );
    let sess = core
        .harness_bind_session(&intent_id, "native-t-1", "run-intent-A", true)
        .unwrap();
    let replay = core
        .harness_bind_session(&intent_id, "native-t-1", "run-intent-A", true)
        .unwrap();
    assert_eq!(replay.id, sess.id);
    assert!(core
        .harness_bind_session(&intent_id, "native-t-1", "run-OTHER", true)
        .is_err());

    // harness_advance_generation(port=None): stops subscription and clears handle without native unsubscribe;
    // subsequent advance with Some(port) does not unsubscribe already-cleared handle.
    core.db.execute(
        "INSERT INTO harness_subscription(id, request_id, session_id, scope_id, until, until_ms, generation, handle, state)
         VALUES('sub-h1', 'req-sub-h1', ?1, ?2, ?3, ?4, 1, 'handle-xyz', 'active')",
        params![sess.id, scope_id, exp_iso(), now_s() * 1000 + 3600_000],
    ).unwrap();
    let g1 = core
        .harness_advance_generation("HH", None, &now_iso())
        .unwrap();
    assert_eq!(g1, 2);
    let sub_row: (String, Option<String>) = core
        .db
        .query_row(
            "SELECT state, handle FROM harness_subscription WHERE id='sub-h1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(sub_row.0, "stopped");
    assert_eq!(sub_row.1, None);
    let mut hp = MockHarnessPort::default();
    let g2 = core
        .harness_advance_generation("HH", Some(&mut hp), &now_iso())
        .unwrap();
    assert_eq!(g2, 3);
    assert!(hp.unsubscribed.is_empty());

    // Also compose_advance_harness_generation advances dispatch route generation together.
    let mut core2 = open_core();
    let s2 = full_session();
    let c2id = core2.with_chat(&s2, now_s(), None, None, |c| {
        c.create_chat(
            &s2.chat_auth(),
            &CreateChat {
                request_id: "hc2".into(),
                title: "h2".into(),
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
    let r2 = setup_harness_route(&mut core2, &s2, &c2id, "HH2", "m7");
    core2
        .execution_register_route_generation(&r2.id, 1)
        .unwrap();
    let (hg, dg) = core2
        .compose_advance_harness_generation("HH2", &r2.id, &now_iso())
        .unwrap();
    assert_eq!((hg, dg), (2, 2));

    // ChatPin/ChatTargetPin From conversions and harness_resolve_target join.
    let mut core3 = open_core();
    let s3 = full_session();
    let created3 = core3.with_chat(&s3, now_s(), None, None, |c| {
        c.create_chat(
            &s3.chat_auth(),
            &CreateChat {
                request_id: "hc3".into(),
                title: "h3".into(),
                source_chat_id: None,
                expected_revision: None,
                cutoff_message_id: None,
                cutoff_revision: None,
                reference_ids: vec![],
            },
        )
        .unwrap()
        .chat
    });
    let r3 = setup_harness_route(&mut core3, &s3, &created3.id, "HH3", "m7");
    let (sel_t, target3) = core3.with_chat(&s3, now_s(), None, None, |c| {
        let prev = c
            .read_chat(
                &s3.chat_auth(),
                &ReadChat {
                    route_id: Some(r3.id.clone()),
                    ..read_chat_req("targets", &created3.id)
                },
            )
            .unwrap();
        let t = match prev {
            crate::chat::ReadChatResult::Targets(p) => p.target.unwrap(),
            _ => panic!("targets"),
        };
        let res = c
            .select_chat_target(
                &s3.chat_auth(),
                &SelectChatTarget {
                    request_id: "sel3".into(),
                    chat_id: created3.id.clone(),
                    expected_revision: created3.revision,
                    target_id: Some(t.id.clone()),
                    location_id: None,
                },
            )
            .unwrap();
        (res.chat.revision, t)
    });
    let _ = sel_t;
    let chat_contract: handoff::api::chat::Chat = core3.with_chat(&s3, now_s(), None, None, |c| {
        match c
            .read_chat(&s3.chat_auth(), &read_chat_req("list", ""))
            .unwrap()
        {
            crate::chat::ReadChatResult::List(p) => {
                p.chats.into_iter().find(|x| x.id == created3.id).unwrap()
            }
            _ => panic!("list"),
        }
    });
    assert_eq!(
        chat_contract.target_id.as_deref(),
        Some(target3.id.as_str())
    );
    let resolved = core3
        .compose_resolve_chat_route(&chat_contract, &target3)
        .unwrap();
    assert_eq!(resolved.id, r3.id);
    // Pin mismatch (different chat id in pin) -> target_mismatch.
    let mut wrong_chat = chat_contract.clone();
    wrong_chat.id = "chat-different".into();
    let err_pin = core3
        .compose_resolve_chat_route(&wrong_chat, &target3)
        .unwrap_err();
    assert_eq!(err_pin.code, code::TARGET_MISMATCH);
}
