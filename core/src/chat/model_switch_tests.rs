//! 同环境的模型切换。路由号和模型显示名都不能单独证明身份。
use super::tests::{auth, observe, rig, route, select_target, send, send_ready};
use super::SendVerdict;

#[test]
fn v2_j02_reject() {
    for changed in [
        "account",
        "profile",
        "source",
        "environment",
        "model",
        "missing",
    ] {
        let mut db = crate::storage::memory().unwrap();
        let mut chat = rig(&mut db);
        let (id, message, _) = send_ready(&mut chat, "identity");
        assert!(observe(&mut chat, &id, "route-A", 1, 2, &["m7", "m8"]));
        let mut drift = chat.harness().routes["route-A"].clone();
        match changed {
            "account" => drift.account_id.push('2'),
            "profile" => drift.profile_id.push('2'),
            "source" => drift.source_id.push('2'),
            "environment" => drift.harness_id.push('2'),
            "model" => drift.model_id = Some("m8".into()),
            _ => drift.model_id = None,
        }
        chat.harness_mut()
            .add_grant(&drift.harness_id, drift.model_id.as_deref(), 1);
        chat.harness_mut().add_route(drift);
        assert_eq!(
            send(&mut chat, "wrong", &id, &message).unwrap(),
            SendVerdict::Blocked("catalog".into()),
            "{changed}"
        );
        assert!(!observe(&mut chat, &id, "route-A", 1, 3, &["m7", "m8"]));
        assert!(chat.attempt("wrong").unwrap().is_none());
        assert_eq!(
            (chat.exec().sends.len(), chat.harness().spend_count()),
            (0, 0)
        );
    }
}

#[test]
fn v2_j05_reject() {
    switch_checks();
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (id, first, rev) = send_ready(&mut chat, "repeat");
    chat.harness_mut()
        .add_route(route("route-B", &id, "A", Some("m8"), 1));
    let (rev, _, _) = select_target(&mut chat, "choose-b", &id, rev, "route-B");
    let (_, selection, _) = select_target(&mut chat, "choose-a", &id, rev, "route-A");
    assert_eq!(selection, 3);
    assert!(!observe(&mut chat, &id, "route-A", 1, 99, &["m7"]));
    assert!(observe(&mut chat, &id, "route-A", 3, 1, &["m7"]));
    assert_eq!(
        send(&mut chat, "stale", &id, &first).unwrap(),
        SendVerdict::Blocked("catalog".into())
    );
    assert_eq!(
        (chat.exec().sends.len(), chat.harness().spend_count()),
        (0, 0)
    );
}

fn switch_checks() {
    use super::tests::{read_req, receipt, save_msg};
    use super::{AttemptState, ReadChatResult, ReceiptKind, ReceiptVerdict};
    use handoff::api::chat::{ReadChat, SelectChatTarget};
    use handoff::api::code;
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (id, old, rev) = send_ready(&mut chat, "aba");
    let old_target = super::store::get_chat(chat.db, &id)
        .unwrap()
        .unwrap()
        .target_id;
    let mut choose = SelectChatTarget {
        request_id: "switch".into(),
        chat_id: id.clone(),
        expected_revision: rev,
        target_id: None,
        location_id: None,
    };
    for (environment, bot) in [("other", false), ("A", true), ("A", false)] {
        chat.harness_mut()
            .add_route(route("second", &id, environment, Some("m8"), 1));
        let ReadChatResult::Targets(page) = chat
            .read_chat(
                &auth(),
                &ReadChat {
                    chat_id: Some(id.clone()),
                    route_id: Some("second".into()),
                    bot_id: bot.then(|| "bot".into()),
                    bot_config_version: bot.then_some(1),
                    ..read_req("targets")
                },
            )
            .unwrap()
        else {
            panic!("target")
        };
        choose.target_id = Some(page.target.unwrap().id);
        if bot || environment != "A" {
            assert_eq!(
                chat.switch_model(&auth(), &choose).unwrap_err().code,
                code::TARGET_MISMATCH
            );
            assert_eq!(super::store::selection(chat.db, &id).unwrap(), 1);
        }
    }
    let second = chat.switch_model(&auth(), &choose).unwrap();
    choose.request_id = "return".into();
    choose.target_id = old_target;
    choose.expected_revision = second.chat.revision;
    let third = chat.switch_model(&auth(), &choose).unwrap();
    assert_eq!(third.selection, 3);
    assert!(observe(&mut chat, &id, "route-A", 3, 1, &["m7"]));
    assert!(!observe(&mut chat, &id, "route-A", 1, 99, &[]));
    assert_eq!(
        send(&mut chat, "old", &id, &old).unwrap(),
        SendVerdict::Blocked("catalog".into())
    );
    let new = save_msg(&mut chat, "new", &id, third.chat.revision, "新 A");
    send(&mut chat, "K", &id, &new.message.id).unwrap();
    let current = receipt(
        &chat,
        "K",
        &id,
        &new.message.id,
        1,
        ReceiptKind::Succeeded,
        "proof",
    );
    let before = chat.attempt("K").unwrap().unwrap();
    let mut foreign = current.clone();
    foreign.selection = 1;
    assert_eq!(
        chat.apply_receipt(&foreign).unwrap(),
        ReceiptVerdict::Foreign
    );
    foreign = current.clone();
    foreign.account_id.push('2');
    assert_eq!(
        chat.apply_receipt(&foreign).unwrap(),
        ReceiptVerdict::Foreign
    );
    assert_eq!(chat.attempt("K").unwrap().unwrap(), before);
    assert_eq!(
        chat.apply_receipt(&current).unwrap(),
        ReceiptVerdict::Applied(AttemptState::Succeeded)
    );
    assert_eq!(
        chat.apply_receipt(&current).unwrap(),
        ReceiptVerdict::Duplicate
    );
    assert_eq!(
        (chat.exec().sends.len(), chat.harness().spend_count()),
        (1, 1)
    );
    assert_eq!(chat.exec().sends[0].text, "新 A");
    assert!(chat.exec().sends[0].reference_ids.is_empty());
}
