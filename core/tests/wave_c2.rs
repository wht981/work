//! C2: the parent owns each scratch directory. Only the test transport is
//! synthetic. Core registers, submits, persists and reconciles the real turn.
#[path = "conversation_journey/baseline.rs"]
mod baseline;
#[path = "wave_c2/fault.rs"]
mod fault;
#[path = "conversation_journey/fixture.rs"]
mod fixture;
#[path = "conversation_journey/ports.rs"]
mod ports;

use fault::Cut;
use fixture::*;
use handoff::api::{chat::Draft, execution::Run};
use ports::{Lookup, Wire};
use records::{
    chat::{AttemptState, SendVerdict},
    compose::SessionPrincipal,
    dispatch::ReceiptObservation,
};

struct Case {
    db: Scratch,
    s: SessionPrincipal,
    turn: Turn,
    saved: Draft,
}

impl Case {
    fn prepare() -> Self {
        let db = Scratch::new();
        let s = user("c2");
        let mut wire = Wire::default();
        let turn = ready(&mut db.open(), &s, &mut wire);
        let saved = checkpoint(&db.open(), &s, &turn.req.chat_id, "draft for next turn");
        assert_eq!(wire.counts(), [0; 4]);
        Self { db, s, turn, saved }
    }

    fn interrupt(&self, cut: Cut, counts: [usize; 4]) -> ReceiptObservation {
        let (grant, proof) = fault::interrupt(&self.db, &self.turn, cut, counts);
        let r = run(&self.db.open(), &self.s, &self.turn);
        assert_eq!(r.id, proof.run_id);
        assert_eq!(r.grant_id, grant);
        assert_eq!(proof.source_id, self.s.source_id());
        assert_eq!(proof.account_id, self.s.account_id());
        assert_eq!(proof.profile_id, self.s.profile_id());
        assert_eq!(proof.route_id, self.turn.route.id);
        assert_eq!(proof.generation, self.turn.obs.generation);
        assert_eq!(proof.target_version, r.target_version);
        proof
    }

    // Check both public views. Count committed rows read-only for the spent
    // grant, Dispatch writer and extra attempts not visible by message ID.
    fn reopen(&self, state: AttemptState, writer: bool) -> Run {
        let core = self.db.open();
        let req = &self.turn.req;
        let r = run(&core, &self.s, &self.turn);
        assert_eq!(r.request_id, format!("{}:submit", req.request_id));
        assert_eq!(r.origin_id, req.chat_id);
        assert_eq!(r.target_version, self.turn.message.revision.to_string());
        assert_eq!(r.state, state.as_str());
        assert_eq!(draft(&core, &self.s, &req.chat_id), self.saved);
        let messages = page(&core, &self.s, &req.chat_id, 10, None).messages;
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, req.message_id);
        let mut wire = Wire::default();
        let mut lookup = Lookup::default();
        core.with_chat(&self.s, CLOCK, Some(&mut wire), Some(&mut lookup), |chat| {
            let a = chat.attempt(&req.request_id).unwrap().unwrap();
            assert_eq!(a.request_id, req.request_id);
            assert_eq!(a.route_id, self.turn.route.id);
            let owner: [&str; 4] = serde_json::from_str(&a.thread).unwrap();
            assert_eq!(
                owner,
                [
                    self.s.source_id(),
                    self.s.account_id(),
                    self.s.profile_id(),
                    req.thread.as_str()
                ]
            );
            assert_eq!(a.selection, self.turn.obs.selection);
            assert_eq!(a.state, state.as_str());
            assert_eq!(a.writer, writer);
            assert_eq!(
                chat.send_message(&self.s.chat_auth(), req).unwrap(),
                SendVerdict::Attempt(state)
            );
        });
        assert_eq!(wire.counts(), [0; 4]);
        assert!(wire.answers.is_empty() && wire.stops.is_empty() && lookup.calls.is_empty());
        assert_eq!(self.db.count("SELECT count(*) FROM chat_attempts"), 1);
        assert_eq!(self.db.count("SELECT count(*) FROM dispatch_run"), 1);
        assert_eq!(
            self.db
                .count("SELECT count(*) FROM dispatch_run WHERE writer_held=1"),
            i64::from(writer)
        );
        assert_eq!(self.db.count(
            "SELECT count(*) FROM dispatch_grant g JOIN dispatch_run r ON g.spent_by=r.id AND g.id=r.grant_id"
        ), 1);
        assert_eq!(run(&core, &self.s, &self.turn), r);
        r
    }

    fn query(&self, s: &SessionPrincipal, id: &str, lookup: &mut Lookup) -> AttemptState {
        self.db
            .open()
            .with_chat(s, CLOCK, None, Some(lookup), |chat| {
                chat.reconcile(&s.chat_auth(), &self.turn.req.request_id, id)
                    .unwrap()
                    .state
            })
    }

    fn unknown(&self) -> Run {
        let r = self.reopen(AttemptState::Unknown, true);
        assert_eq!(r.revision, 1);
        assert!(r.native_run_id.is_none());
        assert!(self.db.open().execution_receipts(&r.id).unwrap().is_empty());
        r
    }

    fn verify_proof(&self, proof: &ReceiptObservation, state: AttemptState, writer: bool) {
        let r = self.reopen(state, writer);
        assert_eq!(r.id, proof.run_id);
        assert_eq!(r.native_run_id, proof.native_run_id);
        assert_eq!(r.revision, 2);
        let core = self.db.open();
        let receipts = core.execution_receipts(&r.id).unwrap();
        assert_eq!(receipts.len(), 1);
        let receipt = &receipts[0];
        assert_eq!(receipt.run_id, r.id);
        assert_eq!(receipt.run_revision, r.revision);
        assert_eq!(receipt.source_id, proof.source_id);
        assert_eq!(receipt.target_version, proof.target_version);
        assert_eq!(receipt.event_id, proof.event_id);
        assert_eq!(receipt.evidence_id, proof.evidence_id);
        assert_eq!(receipt.kind, state.as_str());
        let events = core.execution_events().unwrap();
        assert!(!core.execution_observe_receipt(NOW, proof).unwrap().recorded);
        drop(core);
        assert_eq!(self.reopen(state, writer), r);
        let core = self.db.open();
        assert_eq!(core.execution_receipts(&r.id).unwrap(), receipts);
        assert_eq!(core.execution_events().unwrap(), events);
    }
}

#[test]
fn wave_c2_normal() {
    // A definite refusal is durable. In contrast, disappearing during the
    // very same acquisition is unknown until independent evidence arrives.
    let refused = Case::prepare();
    let mut wire = Wire {
        refuse_lease: true,
        ..Wire::default()
    };
    assert_eq!(
        send(&refused.db.open(), &refused.s, &mut wire, &refused.turn.req).unwrap(),
        SendVerdict::Attempt(AttemptState::NotSent)
    );
    assert_eq!(wire.counts(), [1, 0, 0, 0]);
    let r = refused.reopen(AttemptState::NotSent, false);
    let receipts = refused.db.open().execution_receipts(&r.id).unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].kind, "not_sent");
    assert_eq!(receipts[0].evidence_id, "acquire-failed");
    let mut lookup = Lookup::default();
    assert_eq!(
        refused.query(&refused.s, "refused", &mut lookup),
        AttemptState::NotSent
    );
    assert!(lookup.calls.is_empty());

    for (cut, counts, expected, writer) in [
        (
            Cut::DuringAcquire,
            [1, 0, 0, 0],
            AttemptState::NotSent,
            false,
        ),
        (Cut::LostReply, [1; 4], AttemptState::Accepted, true),
    ] {
        let case = Case::prepare();
        let proof = case.interrupt(cut, counts);
        let original = case.unknown();
        let mut lookup = Lookup {
            reply: Some(proof.clone()),
            ..Lookup::default()
        };
        for id in ["recover", "recover", "again"] {
            assert_eq!(case.query(&case.s, id, &mut lookup), expected);
        }
        assert_eq!(lookup.calls.len(), 1);
        let q = &lookup.calls[0];
        assert_eq!(q.run_id, original.id);
        assert_eq!(q.grant_id, original.grant_id);
        assert_eq!(q.scope_id, original.scope_id);
        assert_eq!(q.source_id, proof.source_id);
        assert_eq!(q.account_id, proof.account_id);
        assert_eq!(q.profile_id, proof.profile_id);
        assert_eq!(q.route_ref, proof.route_id);
        assert_eq!(q.generation, proof.generation);
        assert_eq!(q.target_id, case.turn.message.id);
        assert_eq!(q.target_version, proof.target_version);
        assert_eq!(q.content_ref, scope(&case.s, &case.turn).content_ref);
        case.verify_proof(&proof, expected, writer);
    }
}

#[test]
fn exit_after_receipt_commit() {
    fault::run_child_if_requested();
    let case = Case::prepare();
    let proof = case.interrupt(Cut::ReceiptCommitted, [1; 4]);
    let core = case.db.open();
    let r = run(&core, &case.s, &case.turn);
    assert_eq!(r.state, "accepted");
    assert_eq!(core.execution_receipts(&r.id).unwrap().len(), 1);
    drop(core);
    // Dispatch committed before Chat got control back. Projection must use
    // that local receipt without a second lookup or another send.
    let mut lookup = Lookup::default();
    assert_eq!(
        case.query(&case.s, "local", &mut lookup),
        AttemptState::Accepted
    );
    assert!(lookup.calls.is_empty());
    case.verify_proof(&proof, AttemptState::Accepted, true);
}

#[test]
fn wave_c2_reject() {
    let case = Case::prepare();
    let proof = case.interrupt(Cut::AfterWrite, [1, 1, 1, 0]);
    let original = case.unknown();
    let events = case.db.open().execution_events().unwrap();
    let mut lookup = Lookup::default();
    let offline = case.s.clone().offline();
    assert_eq!(
        case.query(&offline, "offline", &mut lookup),
        AttemptState::Unknown
    );
    let other = principal(case.s.source_id(), "other", case.s.profile_id());
    case.db
        .open()
        .with_chat(&other, CLOCK, None, Some(&mut lookup), |chat| {
            assert!(chat
                .reconcile(&other.chat_auth(), &case.turn.req.request_id, "foreign")
                .is_err());
        });
    assert!(lookup.calls.is_empty());
    assert_eq!(case.unknown(), original);

    // A silent peer and same-ID success claims with the wrong owner or
    // generation must all leave the original attempt live and unacknowledged.
    let mut terminal = proof;
    terminal.kind = "succeeded".into();
    terminal.event_id = "completion".into();
    terminal.evidence_id = "completion-proof".into();
    let mut foreign = terminal.clone();
    foreign.account_id = "other".into();
    let mut stale = terminal.clone();
    stale.generation += 1;
    let mut empty = terminal.clone();
    empty.evidence_id.clear();
    let mut unrelated = terminal.clone();
    unrelated.run_id = "unrelated".into();
    for (id, response) in [
        ("timeout", None),
        ("other-account", Some(foreign)),
        ("stale", Some(stale)),
        ("missing-proof", Some(empty)),
        ("wrong-run", Some(unrelated)),
    ] {
        lookup.reply = response;
        let before = lookup.calls.len();
        for _ in 0..2 {
            assert_eq!(case.query(&case.s, id, &mut lookup), AttemptState::Unknown);
            assert_eq!(lookup.calls.len(), before + 1);
            assert_eq!(case.unknown(), original);
        }
    }
    let mut rival = case.turn.req.clone();
    rival.request_id = "competing-request".into();
    let mut wire = Wire::default();
    assert!(send(&case.db.open(), &case.s, &mut wire, &rival).is_err());
    assert_eq!(wire.counts(), [0; 4]);
    assert_eq!(case.db.open().execution_events().unwrap(), events);
    assert_eq!(case.unknown(), original);

    // A fresh lookup with the genuine event must still work. Rejected
    // observations must not reserve its ID or prevent a later recovery.
    lookup.reply = Some(terminal.clone());
    let before = lookup.calls.len();
    assert_eq!(
        case.query(&case.s, "restored", &mut lookup),
        AttemptState::Succeeded
    );
    assert_eq!(lookup.calls.len(), before + 1);
    case.verify_proof(&terminal, AttemptState::Succeeded, false);
}
