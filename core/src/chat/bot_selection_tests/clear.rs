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

fn check_clear(catalog: Catalog) {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let id = create(&mut chat, "start", "清除").id;
    setup(&mut chat, &id);
    let a = preview(&chat, &id, "A", Some(1));
    chat.select_chat_target(&auth(), &choose("select", &a, 1))
        .unwrap();
    let old = save_msg(&mut chat, "old", &id, 2, "原话");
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
        ..choose("clear", &a, old.chat_revision)
    };
    let cleared = chat.select_chat_target(&auth(), &clear).unwrap();
    assert!(chat.selected_target(&auth(), &id).unwrap().is_none());
    drop(chat);
    let mut chat = rig(&mut db);
    chat.harness_mut()
        .add_route(route("B", &id, "B", Some("m7"), 1));
    let plain = preview(&chat, &id, "B", None);
    let choice = choose("plain", &plain, cleared.chat.revision);
    let next = chat.select_chat_target(&auth(), &choice).unwrap();
    assert!(observe(&mut chat, &id, "B", next.selection, 1, &["m7"]));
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

#[test]
fn b3_c03_preview_does_not_restrict_ordinary_chat() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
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
