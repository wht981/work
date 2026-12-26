//! #155 普通对话的 Session 切换、回复归属和重开。
use super::tests::{
    auth, checkpoint_req, create, observe, read_req, receipt, rig, route, save_msg, select_target,
    send, send_ready, TestChat,
};
use super::{
    AttemptState, CatalogObservation, ChatHarnessPort, FrozenSend, ReadChatResult, ReceiptKind,
    ReceiptVerdict, RegisterInbound, SaveMessageResult, SendVerdict,
};
use handoff::api::chat::{ReadChat, SaveMessage, SelectChatTarget};
use handoff::api::code;
use handoff::api::execution::Run;

#[test]
fn current_selection_cannot_admit_another_routes_catalog() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (id, original, revision) = send_ready(&mut chat, "switch");
    chat.harness_mut()
        .add_route(route("route-B", &id, "B", Some("m7"), 1));
    let (revision, selection, _) = select_target(&mut chat, "select-B", &id, revision, "route-B");
    chat.harness_mut().add_grant("B", Some("m7"), 1);
    assert!(observe(&mut chat, &id, "route-B", selection, 1, &["m7"]));
    let new = save_msg(&mut chat, "new", &id, revision, "新环境");
    // 两边模型同名。旧路由即使携带当前序号和更高修订，也不能替换新目录。
    assert!(!observe(&mut chat, &id, "route-A", selection, 9, &["m7"]));
    assert_eq!(
        send(&mut chat, "old", &id, &original).unwrap(),
        SendVerdict::Blocked("catalog".into())
    );
    assert!(chat.exec().sends.is_empty());
    assert_eq!(chat.harness().spend_count(), 0);
    send(&mut chat, "new-send", &id, &new.message.id).unwrap();
    assert_eq!(chat.exec().sends[0].route_id, "route-B");
}

#[test]
fn wrong_generation_cannot_displace_a_valid_catalog() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (id, message, _) = send_ready(&mut chat, "gen");
    let stale = CatalogObservation {
        chat_id: id.clone(),
        route_id: "route-A".into(),
        selection: 1,
        generation: 2,
        revision: 99,
        expires_at: chat.harness().now() + 100,
        complete: true,
        model_ids: vec!["m7".into()],
    };
    assert!(!chat.observe_catalog(&auth(), &stale).unwrap());
    send(&mut chat, "still-ready", &id, &message).unwrap();
    assert_eq!(chat.exec().sends.len(), 1);
}

#[test]
fn mismatched_route_snapshot_cannot_send_or_query() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (id, message, _) = send_ready(&mut chat, "alias");
    let mut alias = chat.harness().routes["route-A"].clone();
    alias.route_id = "route-other".into();
    let original = chat
        .harness_mut()
        .routes
        .insert("route-A".into(), alias.clone())
        .unwrap();
    assert_eq!(
        send(&mut chat, "send", &id, &message).unwrap_err().code,
        code::TARGET_MISMATCH
    );
    assert!(chat.exec().sends.is_empty());
    assert_eq!(chat.harness().spend_count(), 0);
    chat.harness_mut().add_route(original);
    send(&mut chat, "send", &id, &message).unwrap();
    chat.harness_mut().routes.insert("route-A".into(), alias);
    let result = chat.reconcile(&auth(), "send", "query").unwrap();
    assert!(!result.queried);
    assert_eq!(result.state, AttemptState::Unknown);
    assert!(chat.exec().queries.is_empty());
}

#[test]
fn explicit_chat_id_bounds_message_detail() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (id, message, _) = send_ready(&mut chat, "detail");
    send(&mut chat, "first", &id, &message).unwrap();
    let other = create(&mut chat, "other", "W");
    let req = ReadChat {
        chat_id: Some(other.id),
        message_id: Some(message),
        ..read_req("detail")
    };
    assert_eq!(
        chat.read_chat(&auth(), &req).unwrap_err().code,
        code::TARGET_MISMATCH
    );
}

fn native_reply(id: &str, run: &str, event: &str) -> RegisterInbound {
    RegisterInbound {
        request_id: format!("in-{run}-{event}"),
        chat_id: id.into(),
        source: "native".into(),
        author_id: None,
        source_run_id: Some(run.into()),
        source_ref: Some(event.into()),
        text: Some(format!("回复 {run}")),
        reference_ids: vec![],
    }
}

#[test]
fn native_reply_cannot_claim_an_unverified_run() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (id, message, _) = send_ready(&mut chat, "unlinked");
    send(&mut chat, "same-number", &id, &message).unwrap();
    let mut reply = native_reply(&id, "same-number", "event");
    let before = chat.events(0).unwrap();
    let err = chat.register_inbound(&auth(), &reply).unwrap_err();
    assert_eq!(err.code, code::TARGET_MISMATCH);
    assert_eq!(chat.events(0).unwrap(), before);
    // 无本地 Run 的外部历史仍可按来源登记，不能猜当前路由。
    reply.source_run_id = None;
    let external = chat.register_inbound(&auth(), &reply).unwrap().message;
    assert_eq!(external.route_id, None);
    assert_eq!(external.source_run_id, None);
}

// 执行域的脱敏读取结果。原始请求、Run、原生编号使用不同的命名空间。
fn run_for(send: &FrozenSend, id: &str) -> Run {
    Run {
        id: id.into(),
        request_id: format!("{}:submit", send.request_id),
        revision: 1,
        state: "unknown".into(),
        actor_id: auth().actor,
        scope_id: format!("scope-{id}"),
        grant_id: format!("grant-{id}"),
        target_version: "v1".into(),
        origin_id: send.message_id.clone(),
        message_id: Some(send.message_id.clone()),
        chat_id: Some(send.chat_id.clone()),
        session_id: Some(format!("session-{}", send.harness_id)),
        harness_id: Some(send.harness_id.clone()),
        bot_id: None,
        parent_run_id: None,
        retry_of: None,
        delivery_ids: None,
        native_run_id: Some("same-native-number".into()),
        checked_at: None,
    }
}

fn linked_reply(chat: &mut TestChat<'_>, send: &FrozenSend, run: &Run) -> SaveMessageResult {
    chat.register_inbound_with_origin(
        &auth(),
        &native_reply(&send.chat_id, &run.id, "event-1"),
        Some((&send.request_id, run)),
    )
    .unwrap()
}

#[test]
fn kimi_codex_kimi_reopen_preserves_each_reply_and_the_current_draft() {
    let dir = std::env::temp_dir().join(format!(
        "work-chat-155-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("chat.db");
    let mut db = crate::storage::open(&file).unwrap();
    let mut chat = rig(&mut db);
    let id = create(&mut chat, "create", "普通对话").id;
    for env in ["Kimi", "Codex"] {
        chat.harness_mut()
            .add_route(route(env, &id, env, Some("m"), 1));
        chat.harness_mut().add_grant(env, Some("m"), 1);
    }
    let (rev, seq, _) = select_target(&mut chat, "select-1", &id, 1, "Kimi");
    assert!(observe(&mut chat, &id, "Kimi", seq, 1, &["m"]));
    let first = save_msg(&mut chat, "first", &id, rev, "第一条");
    send(&mut chat, "request-1", &id, &first.message.id).unwrap();
    let (rev, seq, _) = select_target(&mut chat, "select-2", &id, first.chat_revision, "Codex");
    assert!(observe(&mut chat, &id, "Codex", seq, 1, &["m"]));
    let second = save_msg(&mut chat, "second", &id, rev, "第二条");
    send(&mut chat, "request-2", &id, &second.message.id).unwrap();
    assert_eq!(chat.exec().sends.len(), 2);
    assert_eq!(chat.harness().spend_count(), 2);
    let kimi = chat.exec().sends[0].clone();
    let codex = chat.exec().sends[1].clone();
    assert_eq!(kimi.thread, codex.thread);
    assert_ne!(kimi.source_id, codex.source_id);
    let draft = chat.open_draft(&auth(), &id).unwrap();
    let saved = chat
        .save_checkpoint(
            &auth(),
            &checkpoint_req("edit", &id, &draft.id, 0, "下一段还没写完", 7, 1),
        )
        .unwrap();
    let (_, seq, _) = select_target(&mut chat, "select-3", &id, second.chat_revision, "Kimi");
    assert_eq!(seq, 3);
    // 已经切回 Kimi，Codex 和 Kimi 的同号事件交错到达。
    let b = run_for(&codex, "run-b");
    let a = run_for(&kimi, "run-a");
    let reply_b = linked_reply(&mut chat, &codex, &b);
    let reply_a = linked_reply(&mut chat, &kimi, &a);
    assert_eq!(reply_b.message.route_id.as_deref(), Some("Codex"));
    assert_eq!(reply_a.message.route_id.as_deref(), Some("Kimi"));
    assert!(observe(&mut chat, &id, "Kimi", seq, 1, &["m"]));
    chat.harness_mut().add_grant("Kimi", Some("m"), 1);
    assert_eq!(
        send(&mut chat, "forward", &id, &reply_b.message.id)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    assert_eq!(chat.exec().sends.len(), 2);
    assert_eq!(chat.harness().spend_count(), 2);
    assert_eq!(chat.attempt("request-2").unwrap().unwrap().state, "unknown");
    let mut late = receipt(
        &chat,
        "request-2",
        &id,
        &second.message.id,
        1,
        ReceiptKind::Succeeded,
        "late",
    );
    late.source_id = codex.source_id.clone();
    late.harness_id = codex.harness_id.clone();
    drop(chat);
    drop(db);

    let mut db = crate::storage::open(&file).unwrap();
    let mut chat = rig(&mut db);
    assert_eq!(
        chat.apply_receipt(&late).unwrap(),
        ReceiptVerdict::Applied(AttemptState::Succeeded)
    );
    assert_eq!(chat.attempt("request-1").unwrap().unwrap().state, "unknown");
    assert_eq!(linked_reply(&mut chat, &codex, &b), reply_b);
    assert_eq!(chat.open_draft(&auth(), &id).unwrap(), saved.draft);
    let ReadChatResult::Restore(view) = chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(id.clone()),
                checkpoint_id: Some(saved.checkpoint.id),
                ..read_req("restore")
            },
        )
        .unwrap()
    else {
        panic!("restore")
    };
    assert_eq!((view.anchor, view.focus, view.scroll_top), (7, 1, 63.0));
    let ReadChatResult::Messages(page) = chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(id.clone()),
                ..read_req("messages")
            },
        )
        .unwrap()
    else {
        panic!("messages")
    };
    assert_eq!(
        page.messages,
        [
            first.message,
            second.message,
            reply_b.message,
            reply_a.message
        ]
    );
    assert_eq!(page.messages[0].route_id.as_deref(), Some("Kimi"));
    assert_eq!(page.messages[1].route_id.as_deref(), Some("Codex"));
    assert_eq!(page.messages[2].source_run_id.as_deref(), Some("run-b"));
    assert_eq!(page.messages[3].source_run_id.as_deref(), Some("run-a"));
    assert_eq!(
        send(&mut chat, "request-2", &id, &codex.message_id).unwrap(),
        SendVerdict::Attempt(AttemptState::Succeeded)
    );
    assert!(chat.exec().sends.is_empty());
    assert!(chat.exec().queries.is_empty());
    drop(chat);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wrong_run_or_principal_cannot_consume_an_inbound_event() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (id, message, _) = send_ready(&mut chat, "origin");
    send(&mut chat, "send", &id, &message).unwrap();
    let frozen = chat.exec().sends[0].clone();
    let run = run_for(&frozen, "run-1");
    let reply = native_reply(&id, &run.id, "event-1");
    let before = chat.events(0).unwrap();
    let mut other = auth();
    other.profile_id = "other".into();
    for (caller, request, wrong) in [
        (other, "send", run.clone()),
        (auth(), "absent", run.clone()),
        (
            auth(),
            "send",
            Run {
                id: "other".into(),
                ..run.clone()
            },
        ),
        (
            auth(),
            "send",
            Run {
                chat_id: None,
                ..run.clone()
            },
        ),
        (
            auth(),
            "send",
            Run {
                message_id: Some("other".into()),
                ..run.clone()
            },
        ),
        (
            auth(),
            "send",
            Run {
                harness_id: Some("other".into()),
                ..run.clone()
            },
        ),
        (
            auth(),
            "send",
            Run {
                state: "not_sent".into(),
                ..run.clone()
            },
        ),
    ] {
        let err = chat
            .register_inbound_with_origin(&caller, &reply, Some((request, &wrong)))
            .unwrap_err();
        assert_eq!(err.code, code::TARGET_MISMATCH);
    }
    assert_eq!(chat.events(0).unwrap(), before);
    let good = linked_reply(&mut chat, &frozen, &run);
    let mut repeated = reply.clone();
    repeated.request_id = "different-delivery".into();
    let again = chat
        .register_inbound_with_origin(&auth(), &repeated, Some(("send", &run)))
        .unwrap();
    assert_eq!(again, good);
    repeated.request_id = "conflict".into();
    repeated.text = Some("换正文".into());
    let err = chat
        .register_inbound_with_origin(&auth(), &repeated, Some(("send", &run)))
        .unwrap_err();
    assert_eq!(err.code, code::TARGET_MISMATCH);
    assert_eq!(chat.events(0).unwrap().len(), before.len() + 2);
    assert_eq!(chat.attempt("send").unwrap().unwrap().state, "unknown");
}

#[test]
fn double_click_freezes_one_draft_and_rejects_changed_text() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (id, other, rev) = send_ready(&mut chat, "double");
    let draft = chat.open_draft(&auth(), &id).unwrap();
    let saved = chat
        .save_checkpoint(
            &auth(),
            &checkpoint_req("edit", &id, &draft.id, 0, "原文", 2, 1),
        )
        .unwrap();
    let mut save = SaveMessage {
        request_id: "save".into(),
        chat_id: id.clone(),
        expected_revision: rev,
        text: saved.draft.text.clone(),
        reference_ids: vec![],
        target_id: None,
        draft_revision: Some(saved.draft.revision),
    };
    let original = chat.save_message(&auth(), &save).unwrap();
    for _ in 0..2 {
        let result = chat.save_message(&auth(), &save).unwrap();
        assert_eq!(result, original);
        assert_eq!(
            send(&mut chat, "send", &id, &result.message.id).unwrap(),
            SendVerdict::Attempt(AttemptState::Unknown)
        );
    }
    save.text = "换正文".into();
    assert_eq!(
        chat.save_message(&auth(), &save).unwrap_err().code,
        code::REQUEST_MISMATCH
    );
    assert_eq!(
        send(&mut chat, "send", &id, &other).unwrap_err().code,
        code::REQUEST_MISMATCH
    );
    assert_eq!(chat.open_draft(&auth(), &id).unwrap(), saved.draft);
    assert_eq!(chat.exec().sends.len(), 1);
    assert_eq!(chat.exec().sends[0].text, "原文");
    assert_eq!(chat.harness().spend_count(), 1);
}

#[test]
fn substituted_route_fails_preview_and_selection_without_advancing_chat() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let id = create(&mut chat, "create", "A").id;
    chat.harness_mut()
        .add_route(route("A", &id, "Kimi", None, 1));
    let preview = ReadChat {
        chat_id: Some(id.clone()),
        route_id: Some("A".into()),
        ..read_req("targets")
    };
    let ReadChatResult::Targets(valid) = chat.read_chat(&auth(), &preview).unwrap() else {
        panic!("target preview")
    };
    let req = SelectChatTarget {
        request_id: "select".into(),
        chat_id: id,
        expected_revision: 1,
        target_id: Some(valid.target.unwrap().id),
        location_id: None,
    };
    chat.harness_mut().routes.get_mut("A").unwrap().route_id = "B".into();
    assert_eq!(
        chat.read_chat(&auth(), &preview).unwrap_err().code,
        code::TARGET_MISMATCH
    );
    assert_eq!(
        chat.select_chat_target(&auth(), &req).unwrap_err().code,
        code::TARGET_MISMATCH
    );
    chat.harness_mut().routes.get_mut("A").unwrap().route_id = "A".into();
    assert_eq!(chat.select_chat_target(&auth(), &req).unwrap().selection, 1);
}

#[test]
fn connection_replacement_starts_a_fresh_catalog_revision_sequence() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (id, message, _) = send_ready(&mut chat, "replace");
    assert!(observe(&mut chat, &id, "route-A", 1, 10, &["m7"]));
    chat.harness_mut()
        .routes
        .get_mut("route-A")
        .unwrap()
        .generation = 2;
    let req = ReadChat {
        chat_id: Some(id.clone()),
        route_id: Some("route-A".into()),
        ..read_req("targets")
    };
    let ReadChatResult::Targets(preview) = chat.read_chat(&auth(), &req).unwrap() else {
        panic!("target preview")
    };
    assert_eq!(preview.missing, ["catalog"]);
    let current = CatalogObservation {
        chat_id: id.clone(),
        route_id: "route-A".into(),
        selection: 1,
        generation: 2,
        revision: 1,
        expires_at: chat.harness().now() + 15,
        complete: true,
        model_ids: vec!["m7".into()],
    };
    assert!(chat.observe_catalog(&auth(), &current).unwrap());
    assert!(!observe(&mut chat, &id, "route-A", 1, 11, &["m7"]));
    assert_eq!(
        send(&mut chat, "submit", &id, &message).unwrap_err().code,
        code::NOT_PERMITTED
    );
    assert!(chat.exec().sends.is_empty());
    assert_eq!(chat.harness().spend_count(), 0);
}
