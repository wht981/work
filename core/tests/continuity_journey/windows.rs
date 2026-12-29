use super::{
    fixture::*,
    ports::{Lookup, Wire},
};
use handoff::api::{
    chat::{ReadChat, SaveMessage},
    code,
};
use records::{
    chat::{AttemptState, SendRequest, SendVerdict},
    compose::SessionPrincipal,
    Core,
};

fn append(core: &Core, s: &SessionPrincipal, t: &Turn) -> String {
    core.with_chat(s, CLOCK, None, None, |chat| {
        let auth = s.chat_auth();
        let records::chat::ReadChatResult::List(list) = chat
            .read_chat(
                &auth,
                &ReadChat {
                    chat_id: None,
                    ..read(&t.req.chat_id, "list")
                },
            )
            .unwrap()
        else {
            panic!("missing chat list")
        };
        let row = list.chats.iter().find(|c| c.id == t.req.chat_id).unwrap();
        chat.save_message(
            &auth,
            &SaveMessage {
                request_id: format!("tail-{}", row.id),
                chat_id: row.id.clone(),
                expected_revision: row.revision,
                text: "相同正文".into(),
                reference_ids: vec![],
                target_id: None,
                draft_revision: None,
            },
        )
        .unwrap()
        .message
        .id
    })
}

#[test]
fn w8_s10_normal() {
    let db = Scratch::new();
    let mut a = db.open();
    let mut b = db.open();
    let mut wire = Wire::default();
    let (left, right) = (user("left"), user("right"));
    let t = ready(&mut a, &left, &mut wire);
    let u = ready(&mut b, &right, &mut wire);
    let tail_a = append(&a, &left, &t);
    let tail_b = append(&b, &right, &u);
    assert_ne!(tail_a, tail_b);
    let first = page(&a, &left, &t.req.chat_id, 1, None);
    assert_eq!(first.messages, [t.message.clone()]);
    let cursor = first.cursor.unwrap().id;
    let saved = checkpoint(&a, &left, &t.req.chat_id, "留在 A");
    let unknown = send(&a, &left, &mut wire, &t.req).unwrap();
    assert_eq!(unknown, SendVerdict::Attempt(AttemptState::Unknown));
    let late = wire.receipt(0, "accepted");
    let other = checkpoint(&b, &right, &u.req.chat_id, "留在 B");
    send(&b, &right, &mut wire, &u.req).unwrap();
    let before = run(&b, &right, &u);
    drop((a, b));

    let b = db.open();
    assert_eq!(
        page(&b, &right, &u.req.chat_id, 2, None).messages[1].id,
        tail_b
    );
    let a = db.open();
    let second = page(&a, &left, &t.req.chat_id, 1, Some(cursor));
    assert!(second.cursor.is_none());
    assert_eq!(second.messages.len(), 1);
    assert_eq!(second.messages[0].id, tail_a);
    assert_eq!(second.messages[0].chat_id, t.req.chat_id);
    assert_eq!(draft(&a, &left, &t.req.chat_id), saved);
    assert_eq!(draft(&b, &right, &u.req.chat_id), other);
    let mut lookup = Lookup {
        reply: Some(late),
        ..Default::default()
    };
    a.with_chat(&left, CLOCK, None, Some(&mut lookup), |chat| {
        for queried in [true, false] {
            let r = chat
                .reconcile(&left.chat_auth(), &t.req.request_id, "check-a")
                .unwrap();
            assert_eq!(r.queried, queried);
            assert_eq!(r.state, AttemptState::Accepted);
        }
    });
    assert_eq!(lookup.calls.len(), 1);
    assert_eq!(lookup.calls[0].run_id, wire.sends[0].run_id);
    assert_eq!(run(&a, &left, &t).state, "accepted");
    assert_eq!(run(&b, &right, &u), before);
    assert_eq!(send(&b, &right, &mut wire, &u.req).unwrap(), unknown);
    assert_eq!(wire.counts(), [2; 4]);
    assert!(wire.answers.is_empty() && wire.stops.is_empty());
}

#[test]
fn w8_s10_reject() {
    let db = Scratch::new();
    let mut a = db.open();
    let mut b = db.open();
    let (left, right) = (user("left"), user("right"));
    let mut wire = Wire::default();
    let t = ready(&mut a, &left, &mut wire);
    let u = ready(&mut b, &right, &mut wire);
    append(&a, &left, &t);
    let cursor = page(&a, &left, &t.req.chat_id, 1, None).cursor.unwrap();
    for (core, s, turn) in [(&a, &left, &t), (&b, &right, &u)] {
        send(core, s, &mut wire, &turn.req).unwrap();
    }
    let ar = run(&a, &left, &t);
    let br = run(&b, &right, &u);
    drop((a, b));
    let core = db.open();
    core.with_chat(&right, CLOCK, None, None, |chat| {
        let wrong = ReadChat {
            cursor_id: Some(cursor.id),
            ..read(&u.req.chat_id, "messages")
        };
        assert_eq!(
            chat.read_chat(&right.chat_auth(), &wrong).unwrap_err().code,
            code::INVALID
        );
    });
    let mut wrong = wire.receipt(0, "succeeded");
    wrong.run_id = br.id.clone();
    assert!(
        !core
            .execution_observe_receipt(NOW, &wrong)
            .unwrap()
            .recorded
    );
    let mut stale = wire.receipt(0, "accepted");
    stale.generation += 1;
    assert!(
        !core
            .execution_observe_receipt(NOW, &stale)
            .unwrap()
            .recorded
    );
    assert_eq!(run(&core, &left, &t), ar);
    assert_eq!(run(&core, &right, &u), br);
    for (s, turn) in [(&left, &t), (&right, &u)] {
        let steal = SendRequest {
            request_id: format!("take-{}", turn.message.id),
            ..turn.req.clone()
        };
        assert!(send(&core, s, &mut wire, &steal).is_err());
        assert_eq!(run(&core, s, turn).state, "unknown");
    }
    // A misdirected observation must not consume the real event.
    let actual = wire.receipt(0, "succeeded");
    for expected in [true, false] {
        assert_eq!(
            core.execution_observe_receipt(NOW, &actual)
                .unwrap()
                .recorded,
            expected
        );
    }
    assert_eq!(run(&core, &left, &t).state, "succeeded");
    assert_eq!(run(&core, &right, &u), br);
    assert!(core.execution_receipts(&br.id).unwrap().is_empty());
    assert!(wire.answers.is_empty() && wire.stops.is_empty());
    assert_eq!(wire.counts(), [2; 4]);
}
