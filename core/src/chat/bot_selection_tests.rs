//! 用真实选择、草稿、消息及尝试账本检验选择边界。目录和执行仅用合成端口。
use super::tests::{
    auth, checkpoint_req, create, observe, read_req, rig, route, save_msg, TestChat,
};
use super::{AttemptState, ReadChatResult, SendRequest, SendVerdict};
use handoff::api::chat::{ChatTarget, ReadChat, SaveMessage, SelectChatTarget};
use handoff::api::code;

fn preview(chat: &TestChat, id: &str, env: &str, version: Option<i64>) -> ChatTarget {
    let ReadChatResult::Targets(view) = chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(id.into()),
                route_id: Some(env.into()),
                bot_id: version.map(|_| "writer".into()),
                bot_config_version: version,
                ..read_req("targets")
            },
        )
        .unwrap()
    else {
        panic!("targets")
    };
    view.target.unwrap()
}

fn choose(request: &str, target: &ChatTarget, revision: i64) -> SelectChatTarget {
    SelectChatTarget {
        request_id: request.into(),
        chat_id: target.chat_id.clone(),
        expected_revision: revision,
        target_id: Some(target.id.clone()),
        location_id: None,
    }
}

fn request(key: &str, id: &str, message: &str, thread: &str) -> SendRequest {
    SendRequest {
        request_id: key.into(),
        chat_id: id.into(),
        message_id: message.into(),
        thread: thread.into(),
    }
}

fn setup(chat: &mut TestChat, id: &str) {
    for env in ["A", "B"] {
        chat.harness_mut()
            .add_route(route(env, id, env, Some("m7"), 1));
    }
}

fn assert_pin(chat: &TestChat, key: &str, target: &ChatTarget) {
    let json: String = chat
        .db
        .query_row(
            "SELECT frozen FROM chat_attempts WHERE request_id=?",
            [key],
            |row| row.get(0),
        )
        .unwrap();
    let frozen: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(frozen["targetId"], target.id);
    assert_eq!(frozen["botId"], "writer");
    assert_eq!(
        frozen["botConfigVersion"],
        target.bot_config_version.unwrap()
    );
}

#[test]
fn b3_c03_normal() {
    let dir = std::env::temp_dir().join(format!(
        "work-b3-{}-{}",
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
    let id = create(&mut chat, "create", "作者").id;
    setup(&mut chat, &id);
    let first = preview(&chat, &id, "A", Some(1));
    let selected = chat
        .select_chat_target(&auth(), &choose("select", &first, 1))
        .unwrap();
    assert!(observe(&mut chat, &id, "A", selected.selection, 1, &["m7"]));
    let draft = chat.open_draft(&auth(), &id).unwrap();
    let saved = chat
        .save_checkpoint(
            &auth(),
            &checkpoint_req("edit", &id, &draft.id, 0, "留下这段草稿", 5, 1),
        )
        .unwrap();
    // 新版可见、尚未确认。关闭后继续用旧版。
    let second = preview(&chat, &id, "B", Some(2));
    drop(chat);
    drop(db);
    let mut db = crate::storage::open(&file).unwrap();
    let mut chat = rig(&mut db);
    setup(&mut chat, &id);
    let old = save_msg(&mut chat, "old", &id, selected.chat.revision, "只给旧版");
    assert_eq!(old.message.target_id.as_ref(), Some(&first.id));
    chat.harness_mut().add_grant("A", Some("m7"), 1);
    let original = request("run-a", &id, &old.message.id, "A");
    let unknown = SendVerdict::Attempt(AttemptState::Unknown);
    assert_eq!(chat.send_message(&auth(), &original).unwrap(), unknown);
    let upgrade = choose("upgrade", &second, old.chat_revision);
    let next = chat.select_chat_target(&auth(), &upgrade).unwrap();
    assert_eq!(chat.select_chat_target(&auth(), &upgrade).unwrap(), next);
    assert_eq!(next.selection, 2);
    assert!(observe(&mut chat, &id, "B", 2, 1, &["m7"]));
    let new = save_msg(&mut chat, "new", &id, next.chat.revision, "只给新版");
    assert_eq!(new.message.target_id.as_ref(), Some(&second.id));
    chat.harness_mut().add_grant("B", Some("m7"), 1);
    assert_eq!(
        chat.send_message(&auth(), &request("run-b", &id, &new.message.id, "B"))
            .unwrap(),
        unknown
    );
    let plain = preview(&chat, &id, "B", None);
    let back = chat
        .select_chat_target(&auth(), &choose("plain", &plain, new.chat_revision))
        .unwrap();
    assert_eq!(chat.send_message(&auth(), &original).unwrap(), unknown);
    assert!(chat.attempt("run-a").unwrap().unwrap().writer);
    assert_pin(&chat, "run-a", &first);
    assert_pin(&chat, "run-b", &second);
    assert_eq!(
        (chat.exec().sends.len(), chat.harness().spend_count()),
        (2, 2)
    );
    assert!(chat.exec().queries.is_empty());
    let outbound = &chat.exec().sends[1];
    assert_eq!(outbound.text, "只给新版");
    assert!(outbound.reference_ids.is_empty());
    assert_eq!(outbound.thread, "B");
    drop(chat);
    drop(db);
    let mut db = crate::storage::open(&file).unwrap();
    let mut chat = rig(&mut db);
    let ordinary = save_msg(&mut chat, "ordinary", &id, back.chat.revision, "普通消息");
    assert_eq!(ordinary.message.target_id.as_ref(), Some(&plain.id));
    assert_eq!(chat.open_draft(&auth(), &id).unwrap(), saved.draft);
    let ReadChatResult::Messages(page) = chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(id),
                ..read_req("messages")
            },
        )
        .unwrap()
    else {
        panic!("messages")
    };
    assert_eq!(
        page.messages,
        vec![old.message, new.message, ordinary.message]
    );
    assert_eq!(chat.send_message(&auth(), &original).unwrap(), unknown);
    assert!(chat.exec().sends.is_empty() && chat.exec().queries.is_empty());
    drop(chat);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn b3_c03_reject() {
    reject_saved_version_drift();
    reject_cross_environment();
    reject_handoff_after_clear();
    reject_invalid_or_changed_identity();
    reject_stale_same_route();
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let id = create(&mut chat, "create", "作者").id;
    setup(&mut chat, &id);
    let first = preview(&chat, &id, "A", Some(1));
    let second = preview(&chat, &id, "B", Some(2));
    let selected = chat
        .select_chat_target(&auth(), &choose("select", &first, 1))
        .unwrap();
    let events = chat.events(0).unwrap();
    assert_eq!(
        chat.select_chat_target(&auth(), &choose("stale", &second, 1))
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
    let bypass = SaveMessage {
        request_id: "bypass".into(),
        chat_id: id.clone(),
        expected_revision: selected.chat.revision,
        target_id: Some(second.id.clone()),
        draft_revision: None,
        reference_ids: vec![],
        text: "未确认升级".into(),
    };
    assert_eq!(
        chat.save_message(&auth(), &bypass).unwrap_err().code,
        code::TARGET_MISMATCH
    );
    assert_eq!(chat.events(0).unwrap(), events);
    assert!(chat.exec().sends.is_empty());
    assert_eq!(chat.harness().spend_count(), 0);
}

fn reject_cross_environment() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let id = create(&mut chat, "start", "切换").id;
    setup(&mut chat, &id);
    let a = preview(&chat, &id, "A", Some(1));
    let b = preview(&chat, &id, "B", Some(2));
    chat.select_chat_target(&auth(), &choose("select", &a, 1))
        .unwrap();
    assert!(observe(&mut chat, &id, "A", 1, 1, &["m7"]));
    chat.harness_mut().add_grant("A", Some("m7"), 1);
    let old = save_msg(&mut chat, "old", &id, 2, "留在本地");
    let next = chat
        .select_chat_target(&auth(), &choose("upgrade", &b, old.chat_revision))
        .unwrap();
    assert!(!observe(&mut chat, &id, "A", 1, 99, &["m7"]));
    let new = save_msg(&mut chat, "new", &id, next.chat.revision, "新原话");
    let send = request("no-grant", &id, &new.message.id, "B");
    assert_eq!(
        chat.send_message(&auth(), &send).unwrap(),
        SendVerdict::Blocked("catalog".into())
    );
    assert!(observe(&mut chat, &id, "B", 2, 1, &["m7"]));
    assert_eq!(
        chat.send_message(&auth(), &send).unwrap_err().code,
        code::NOT_PERMITTED
    );
    chat.harness_mut().add_grant("B", Some("m7"), 1);
    let old_thread = request("old-thread", &id, &new.message.id, "A");
    assert_eq!(
        chat.send_message(&auth(), &old_thread).unwrap_err().code,
        code::NOT_PERMITTED
    );
    let referenced = chat
        .save_message(
            &auth(),
            &SaveMessage {
                request_id: "explicit".into(),
                chat_id: id.clone(),
                expected_revision: new.chat_revision,
                text: "带引用".into(),
                target_id: None,
                draft_revision: None,
                reference_ids: vec![old.message.id.clone()],
            },
        )
        .unwrap();
    let old_ref = request("old-ref", &id, &referenced.message.id, "B");
    assert_eq!(
        chat.send_message(&auth(), &old_ref).unwrap_err().code,
        code::NOT_PERMITTED
    );
    // 纠正归属也不等于确认转发历史。
    chat.correct_message_target(
        &auth(),
        &handoff::api::chat::CorrectMessageTarget {
            request_id: "correct".into(),
            chat_id: id.clone(),
            message_id: old.message.id.clone(),
            expected_revision: 1,
            target_id: b.id,
        },
    )
    .unwrap();
    let forwarded = request("forward", &id, &old.message.id, "B");
    assert_eq!(
        chat.send_message(&auth(), &forwarded).unwrap(),
        SendVerdict::Blocked("catalog".into())
    );
    for req in [&send, &old_thread, &old_ref, &forwarded] {
        assert!(chat.attempt(&req.request_id).unwrap().is_none());
    }
    assert!(chat.exec().sends.is_empty() && chat.exec().queries.is_empty());
    assert_eq!(chat.harness().spend_count(), 0);
}

fn reject_invalid_or_changed_identity() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let id = create(&mut chat, "start", "身份").id;
    setup(&mut chat, &id);
    for (bot, version) in [(" ", 1), ("writer", 0), ("writer", -1)] {
        let invalid = ReadChat {
            chat_id: Some(id.clone()),
            route_id: Some("A".into()),
            bot_id: Some(bot.into()),
            bot_config_version: Some(version),
            ..read_req("targets")
        };
        assert_eq!(
            chat.read_chat(&auth(), &invalid).unwrap_err().code,
            code::INVALID
        );
    }
    let target = preview(&chat, &id, "A", Some(1));
    let select = choose("select", &target, 1);
    let mut foreign = auth();
    foreign.account_id = "another".into();
    foreign.profile_id = "prof1".into();
    assert_eq!(
        chat.select_chat_target(&foreign, &select).unwrap_err().code,
        code::TARGET_MISMATCH
    );
    assert!(chat.selected_target(&auth(), &id).unwrap().is_none());
    chat.select_chat_target(&auth(), &select).unwrap();
    // 旧版已写入的无效候选也不能趁新修订生效。
    let legacy = preview(&chat, &id, "B", Some(2));
    chat.db
        .execute(
            "UPDATE chat_targets SET bot_config_version=0 WHERE id=?",
            [&legacy.id],
        )
        .unwrap();
    let events = chat.events(0).unwrap();
    let bad = choose("legacy", &legacy, 2);
    assert_eq!(
        chat.select_chat_target(&auth(), &bad).unwrap_err().code,
        code::TARGET_MISMATCH
    );
    assert_eq!(chat.events(0).unwrap(), events);
    assert_eq!(
        chat.selected_target(&auth(), &id).unwrap().as_ref(),
        Some(&target)
    );
    let mut drift = chat.harness().routes["A"].clone();
    drift.source_id = "different".into();
    chat.harness_mut().add_route(drift);
    assert!(!observe(&mut chat, &id, "A", 1, 1, &["m7"]));
    chat.harness_mut().routes.clear();
    assert_eq!(chat.selected_target(&auth(), &id).unwrap(), Some(target));
    let mut denied = auth();
    denied.read = false;
    assert_eq!(
        chat.selected_target(&denied, &id).unwrap_err().code,
        code::NOT_PERMITTED
    );
    assert_eq!(
        (chat.exec().sends.len(), chat.harness().spend_count()),
        (0, 0)
    );
}

fn reject_stale_same_route() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let id = create(&mut chat, "start", "同环境").id;
    setup(&mut chat, &id);
    let v1 = preview(&chat, &id, "A", Some(1));
    chat.select_chat_target(&auth(), &choose("select", &v1, 1))
        .unwrap();
    assert!(observe(&mut chat, &id, "A", 1, 1, &["m7"]));
    let ReadChatResult::Targets(view) = chat
        .read_chat(
            &auth(),
            &ReadChat {
                chat_id: Some(id.clone()),
                route_id: Some("A".into()),
                bot_id: Some("writer".into()),
                bot_config_version: Some(2),
                ..read_req("targets")
            },
        )
        .unwrap()
    else {
        panic!("targets")
    };
    assert_eq!(view.missing, ["catalog"]);
    let v2 = view.target.unwrap();
    assert_eq!(
        chat.selected_target(&auth(), &id).unwrap().as_ref(),
        Some(&v1)
    );
    let first = save_msg(&mut chat, "old", &id, 2, "旧版原话");
    chat.harness_mut().add_grant("A", Some("m7"), 1);
    let send = request("pending", &id, &first.message.id, "A");
    assert_eq!(
        chat.send_message(&auth(), &send).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    let next = chat
        .select_chat_target(&auth(), &choose("upgrade", &v2, first.chat_revision))
        .unwrap();
    assert!(!observe(&mut chat, &id, "A", 1, 100, &["m7"]));
    assert!(observe(&mut chat, &id, "A", 2, 1, &["m7"]));
    let second = save_msg(&mut chat, "new", &id, next.chat.revision, "新版原话");
    chat.harness_mut().add_grant("A", Some("m7"), 1);
    let waiting = request("waiting", &id, &second.message.id, "A");
    assert_eq!(
        chat.send_message(&auth(), &waiting).unwrap_err().code,
        code::WRITE_LOCK_HELD
    );
    assert!(chat.attempt("waiting").unwrap().is_none());
    assert_eq!(chat.selected_target(&auth(), &id).unwrap(), Some(v2));
    assert_pin(&chat, "pending", &v1);
    assert_eq!(
        (chat.exec().sends.len(), chat.harness().spend_count()),
        (1, 1)
    );
}

fn reject_handoff_after_clear() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let id = create(&mut chat, "start", "清除").id;
    setup(&mut chat, &id);
    let a = preview(&chat, &id, "A", Some(1));
    chat.select_chat_target(&auth(), &choose("select", &a, 1))
        .unwrap();
    let old = save_msg(&mut chat, "old", &id, 2, "原话");
    let clear = SelectChatTarget {
        target_id: None,
        ..choose("clear", &a, old.chat_revision)
    };
    let cleared = chat.select_chat_target(&auth(), &clear).unwrap();
    assert!(chat.selected_target(&auth(), &id).unwrap().is_none());
    let plain = preview(&chat, &id, "B", None);
    let choice = choose("plain", &plain, cleared.chat.revision);
    let next = chat.select_chat_target(&auth(), &choice).unwrap();
    assert!(observe(&mut chat, &id, "B", next.selection, 1, &["m7"]));
    chat.harness_mut().add_grant("B", Some("m7"), 1);
    let new = save_msg(&mut chat, "ordinary", &id, next.chat.revision, "普通消息");
    let inherited = request("inherited", &id, &new.message.id, "A");
    assert_eq!(
        chat.send_message(&auth(), &inherited).unwrap_err().code,
        code::NOT_PERMITTED
    );
    assert_eq!(chat.harness().spend_count(), 0);
    assert!(chat.exec().sends.is_empty());
    // 重选同一普通目标也不允许旧消息、旧线程成为新请求。
    let again = choose("again", &plain, new.chat_revision);
    let reselected = chat.select_chat_target(&auth(), &again).unwrap();
    assert!(observe(
        &mut chat,
        &id,
        "B",
        reselected.selection,
        1,
        &["m7"]
    ));
    let before = request("before", &id, &new.message.id, "B");
    assert_eq!(
        chat.send_message(&auth(), &before).unwrap(),
        SendVerdict::Blocked("catalog".into())
    );
    let new = save_msg(
        &mut chat,
        "current",
        &id,
        reselected.chat.revision,
        "普通消息",
    );
    let fresh = request("fresh", &id, &new.message.id, "B");
    assert_eq!(
        chat.send_message(&auth(), &fresh).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(chat.exec().sends.len(), 1);
    assert_eq!(chat.exec().sends[0].text, "普通消息");
    assert_eq!(chat.harness().spend_count(), 1);
}

fn reject_saved_version_drift() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let id = create(&mut chat, "start", "同一路由").id;
    setup(&mut chat, &id);
    let target = preview(&chat, &id, "A", Some(1));
    let choice = choose("select", &target, 1);
    chat.select_chat_target(&auth(), &choice).unwrap();
    assert!(observe(&mut chat, &id, "A", 1, 1, &["m7"]));
    let msg = save_msg(&mut chat, "old", &id, 2, "不能转交");
    chat.harness_mut().add_grant("A", Some("m7"), 1);
    let sql = "UPDATE chat_targets SET bot_config_version=2 WHERE id=?";
    assert_eq!(chat.db.execute(sql, [target.id]).unwrap(), 1);
    assert!(!observe(&mut chat, &id, "A", 1, 2, &["m7"]));
    let req = request("drift", &id, &msg.message.id, "A");
    let error = chat.send_message(&auth(), &req).unwrap_err();
    assert_eq!(error.code, code::TEMPORARILY_UNAVAILABLE);
    assert!(chat.attempt("drift").unwrap().is_none());
    assert_eq!(chat.harness().spend_count(), 0);
    assert!(chat.exec().sends.is_empty());
}
