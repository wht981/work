use super::tests::{auth, checkpoint_req, receipt, rig, send, send_ready};
use super::{AttemptState, ReceiptKind, ReceiptVerdict, SendVerdict};
use handoff::api::chat::SaveMessage;

#[test]
fn freeze_only_saved_message_references_in_original_order() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (id, _, revision) = send_ready(&mut chat, "freeze");
    let saved = chat
        .save_message(
            &auth(),
            &SaveMessage {
                request_id: "refs".into(),
                chat_id: id.clone(),
                expected_revision: revision,
                text: String::new(),
                reference_ids: vec!["z".into(), "a".into(), "z".into()],
                target_id: None,
                draft_revision: None,
            },
        )
        .unwrap()
        .message;
    let draft = chat.open_draft(&auth(), &id).unwrap();
    let mut change = checkpoint_req("later", &id, &draft.id, draft.revision, "新草稿", 2, 1);
    change.reference_ids = vec!["draft-only".into()];
    chat.save_checkpoint(&auth(), &change).unwrap();
    let dispatch = send(&mut chat, "K", &id, &saved.id).unwrap();
    assert_eq!(dispatch, SendVerdict::Attempt(AttemptState::Unknown));
    let frozen = &chat.exec().sends[0];
    assert_eq!(frozen.reference_ids, ["z", "a"]);
    assert_eq!(frozen.message_revision, saved.revision);
    assert!(frozen.text.is_empty());
    chat.harness_mut().routes.clear();
    assert_eq!(send(&mut chat, "K", &id, &saved.id).unwrap(), dispatch);
    assert_eq!(chat.exec().sends.len(), 1);
    assert_eq!(chat.harness().spend_count(), 1);
}

#[test]
fn foreign_generation_cannot_release_writer_or_consume_evidence() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (id, message, _) = send_ready(&mut chat, "late");
    send(&mut chat, "K", &id, &message).unwrap();
    let before = chat.attempt("K").unwrap().unwrap();
    assert!(before.writer);
    let valid = receipt(&chat, "K", &id, &message, 1, ReceiptKind::Succeeded, "done");
    let mut other = valid.clone();
    other.generation += 1;
    assert_eq!(chat.apply_receipt(&other).unwrap(), ReceiptVerdict::Foreign);
    assert_eq!(chat.attempt("K").unwrap().unwrap(), before);
    assert_eq!(
        chat.apply_receipt(&valid).unwrap(),
        ReceiptVerdict::Applied(AttemptState::Succeeded)
    );
    assert!(!chat.attempt("K").unwrap().unwrap().writer);
    assert_eq!(
        chat.apply_receipt(&valid).unwrap(),
        ReceiptVerdict::Duplicate
    );
}

#[test]
fn failed_receipt_insert_rolls_back_state_and_writer() {
    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (id, message, _) = send_ready(&mut chat, "rollback");
    let original = send(&mut chat, "K", &id, &message).unwrap();
    let before = chat.attempt("K").unwrap().unwrap();
    let done = receipt(&chat, "K", &id, &message, 1, ReceiptKind::Succeeded, "done");
    chat.db
        .execute_batch(
            "CREATE TEMP TRIGGER reject_receipt BEFORE INSERT ON chat_receipts
         WHEN EXISTS(SELECT 1 FROM chat_attempts WHERE request_id='K' AND writer=0)
         BEGIN SELECT RAISE(ABORT,'receipt interrupted'); END;",
        )
        .unwrap();
    let err = chat.apply_receipt(&done).unwrap_err();
    assert!(err.reason.contains("receipt interrupted"));
    assert_eq!(chat.attempt("K").unwrap().unwrap(), before);
    chat.db
        .execute_batch("DROP TRIGGER reject_receipt")
        .unwrap();
    assert_eq!(send(&mut chat, "K", &id, &message).unwrap(), original);
    assert_eq!(chat.exec().sends.len(), 1);
    assert_eq!(
        chat.apply_receipt(&done).unwrap(),
        ReceiptVerdict::Applied(AttemptState::Succeeded)
    );
}

#[test]
fn reconcile_a_cannot_consume_b_receipt() {
    check_directed_reconcile("A");
}

#[test]
fn reconcile_b_cannot_consume_a_receipt() {
    check_directed_reconcile("B");
}

fn check_directed_reconcile(request: &str) {
    use super::tests::{create, observe, route, save_msg, select_target};

    let mut db = crate::storage::memory().unwrap();
    let mut chat = rig(&mut db);
    let (a, m, _) = send_ready(&mut chat, "first");
    let b = create(&mut chat, "another-chat", "B").id;
    chat.harness_mut()
        .add_route(route("route-B", &b, "B", Some("m7"), 1));
    let (rev, selection, _) = select_target(&mut chat, "other-s", &b, 1, "route-B");
    chat.harness_mut().add_grant("B", Some("m7"), 1);
    assert!(observe(&mut chat, &b, "route-B", selection, 1, &["m7"]));
    let n = save_msg(&mut chat, "other-m", &b, rev, "other").message.id;
    let unknown = SendVerdict::Attempt(AttemptState::Unknown);
    assert_eq!(send(&mut chat, "A", &a, &m).unwrap(), unknown);
    assert_eq!(send(&mut chat, "B", &b, &n).unwrap(), unknown);
    let first = receipt(&chat, "A", &a, &m, 1, ReceiptKind::Succeeded, "done-A");
    let mut second = receipt(&chat, "B", &b, &n, 1, ReceiptKind::Succeeded, "done-B");
    second.harness_id = "B".into();
    second.source_id = "vendor-B".into();
    let (own, other) = if request == "A" {
        (first, second)
    } else {
        (second, first)
    };
    let before = ["A", "B"].map(|id| chat.attempt(id).unwrap().unwrap());
    assert!(before.iter().all(|attempt| attempt.writer));

    chat.exec_mut().proof = Some(other.clone());
    let result = chat.reconcile(&auth(), request, "Q").unwrap();
    assert!(result.queried);
    assert_eq!(result.state, AttemptState::Unknown);
    assert_eq!(
        ["A", "B"].map(|id| chat.attempt(id).unwrap().unwrap()),
        before
    );
    assert_eq!(send(&mut chat, "A", &a, &m).unwrap(), unknown);
    assert_eq!(send(&mut chat, "B", &b, &n).unwrap(), unknown);

    // 原核对号已使用。新核对号可收原请求的回执，另一份仍能独立入账。
    chat.exec_mut().proof = Some(own);
    let repeated = chat.reconcile(&auth(), request, "Q").unwrap();
    assert!(!repeated.queried);
    assert_eq!(repeated.state, AttemptState::Unknown);
    let matched = chat.reconcile(&auth(), request, "next").unwrap();
    assert!(matched.queried);
    assert_eq!(matched.state, AttemptState::Succeeded);
    assert!(!chat.attempt(request).unwrap().unwrap().writer);
    assert!(chat.attempt(&other.request_id).unwrap().unwrap().writer);
    assert_eq!(
        chat.apply_receipt(&other).unwrap(),
        ReceiptVerdict::Applied(AttemptState::Succeeded)
    );
    assert_eq!(
        chat.apply_receipt(&other).unwrap(),
        ReceiptVerdict::Duplicate
    );
    assert_eq!(chat.exec().queries, ["Q", "next"]);
    assert_eq!(chat.exec().sends.len(), 2);
}
