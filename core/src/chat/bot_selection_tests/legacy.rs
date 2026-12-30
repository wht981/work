//! 旧普通目录没有切换时的消息序号。同一路由、甚至相同目标也可能已换过选择。
use super::*;

#[test]
fn b3_c03_legacy_same_route() {
    check_legacy(None);
}

#[test]
fn b3_c03_legacy_missing_or_ambiguous_receipts() {
    for change in [
        "DELETE FROM chat_requests WHERE request_id='new'",
        "DELETE FROM chat_requests WHERE request_id='again'",
        "INSERT INTO chat_requests SELECT 'duplicate',principal,action,input,result
           FROM chat_requests WHERE request_id='new'",
        "INSERT INTO chat_requests SELECT 'duplicate',principal,action,input,
           json_set(result,'$.chat.targetId','other') FROM chat_requests WHERE request_id='again'",
        "UPDATE chat_requests SET result=json_set(result,'$.message.targetId','other')
           WHERE request_id='new'",
        "UPDATE chat_requests SET result=json_remove(result,'$.chat_revision')
           WHERE request_id='new'",
        "UPDATE chat_requests SET result=json_set(result,'$.chat_revision',999)
           WHERE request_id='new'",
        "UPDATE chat_requests SET result=json_set(result,'$.chat.revision',
           CAST(json_extract(result,'$.chat.revision') AS TEXT)) WHERE request_id='again'",
    ] {
        check_legacy(Some(change));
    }
}

fn blocked(chat: &mut TestChat, id: &str, message: &str, key: &str) {
    let send = request(key, id, message, "A");
    let result = chat.send_message(&auth(), &send);
    assert_eq!(
        (chat.exec().sends.len(), chat.harness().spend_count()),
        (0, 0)
    );
    assert_eq!(result.unwrap(), SendVerdict::Blocked("catalog".into()));
    assert!(chat.attempt(key).unwrap().is_none());
}

fn check_legacy(change: Option<&str>) {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let id = create(&mut chat, "start", "旧版同一路由").id;
    setup(&mut chat, &id);
    let bot = preview(&chat, &id, "A", Some(1));
    chat.select_chat_target(&auth(), &choose("bot", &bot, 1))
        .unwrap();
    let old = save_msg(&mut chat, "old", &id, 2, "只给 Bot");
    let clear = SelectChatTarget {
        target_id: None,
        ..choose("clear", &bot, old.chat_revision)
    };
    let cleared = chat.select_chat_target(&auth(), &clear).unwrap();
    let plain = preview(&chat, &id, "A", None);
    let choice = choose("plain", &plain, cleared.chat.revision);
    let selected = chat.select_chat_target(&auth(), &choice).unwrap();
    let prior = save_msg(&mut chat, "prior", &id, selected.chat.revision, "上个选择");
    let again = choose("again", &plain, prior.chat_revision);
    let current = chat.select_chat_target(&auth(), &again).unwrap();
    assert!(observe(&mut chat, &id, "A", current.selection, 1, &["m7"]));
    // 仅当前普通目标收到目录，恢复 40a0615 的存储形态。
    chat.db
        .execute(
            "DELETE FROM chat_catalog WHERE selection<>?",
            [current.selection],
        )
        .unwrap();
    chat.db
        .execute(
            "UPDATE chat_catalog SET model_ids=json_set(
        json_remove(model_ids,'$.local_history'),'$.after_sequence',NULL)",
            [],
        )
        .unwrap();
    chat.harness_mut().add_grant("A", Some("m7"), 1);
    let new = save_msg(&mut chat, "new", &id, current.chat.revision, "新原话");
    if let Some(sql) = change {
        assert_eq!(chat.db.execute(sql, []).unwrap(), 1);
        return blocked(&mut chat, &id, &new.message.id, "ambiguous");
    }

    chat.correct_message_target(
        &auth(),
        &handoff::api::chat::CorrectMessageTarget {
            request_id: "correct".into(),
            chat_id: id.clone(),
            message_id: old.message.id.clone(),
            expected_revision: 1,
            target_id: plain.id,
        },
    )
    .unwrap();
    blocked(&mut chat, &id, &old.message.id, "forward");
    blocked(&mut chat, &id, &prior.message.id, "reused");

    // 只余保存回执能证明旧消息最初指向 Bot。
    chat.db
        .execute("DELETE FROM chat_requests WHERE request_id='bot'", [])
        .unwrap();
    blocked(&mut chat, &id, &old.message.id, "original");
    let send = request("fresh", &id, &new.message.id, "A");
    assert_eq!(
        chat.send_message(&auth(), &send).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(
        (chat.exec().sends.len(), chat.harness().spend_count()),
        (1, 1)
    );
    assert_eq!(chat.exec().sends[0].text, "新原话");
}
