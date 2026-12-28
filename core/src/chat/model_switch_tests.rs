//! 同环境的模型切换。路由号和模型显示名都不能单独证明身份。
use super::tests::MockExec;
use super::tests::{auth, observe, rig, route, select_target, send, send_ready};
use super::SendVerdict;
use super::{
    Chat, ChatHarnessPort, GrantKey, GrantState, MaterialInfo, MaterialState, RouteSnapshot,
    SendRequest,
};

#[test]
fn v2_j02_reject() {
    reject_unbound_cache();
    rollback_registration();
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
    reconcile_original_after_switch();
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

fn reconcile_original_after_switch() {
    use super::tests::receipt;
    use super::{AttemptState, ReceiptKind, ReceiptVerdict};
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (id, message, rev) = send_ready(&mut chat, "proof");
    send(&mut chat, "K", &id, &message).unwrap();
    let proof = receipt(
        &chat,
        "K",
        &id,
        &message,
        2,
        ReceiptKind::NotSentClaim,
        "zero",
    );
    chat.harness_mut()
        .add_route(route("B", &id, "A", Some("m8"), 1));
    let (_, selection, _) = select_target(&mut chat, "switch-b", &id, rev, "B");
    assert_eq!(
        chat.apply_receipt(&proof).unwrap(),
        ReceiptVerdict::Contradictory
    );

    for fault in ["request", "selection", "revision", "evidence", "account"] {
        let mut wrong = proof.clone();
        match fault {
            "request" => wrong.request_id.push('2'),
            "selection" => wrong.selection = selection,
            "revision" => wrong.revision = 0,
            "evidence" => wrong.evidence_id.clear(),
            _ => wrong.account_id.push('2'),
        }
        chat.exec_mut().proof = Some(wrong);
        let view = chat.reconcile(&auth(), "K", fault).unwrap();
        assert_eq!(view.state, AttemptState::Unknown, "{fault}");
        assert!(chat.attempt("K").unwrap().unwrap().writer);
    }
    chat.exec_mut().proof = Some(proof.clone());
    let checked = chat.reconcile(&auth(), "K", "ok").unwrap();
    assert_eq!(checked.state, AttemptState::NotSent);
    assert!(checked.queried);
    assert_eq!(
        chat.apply_receipt(&proof).unwrap(),
        ReceiptVerdict::Duplicate
    );
    assert_eq!(chat.exec().queries.len(), 6);
    assert_eq!(chat.exec().sends.len(), 1);
    assert_eq!(chat.harness().spend_count(), 1);
    drop(chat);

    let mut chat = rig(&mut db);
    let attempt = chat.attempt("K").unwrap().unwrap();
    assert!(!attempt.writer);
    assert_eq!(attempt.revision, 2);
    assert_eq!(super::store::selection(chat.db, &id).unwrap(), selection);
    assert!(!chat.reconcile(&auth(), "K", "again").unwrap().queried);
    assert_eq!(
        send(&mut chat, "K", &id, &message).unwrap(),
        SendVerdict::Attempt(AttemptState::NotSent)
    );
    assert!(chat.exec().sends.is_empty() && chat.exec().queries.is_empty());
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

fn reject_unbound_cache() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (id, message, _) = send_ready(&mut chat, "legacy");
    chat.db
        .execute("UPDATE chat_catalog SET model_ids=?", [r#"["m7"]"#])
        .unwrap();
    assert_eq!(
        send(&mut chat, "send", &id, &message).unwrap(),
        SendVerdict::Blocked("catalog".into())
    );
    assert_eq!(chat.harness().spend_count(), 0);
    assert!(observe(&mut chat, &id, "route-A", 1, 2, &["m7"]));
    send(&mut chat, "send", &id, &message).unwrap();
    assert_eq!(chat.exec().sends.len(), 1);
}

// 仅证明 Chat 交接登记的时序，不假设组合层使用哪张预留表。
struct RegistrationProbe {
    route: RouteSnapshot,
    calls: std::cell::Cell<usize>,
}

impl ChatHarnessPort for RegistrationProbe {
    fn route(&self, id: &str) -> Option<RouteSnapshot> {
        (id == self.route.route_id).then(|| self.route.clone())
    }
    fn grant(&self, _: &GrantKey) -> Option<GrantState> {
        Some(GrantState::Fresh)
    }
    fn now(&self) -> i64 {
        1000
    }
    fn online(&self) -> bool {
        true
    }
    fn read_live(&self, _: &GrantKey) -> bool {
        false
    }
    fn material(&self, _: &str) -> Option<MaterialInfo> {
        None
    }
    fn material_version(&self, _: &str, _: &str) -> MaterialState {
        MaterialState::Missing
    }

    fn spend_grant(&self, tx: &rusqlite::Transaction<'_>, key: &GrantKey) -> bool {
        let json: String = tx
            .query_row(
                "SELECT frozen FROM chat_attempts a WHERE a.rowid=last_insert_rowid()
             AND a.request_id='atomic' AND a.state='unknown'
             AND NOT EXISTS (SELECT 1 FROM chat_requests r WHERE r.request_id=a.request_id)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let frozen: super::FrozenSend = serde_json::from_str(&json).unwrap();
        assert_eq!(frozen.route_id, self.route.route_id);
        assert_eq!(frozen.model_id, key.model_id);
        self.calls.set(self.calls.get() + 1);
        self.calls.get() > 1
    }
}

fn rollback_registration() {
    let mut db = crate::storage::memory().unwrap();
    let mut setup = rig(&mut db);
    let (id, message, _) = send_ready(&mut setup, "rollback");
    let probe = RegistrationProbe {
        route: setup.harness().routes["route-A"].clone(),
        calls: 0.into(),
    };
    drop(setup);
    let mut chat = Chat::new(&db, probe, MockExec::default()).unwrap();
    let req = SendRequest {
        request_id: "atomic".into(),
        chat_id: id,
        message_id: message,
        thread: "route-A".into(),
    };
    assert!(chat.send_message(&auth(), &req).is_err());
    assert!(chat.attempt("atomic").unwrap().is_none());
    assert!(chat.exec().sends.is_empty());
    assert_eq!(chat.harness().calls.get(), 1);
    let sent = chat.send_message(&auth(), &req).unwrap();
    assert_eq!(chat.send_message(&auth(), &req).unwrap(), sent);
    let wrong = SendRequest {
        thread: "other".into(),
        ..req
    };
    assert_eq!(
        chat.send_message(&auth(), &wrong).unwrap_err().code,
        handoff::api::code::REQUEST_MISMATCH
    );
    assert_eq!(
        (chat.harness().calls.get(), chat.exec().sends.len()),
        (2, 1)
    );
}
