use super::{
    fixture::*,
    ports::{Lookup, Wire},
};
use handoff::api::{chat::Message, events::*, execution::ReconcileRun, harness::ReadHarness};
use records::{
    chat::{ReadChatResult, RegisterInbound},
    compose::{chat_event_to_incoming, SessionPrincipal},
    events::{Failure, IncomingEvent, ViewPageResult},
    Core,
};

fn query(s: &SessionPrincipal, chat: &str) -> ViewQuery {
    ViewQuery {
        id: format!("query-{chat}"),
        entry: "Chat".into(),
        anchor_id: chat.into(),
        scope_id: s.scope().into(),
        mode: "progress".into(),
        term: None,
        day: None,
        zone: None,
        limit: 20,
    }
}
fn snapshot(core: &Core, s: &SessionPrincipal, q: &ViewQuery) -> Result<ViewPageResult, Failure> {
    core.compose_query_view(
        s,
        CLOCK,
        &QueryView {
            query_id: q.id.clone(),
            page_cursor_id: None,
        },
        q,
    )
}
fn subscribe(core: &Core, s: &SessionPrincipal, q: &ViewQuery, key: &str) -> ReadViewChanges {
    let cursor = snapshot(core, s, q).unwrap().page.change_cursor_id.unwrap();
    let sub = core
        .compose_subscribe_view(
            s,
            CLOCK,
            &SubscribeView {
                query_id: q.id.clone(),
                change_cursor_id: cursor.clone(),
                request_id: key.into(),
            },
            q,
        )
        .unwrap();
    assert_eq!(sub.state, "live");
    ReadViewChanges {
        subscription_id: sub.id,
        change_cursor_id: cursor,
    }
}
fn ids(rows: &[ViewRow]) -> Vec<String> {
    rows.iter()
        .filter(|r| r.source_kind == "Message")
        .map(|r| r.source_id.clone())
        .collect()
}
fn events(core: &Core, s: &SessionPrincipal, chat: &str) -> Vec<IncomingEvent> {
    core.with_chat(s, CLOCK, None, None, |c| {
        c.events(0)
            .unwrap()
            .iter()
            .filter(|row| row.chat_id == chat && row.kind == "MessageSaved")
            .map(|row| chat_event_to_incoming(row, "archive", s.account_id()))
            .collect()
    })
}
fn inbound(core: &Core, s: &SessionPrincipal, chat: &str, num: usize) -> Message {
    core.with_chat(s, CLOCK, None, None, |c| {
        c.register_inbound(
            &s.chat_auth(),
            &RegisterInbound {
                request_id: format!("in-{chat}-{num}"),
                chat_id: chat.into(),
                source: "native".into(),
                author_id: None,
                source_run_id: None,
                source_ref: Some(format!("event-{chat}-{num}")),
                text: Some(format!("reply {num}")),
                reference_ids: vec![],
            },
        )
        .unwrap()
        .message
    })
}
fn read_grant(core: &Core, s: &SessionPrincipal, id: &str) {
    core.execution_register_read_grant(id, s.source_id(), s.account_id(), s.profile_id(), EXP)
        .unwrap();
}
fn rebuild(core: &Core, s: &SessionPrincipal, q: &ViewQuery) -> Result<ViewPageResult, Failure> {
    core.compose_rebuild_view(
        s,
        CLOCK,
        &RebuildView {
            query_id: q.id.clone(),
        },
    )
}

#[test]
fn v7_j04_normal() {
    let db = Scratch::new();
    let core = db.open();
    let s = user("a");
    let mut wire = Wire::default();
    let chat = create(&core, &s, &mut wire, "a");
    read_grant(&core, &s, "live");
    let q = query(&s, &chat.id);
    let sub = subscribe(&core, &s, &q, "listen");
    use super::baseline::BaselineEvents as _;
    let mut stream = core.compose_message_stream(&s, CLOCK, &q.id, 0).unwrap();
    let messages: Vec<_> = (1..=3).map(|n| inbound(&core, &s, &chat.id, n)).collect();
    let expected: Vec<_> = messages.iter().map(|m| m.id.clone()).collect();
    let entries = events(&core, &s, &chat.id);
    assert_eq!(entries.len(), 3);
    for i in [0, 2, 1, 1] {
        core.compose_ingest_message(
            &s,
            CLOCK,
            &mut stream,
            messages[i].sequence.try_into().unwrap(),
            entries[i].clone(),
        )
        .unwrap();
        if i == 2 {
            assert_eq!(
                ids(&snapshot(&core, &s, &q).unwrap().rows),
                expected[..1],
                "sequence 3 visible before 2"
            );
            assert_eq!(stream.gap(), Some(2));
        }
    }
    assert_eq!(stream.gap(), None);
    let mut sub = sub;
    let mut changes = vec![];
    for _ in 0..=entries.len() {
        let batch = core.compose_read_view_changes(&s, CLOCK, &sub).unwrap();
        changes.extend(
            batch
                .changes
                .iter()
                .filter(|c| c.source_kind == "Message")
                .map(|c| c.source_id.clone()),
        );
        if !batch.batch.more {
            break;
        }
        assert!(!batch.changes.is_empty());
        assert_ne!(sub.change_cursor_id, batch.batch.next_cursor_id);
        assert!(changes.len() <= 3);
        sub.change_cursor_id = batch.batch.next_cursor_id;
    }
    let rebuilt = rebuild(&core, &s, &q).unwrap();
    assert_eq!(changes, expected);
    assert_eq!(ids(&rebuilt.rows), expected);
    assert_eq!(wire.counts(), [0; 4]);
}

#[test]
fn v7_j04_reject() {
    let db = Scratch::new();
    let core = db.open();
    let mut wire = Wire::default();
    let s = user("a");
    read_grant(&core, &s, "live");
    let a = create(&core, &s, &mut wire, "a");
    let b = create(&core, &s, &mut wire, "b");
    let qa = query(&s, &a.id);
    let qb = query(&s, &b.id);
    let sub = subscribe(&core, &s, &qb, "listen-b");
    let first = inbound(&core, &s, &a.id, 1);
    inbound(&core, &s, &a.id, 2);
    let late = inbound(&core, &s, &a.id, 3);
    let entries = events(&core, &s, &a.id);
    core.compose_ingest_events(&s, CLOCK, vec![entries[0].clone(), entries[2].clone()])
        .unwrap();
    assert!(core
        .compose_read_view_changes(&s, CLOCK, &sub)
        .unwrap()
        .changes
        .is_empty());
    assert!(ids(&snapshot(&core, &s, &qb).unwrap().rows).is_empty());
    assert!(page(&core, &s, &b.id, 10, None).messages.is_empty());
    let stored = page(&core, &s, &a.id, 10, None).messages;
    assert_eq!(stored[2], late);
    let visible = snapshot(&core, &s, &qa).unwrap();
    assert!(ids(&visible.rows).contains(&first.id));
    assert!(
        visible
            .rows
            .iter()
            .any(|r| r.source_id == late.id && r.gaps.iter().any(|gap| gap.contains('2'))),
        "sequence 2 missing without notice: {:?}",
        ids(&visible.rows)
    );
    assert_eq!(wire.counts(), [0; 4]);
}

#[test]
fn v7_j09_normal() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire::default();
    let s = user("a");
    let t = ready(&mut core, &s, &mut wire);
    let chat = &t.req.chat_id;
    let q = query(&s, chat);
    let sub = subscribe(&core, &s, &q, "history");
    send(&core, &s, &mut wire, &t.req).unwrap();
    let original = run(&core, &s, &t);
    let intent = core
        .harness_register_intent(
            chat,
            &t.route.harness_id,
            "new",
            None,
            None,
            &t.route.scope_id,
            Some(&original.id),
        )
        .unwrap();
    let bound = core
        .harness_bind_session(&intent, "native-a", &original.id, true)
        .unwrap();
    let expected = vec![
        t.message.clone(),
        inbound(&core, &s, chat, 2),
        inbound(&core, &s, chat, 3),
    ];
    core.compose_ingest_events(&s, CLOCK, events(&core, &s, chat))
        .unwrap();
    let batch = core.compose_read_view_changes(&s, CLOCK, &sub).unwrap();
    let d = checkpoint(&core, &s, chat, "keep after reopen");
    let first = page(&core, &s, chat, 2, None);
    assert_eq!(first.messages, expected[..2]);
    drop(core);
    let core = db.open();
    let second = page(&core, &s, chat, 2, Some(first.cursor.unwrap().id));
    assert!(second.cursor.is_none());
    assert_eq!(second.messages, expected[2..]);
    assert_eq!(draft(&core, &s, chat), d);
    assert_eq!(run(&core, &s, &t), original);
    let restored = core
        .harness_read(
            NOW,
            &ReadHarness {
                chat_id: chat.clone(),
                harness_id: Some(t.route.harness_id.clone()),
                session_id: Some(bound.id.clone()),
            },
        )
        .unwrap();
    assert_eq!(restored.sessions, [bound]);
    core.with_chat(&s, CLOCK, None, None, |c| {
        let ReadChatResult::List(list) = c.read_chat(&s.chat_auth(), &read(chat, "list")).unwrap()
        else {
            panic!("expected chats")
        };
        assert_eq!(list.chats[0].target_id, t.message.target_id);
        assert_eq!(
            c.attempt(&t.req.request_id).unwrap().unwrap().route_id,
            t.route.id
        );
    });
    send(&core, &s, &mut wire, &t.req).unwrap();
    assert_eq!(wire.counts(), [1; 4]);
    let expected_ids: Vec<_> = expected.into_iter().map(|m| m.id).collect();
    assert_eq!(ids(&batch.rows), expected_ids);
    assert_eq!(ids(&snapshot(&core, &s, &q).unwrap().rows), expected_ids);
    assert_eq!(ids(&rebuild(&core, &s, &q).unwrap().rows), expected_ids);
}

#[test]
fn v7_j09_reject() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire::default();
    let s = user("a");
    let t = ready(&mut core, &s, &mut wire);
    let id = &t.req.chat_id;
    send(&core, &s, &mut wire, &t.req).unwrap();
    let receipt = wire.receipt(0, "accepted");
    assert!(
        core.execution_observe_receipt(NOW, &receipt)
            .unwrap()
            .recorded
    );
    let first = inbound(&core, &s, id, 2);
    let cursor = page(&core, &s, id, 1, None).cursor.unwrap();
    drop(core);
    let core = db.open();
    let newer = inbound(&core, &s, id, 3);
    let d = checkpoint(&core, &s, id, "latest");
    let mut foreign = receipt.clone();
    foreign.account_id.push_str("-other");
    foreign.kind = "succeeded".into();
    for event in [foreign, receipt] {
        assert!(
            !core
                .execution_observe_receipt(NOW, &event)
                .unwrap()
                .recorded
        );
    }
    let r = run(&core, &s, &t);
    assert_eq!(r.state, "accepted");
    assert_eq!(core.execution_receipts(&r.id).unwrap().len(), 1);
    let late = page(&core, &s, id, 1, Some(cursor.id));
    assert_eq!(late.messages[0], first);
    assert_eq!(
        page(&core, &s, id, 10, None).messages,
        [t.message, first, newer]
    );
    assert_eq!(draft(&core, &s, id), d);
    assert_eq!(wire.counts(), [1; 4]);
}

#[test]
fn v7_j10_normal() {
    super::sending::first_send_with_read_grant(false);
    let db = Scratch::new();
    let core = db.open();
    let s = user("a");
    let mut wire = Wire::default();
    let a = create(&core, &s, &mut wire, "a");
    let b = create(&core, &s, &mut wire, "b");
    read_grant(&core, &s, "old");
    let q = query(&s, &a.id);
    let old = subscribe(&core, &s, &q, "old-sub");
    let dormant = subscribe(&core, &s, &q, "dormant");
    let allowed = inbound(&core, &s, &a.id, 1);
    inbound(&core, &s, &b.id, 1);
    for chat in [&a, &b] {
        core.compose_ingest_events(&s, CLOCK, events(&core, &s, &chat.id))
            .unwrap();
    }
    assert_eq!(ids(&snapshot(&core, &s, &q).unwrap().rows), [allowed.id]);
    assert!(core.execution_revoke_read_grant("old").unwrap());
    assert!(core.compose_read_view_changes(&s, CLOCK, &old).is_err());
    read_grant(&core, &s, "new");
    let fresh = subscribe(&core, &s, &q, "new-sub");
    assert_ne!(fresh.subscription_id, old.subscription_id);
    // There was no read on this subscription between withdrawal and re-grant.
    assert!(core.compose_read_view_changes(&s, CLOCK, &dormant).is_err());
    let next = inbound(&core, &s, &a.id, 2);
    core.compose_ingest_events(&s, CLOCK, events(&core, &s, &a.id))
        .unwrap();
    assert!(core.compose_read_view_changes(&s, CLOCK, &old).is_err());
    assert_eq!(
        ids(&core
            .compose_read_view_changes(&s, CLOCK, &fresh)
            .unwrap()
            .rows),
        [next.id]
    );
    assert_eq!(wire.counts(), [0; 4]);
}

#[test]
fn v7_j10_reject() {
    super::sending::first_send_with_read_grant(true);
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire::default();
    let mut lookup = Lookup::default();
    let s = user("a");
    let t = ready(&mut core, &s, &mut wire);
    send(&core, &s, &mut wire, &t.req).unwrap();
    let r = run(&core, &s, &t);
    let q = query(&s, &t.req.chat_id);
    let sub = subscribe(&core, &s, &q, "before");
    core.compose_ingest_events(&s, CLOCK, events(&core, &s, &t.req.chat_id))
        .unwrap();
    assert_eq!(
        ids(&core
            .compose_read_view_changes(&s, CLOCK, &sub)
            .unwrap()
            .rows),
        [t.message.id.clone()]
    );
    let check = ReconcileRun {
        request_id: "query".into(),
        run_id: r.id,
        expected_revision: r.revision,
    };
    core.execution_reconcile_run(&caller(&s), NOW, &check, &mut lookup)
        .unwrap();
    assert_eq!(lookup.calls.len(), 1);
    assert!(
        core.execution_revoke_read_grants_for_subject(
            s.source_id(),
            s.account_id(),
            s.profile_id()
        )
        .unwrap()
            > 0
    );
    drop(core);
    let core = db.open();
    let mut offline = Lookup::default();
    assert!(core.compose_read_view_changes(&s, CLOCK, &sub).is_err());
    assert!(snapshot(&core, &s, &q).is_err());
    assert!(rebuild(&core, &s, &q).is_err());
    for id in ["query", "other"] {
        assert!(core
            .execution_reconcile_run(
                &caller(&s),
                NOW,
                &ReconcileRun {
                    request_id: id.into(),
                    ..check.clone()
                },
                &mut offline
            )
            .is_err());
    }
    let restricted = s.clone().without_permission("execute");
    let mut fresh = t.req.clone();
    fresh.request_id = "new-after-revoke".into();
    for req in [&t.req, &fresh] {
        assert!(send(&core, &restricted, &mut wire, req).is_err());
    }
    assert_eq!(wire.counts(), [1; 4]);
    assert!(offline.calls.is_empty());
    super::controls::revoked_controls();
}
