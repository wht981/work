use super::{
    fixture::*,
    ports::{Catalog, Wire},
    sending::assert_sent,
};
use records::chat::{IncomingReceipt, ReceiptKind, ReceiptVerdict};

#[test]
fn v7_j05_normal() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire::default();
    let s = user("a");
    let mut chat = create(&core, &s, &mut wire, "same");
    let dir = directory(&mut core, &s, &chat, &mut Catalog::default());
    let d = checkpoint(&core, &s, &chat.id, "keep draft");
    let mut history = vec![];
    for (i, model) in ["A", "B", "A"].into_iter().enumerate() {
        let t = turn(&mut core, &s, &mut chat, &dir, model);
        assert!(observe(&core, &s, &t.obs));
        approve(&core, &s, &t, scope(&s, &t)).unwrap();
        let outcome = send(&core, &s, &mut wire, &t.req).unwrap();
        assert_eq!(wire.sends.len(), i + 1, "{outcome:?}");
        assert_sent(&core, &s, &t, &wire, i, model);
        assert!(
            core.execution_observe_receipt(NOW, &wire.receipt(i, "succeeded"))
                .unwrap()
                .recorded
        );
        history.push(t.message);
        assert_eq!(page(&core, &s, &chat.id, 10, None).messages, history);
        assert_eq!(draft(&core, &s, &chat.id), d);
    }
    assert_eq!(wire.counts(), [3; 4]);
}

#[test]
fn v7_j05_reject() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire::default();
    let s = user("a");
    let mut chat = create(&core, &s, &mut wire, "same");
    let dir = directory(&mut core, &s, &chat, &mut Catalog::default());
    let mut old = turn(&mut core, &s, &mut chat, &dir, "A");
    assert!(observe(&core, &s, &old.obs));
    approve(&core, &s, &old, scope(&s, &old)).unwrap();
    send(&core, &s, &mut wire, &old.req).unwrap();
    let late = wire.receipt(0, "succeeded");
    let proof = core
        .execution_observe_receipt(NOW, &late)
        .unwrap()
        .receipt
        .unwrap();
    let mid = turn(&mut core, &s, &mut chat, &dir, "B");
    let new = turn(&mut core, &s, &mut chat, &dir, "A");
    assert!(old.obs.selection < mid.obs.selection && mid.obs.selection < new.obs.selection);
    assert!(observe(&core, &s, &new.obs));
    old.obs.revision += 100;
    old.obs.model_ids = vec!["B".into()];
    assert!(!observe(&core, &s, &old.obs));
    approve(&core, &s, &new, scope(&s, &new)).unwrap();
    let outcome = send(&core, &s, &mut wire, &new.req).unwrap();
    assert_eq!(wire.sends.len(), 2, "{outcome:?}");
    assert_sent(&core, &s, &new, &wire, 1, "A");
    let mismatch = IncomingReceipt {
        request_id: new.req.request_id.clone(),
        chat_id: chat.id.clone(),
        message_id: old.message.id,
        route_id: old.route.id,
        selection: old.obs.selection,
        generation: old.obs.generation,
        thread: old.req.thread,
        revision: proof.run_revision,
        kind: ReceiptKind::Succeeded,
        harness_id: old.route.harness_id,
        source_id: late.source_id,
        account_id: late.account_id,
        profile_id: late.profile_id,
        evidence_id: proof.evidence_id,
    };
    core.with_chat(&s, CLOCK, None, None, |c| {
        assert_eq!(c.apply_receipt(&mismatch).unwrap(), ReceiptVerdict::Foreign);
        let current = c.attempt(&new.req.request_id).unwrap().unwrap();
        assert_eq!(current.state, "unknown");
        assert!(current.writer);
    });
    assert_eq!(run(&core, &s, &new).state, "unknown");
    assert_eq!(wire.counts(), [2; 4]);
}
