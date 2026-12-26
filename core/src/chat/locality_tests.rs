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
