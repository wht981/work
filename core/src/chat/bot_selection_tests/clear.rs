//! 清空目标不授权携带先前环境的线程，即使旧库尚未收到目录。
use super::*;

enum Catalog {
    Current,
    Missing,
    Legacy,
}

pub(super) fn reject_handoff_after_clear() {
    check_clear(Catalog::Current);
}

#[test]
fn b3_c03_clear_without_catalog() {
    check_clear(Catalog::Missing);
}

#[test]
fn b3_c03_clear_without_history_flag() {
    check_clear(Catalog::Legacy);
}

#[test]
fn b3_c03_precleared_before_catalog() {
    check_legacy(Catalog::Missing, Upgrade::AfterClear);
}

#[test]
fn b3_c03_precleared_after_catalog() {
    check_legacy(Catalog::Legacy, Upgrade::AfterClear);
}

#[test]
fn b3_c03_plain_already_selected() {
    check_legacy(Catalog::Legacy, Upgrade::AfterPlainSelection);
}

#[test]
fn b3_c03_only_selection_receipt() {
    check_legacy(Catalog::Missing, Upgrade::ReceiptOnly);
}

#[test]
fn b3_c03_only_message_link() {
    check_legacy(Catalog::Missing, Upgrade::MessageOnly);
}

enum Upgrade {
    BeforeClear,
    AfterClear,
    AfterPlainSelection,
    ReceiptOnly,
    MessageOnly,
}

fn check_clear(catalog: Catalog) {
    check_legacy(catalog, Upgrade::BeforeClear);
}

fn check_legacy(catalog: Catalog, upgrade: Upgrade) {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let id = create(&mut chat, "start", "清除").id;
    setup(&mut chat, &id);
    let a = preview(&chat, &id, "A", Some(1));
    chat.select_chat_target(&auth(), &choose("select", &a, 1))
        .unwrap();
    let old = (!matches!(upgrade, Upgrade::ReceiptOnly))
        .then(|| save_msg(&mut chat, "old", &id, 2, "原话"));
    let revision = old.as_ref().map_or(2, |saved| saved.chat_revision);
    // 40a0615 选择时不写目录，收到目录后也没有 Bot 或本地历史标记。
    match catalog {
        Catalog::Current => {}
        Catalog::Missing => {
            let sql = "DELETE FROM chat_catalog WHERE chat_id=? AND selection=1";
            assert_eq!(chat.db.execute(sql, [&id]).unwrap(), 1);
        }
        Catalog::Legacy => {
            assert!(observe(&mut chat, &id, "A", 1, 1, &["m7"]));
            let sql = "UPDATE chat_catalog SET model_ids=json_set(
                json_remove(model_ids,'$.bot','$.local_history'),'$.after_sequence',NULL)
                WHERE chat_id=? AND selection=1";
            assert_eq!(chat.db.execute(sql, [&id]).unwrap(), 1);
        }
    }
    chat.harness_mut().routes.remove("A");
    let clear = SelectChatTarget {
        target_id: None,
        ..choose("clear", &a, revision)
    };
    let cleared = chat.select_chat_target(&auth(), &clear).unwrap();
    assert!(chat.selected_target(&auth(), &id).unwrap().is_none());
    if !matches!(upgrade, Upgrade::BeforeClear) {
        // 40a0615 的清空只递增选择序号，未留下限制标记。
        let sql = "DELETE FROM chat_catalog WHERE chat_id=? AND selection=2";
        chat.db.execute(sql, [&id]).unwrap();
    }
    if matches!(upgrade, Upgrade::MessageOnly) {
        let sql = "DELETE FROM chat_requests WHERE request_id='select'";
        assert_eq!(chat.db.execute(sql, []).unwrap(), 1);
    }
    drop(chat);
    let mut chat = rig(&mut db);
    chat.harness_mut()
        .add_route(route("B", &id, "B", Some("m7"), 1));
    let plain = preview(&chat, &id, "B", None);
    let choice = choose("plain", &plain, cleared.chat.revision);
    let next = chat.select_chat_target(&auth(), &choice).unwrap();
    assert!(observe(&mut chat, &id, "B", next.selection, 1, &["m7"]));
    if matches!(upgrade, Upgrade::AfterPlainSelection) {
        // 旧库已选普通 B、已收到目录，升级后无须再次选择即可尝试发送。
        let sql = "UPDATE chat_catalog SET model_ids=json_set(
            json_remove(model_ids,'$.local_history'),'$.after_sequence',NULL)
            WHERE chat_id=? AND selection=3";
        assert_eq!(chat.db.execute(sql, [&id]).unwrap(), 1);
    }
    chat.harness_mut().add_grant("B", Some("m7"), 1);
    let new = save_msg(&mut chat, "ordinary", &id, next.chat.revision, "普通消息");
    let inherited = request("inherited", &id, &new.message.id, "A");
    let result = chat.send_message(&auth(), &inherited);
    assert_eq!(
        (chat.exec().sends.len(), chat.harness().spend_count()),
        (0, 0)
    );
    assert_eq!(result.unwrap_err().code, code::NOT_PERMITTED);
    assert!(chat.attempt("inherited").unwrap().is_none());

    if matches!(upgrade, Upgrade::AfterPlainSelection) {
        let old_id = old.unwrap().message.id;
        chat.correct_message_target(
            &auth(),
            &handoff::api::chat::CorrectMessageTarget {
                request_id: "correct".into(),
                chat_id: id.clone(),
                message_id: old_id.clone(),
                expected_revision: 1,
                target_id: plain.id,
            },
        )
        .unwrap();
        let forward = request("forward", &id, &old_id, "B");
        assert_eq!(
            chat.send_message(&auth(), &forward).unwrap(),
            SendVerdict::Blocked("catalog".into())
        );
        assert!(chat.attempt("forward").unwrap().is_none());
        assert_eq!(chat.harness().spend_count(), 0);
        assert!(chat.exec().sends.is_empty());
        return send_fresh(&mut chat, &id, &new.message.id);
    }

    reselect_plain(&mut chat, &id, &plain, new);
}

fn reselect_plain(
    chat: &mut TestChat,
    id: &str,
    plain: &ChatTarget,
    new: crate::chat::SaveMessageResult,
) {
    // 重选同一普通目标也不允许旧消息、旧线程成为新请求。
    let again = choose("again", plain, new.chat_revision);
    let reselected = chat.select_chat_target(&auth(), &again).unwrap();
    assert!(observe(chat, id, "B", reselected.selection, 1, &["m7"]));
    let before = request("before", id, &new.message.id, "B");
    assert_eq!(
        chat.send_message(&auth(), &before).unwrap(),
        SendVerdict::Blocked("catalog".into())
    );
    let new = save_msg(chat, "current", id, reselected.chat.revision, "普通消息");
    send_fresh(chat, id, &new.message.id);
}

fn send_fresh(chat: &mut TestChat, id: &str, message: &str) {
    let fresh = request("fresh", id, message, "B");
    assert_eq!(
        chat.send_message(&auth(), &fresh).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(chat.exec().sends.len(), 1);
    assert_eq!(chat.exec().sends[0].text, "普通消息");
    assert_eq!(chat.harness().spend_count(), 1);
}

#[test]
fn b3_c03_preview_does_not_restrict_ordinary_chat() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let other = create(&mut chat, "other", "另一对话").id;
    setup(&mut chat, &other);
    let bot = preview(&chat, &other, "A", Some(1));
    chat.select_chat_target(&auth(), &choose("select", &bot, 1))
        .unwrap();
    save_msg(&mut chat, "other-msg", &other, 2, "另一对话的原话");
    let id = create(&mut chat, "start", "普通对话").id;
    setup(&mut chat, &id);
    preview(&chat, &id, "A", Some(1));
    let plain = preview(&chat, &id, "B", None);
    let clear = SelectChatTarget {
        target_id: None,
        ..choose("clear", &plain, 1)
    };
    let cleared = chat.select_chat_target(&auth(), &clear).unwrap();
    let choice = choose("plain", &plain, cleared.chat.revision);
    let next = chat.select_chat_target(&auth(), &choice).unwrap();
    assert!(observe(&mut chat, &id, "B", next.selection, 1, &["m7"]));
    chat.harness_mut().add_grant("B", Some("m7"), 1);
    let msg = save_msg(&mut chat, "new", &id, next.chat.revision, "普通消息");
    let send = request("send", &id, &msg.message.id, "ordinary-thread");
    assert_eq!(
        chat.send_message(&auth(), &send).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(chat.exec().sends[0].thread, "ordinary-thread");
    assert_eq!(chat.harness().spend_count(), 1);
}
