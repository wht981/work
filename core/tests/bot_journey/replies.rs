use crate::{fixture::*, support::Lab};
use handoff::api::{chat::Message, coordination::Bot, events::*, execution::Run, ApiError};
use records::{
    chat::SaveMessageResult,
    compose::{chat_event_to_incoming, SessionPrincipal},
    dispatch::ReceiptObservation,
    Core,
};

// The planning revision has no verified Bot callback. Inherent Core methods
// take precedence on B5. A missing entry must fail even the rejection case.
trait MissingCallback {
    fn compose_register_bot_reply(
        &self,
        _: &SessionPrincipal,
        _: i64,
        _: &ReceiptObservation,
        _: &str,
    ) -> Result<SaveMessageResult, ApiError> {
        panic!("B5 compose_register_bot_reply unavailable on this commit")
    }
}
impl MissingCallback for Core {}

fn started() -> (Lab, Bot, Turn, Run) {
    let mut l = Lab::new();
    let b = l.bot();
    let t = l.prepare(Some(&b));
    l.grant(&t);
    l.wire.acknowledge = true;
    let r = l.submit(&t, Some(&b));
    assert_eq!(r.state, "accepted");
    (l, b, t, r)
}

fn reply(l: &mut Lab, index: usize, kind: &str, text: &str) -> Message {
    let obs = l.wire.receipt(index, kind);
    let result = l.core.execution_observe_receipt(NOW, &obs).unwrap();
    assert!(result.recorded, "{:?}", result.reason);
    let run = result.run.unwrap();
    assert_eq!(run.id, obs.run_id);
    let register = || {
        l.core
            .compose_register_bot_reply(&l.s, CLOCK, &obs, text)
            .unwrap()
    };
    let saved = register();
    assert!(
        !l.core
            .execution_observe_receipt(NOW, &obs)
            .unwrap()
            .recorded
    );
    assert_eq!(register().message, saved.message);
    assert_eq!(saved.message.source_run_id.as_ref(), Some(&run.id));
    assert_eq!(saved.message.author_id, run.bot_id);
    assert_eq!(saved.message.route_id.as_ref(), Some(&obs.route_id));
    assert_eq!(saved.message.text.as_deref(), Some(text));
    l.chat = l.current();
    saved.message
}

fn query(l: &Lab) -> ViewQuery {
    ViewQuery {
        id: "bot-history".into(),
        entry: "Chat".into(),
        anchor_id: l.chat.id.clone(),
        scope_id: l.s.scope().into(),
        mode: "progress".into(),
        term: None,
        day: None,
        zone: None,
        limit: 20,
    }
}

fn stream(l: &Lab) {
    let q = query(l);
    l.core
        .compose_query_view(
            &l.s,
            CLOCK,
            &QueryView {
                query_id: q.id.clone(),
                page_cursor_id: None,
            },
            &q,
        )
        .unwrap();
    let mut stream = l
        .core
        .compose_message_stream(&l.s, CLOCK, &q.id, 0)
        .unwrap();
    let rows = l
        .core
        .with_chat(&l.s, CLOCK, None, None, |c| c.events(0).unwrap());
    let messages = page(&l.core, &l.s, &l.chat.id, 20, None).messages;
    let saved: Vec<_> = rows
        .iter()
        .filter(|e| e.kind == "MessageSaved" && e.chat_id == l.chat.id)
        .collect();
    assert_eq!(saved.len(), messages.len());
    for (row, msg) in saved.into_iter().zip(messages) {
        assert_eq!(row.message_id.as_ref(), Some(&msg.id));
        let event = chat_event_to_incoming(row, "archive", l.s.account_id());
        l.core
            .compose_ingest_message(
                &l.s,
                CLOCK,
                &mut stream,
                msg.sequence.try_into().unwrap(),
                event,
            )
            .unwrap();
    }
    assert_eq!(stream.gap(), None);
    let events = l
        .core
        .execution_events()
        .unwrap()
        .iter()
        .map(|e| records::compose::execution_event_to_incoming(e, "archive", l.s.account_id()))
        .filter(|e| matches!(e.kind.as_str(), "RunChanged" | "ReceiptRecorded"))
        .collect::<Vec<_>>();
    assert!(!events.is_empty());
    let outcomes = l.core.compose_ingest_events(&l.s, CLOCK, events).unwrap();
    for outcome in outcomes {
        assert!(
            !matches!(outcome, records::events::IngestOutcome::Quarantined { .. }),
            "{outcome:?}"
        );
    }
}

fn history(l: &Lab, bot: &Bot, run: &Run, messages: &[Message]) {
    let q = query(l);
    let cached = l
        .core
        .compose_query_view(
            &l.s,
            CLOCK,
            &QueryView {
                query_id: q.id.clone(),
                page_cursor_id: None,
            },
            &q,
        )
        .unwrap();
    assert_origin(&cached.rows, bot, run, messages);
    let rows = l
        .core
        .compose_rebuild_view(
            &l.s,
            CLOCK,
            &RebuildView {
                query_id: query(l).id,
            },
        )
        .unwrap()
        .rows;
    assert_origin(&rows, bot, run, messages);
}

fn assert_origin(rows: &[ViewRow], bot: &Bot, run: &Run, messages: &[Message]) {
    let version = bot.config_version.to_string();
    for (kind, id) in messages
        .iter()
        .map(|m| ("Message", &m.id))
        .chain([("Run", &run.id)])
    {
        let found: Vec<_> = rows
            .iter()
            .filter(|r| r.source_kind == kind && &r.source_id == id)
            .collect();
        assert_eq!(found.len(), 1, "{kind} {id} missing or duplicated");
        let row = found[0];
        assert_eq!(row.version.as_ref(), Some(&version));
        if kind == "Run" {
            assert!(
                row.summary.ends_with("succeeded"),
                "missing terminal state: {row:?}"
            );
        }
        for fact in [
            format!("bot:{}", bot.id),
            format!("botConfigVersion:{version}"),
            format!("run:{}", run.id),
        ] {
            assert!(
                row.provenance.contains(&fact),
                "{fact} missing from {:?}",
                row.provenance
            );
        }
    }
}

#[test]
fn b8_c05_normal() {
    let (mut l, b, t, r) = started();
    let other = l.config("other", None, "review").unwrap().bot;
    l.choose(Some(&other));
    let part = reply(&mut l, 0, "progress", "first");
    let end = reply(&mut l, 0, "succeeded", "last");
    stream(&l);
    let l = l.reopen();
    let messages = page(&l.core, &l.s, &l.chat.id, 10, None).messages;
    assert_eq!(messages, [t.message, part.clone(), end.clone()]);
    history(&l, &b, &r, &[part, end]);
    assert_eq!(l.wire.counts(), [1; 4]);
}

#[test]
fn b8_c05_reject() {
    let (l, _, t, r) = started();
    let progress = l.wire.receipt(0, "progress");
    assert!(
        l.core
            .execution_observe_receipt(NOW, &progress)
            .unwrap()
            .recorded
    );
    let mut foreign = progress.clone();
    foreign.account_id = "wrong".into();
    let mut unknown = progress.clone();
    unknown.run_id = "absent".into();
    for bad in [foreign, unknown] {
        assert!(
            !l.core
                .execution_observe_receipt(NOW, &bad)
                .unwrap()
                .recorded
        );
        assert!(l
            .core
            .compose_register_bot_reply(&l.s, CLOCK, &bad, "foreign")
            .is_err());
    }
    assert!(l.core.execution_revoke_read_grant("read-one").unwrap());
    assert!(l
        .core
        .compose_register_bot_reply(&l.s, CLOCK, &progress, "withdrawn")
        .is_err());
    let l = l.reopen();
    assert_eq!(
        page(&l.core, &l.s, &l.chat.id, 10, None).messages,
        [t.message]
    );
    assert_eq!(l.core.execution_receipts(&r.id).unwrap().len(), 2);
    assert_eq!(l.wire.counts(), [1; 4]);
}

#[test]
fn b8_c08_normal() {
    let (mut l, b, first, r) = started();
    let new = l.config("upgrade", Some(&b), "explain").unwrap().bot;
    assert_eq!(new.config_version, 2);
    assert_eq!(l.current().target_id, first.message.target_id);
    let second = l.prepare(Some(&new));
    assert_ne!(first.message.target_id, second.message.target_id);
    l.blocked(&second);
    let late = reply(&mut l, 0, "succeeded", "old reply");
    assert_eq!(l.chat.target_id, second.message.target_id);
    l.grant(&second);
    let r2 = l.submit(&second, Some(&new));
    assert_ne!(r.id, r2.id);
    let end = reply(&mut l, 1, "succeeded", "new reply");
    stream(&l);
    let l = l.reopen();
    l.frozen(&first, &b);
    l.frozen(&second, &new);
    history(&l, &b, &r, &[late]);
    history(&l, &new, &r2, &[end]);
    assert_eq!(l.wire.counts(), [2; 4]);
    assert_eq!(l.ledger(), [2; 3]);
}

#[test]
fn b8_c08_reject() {
    let (mut l, old, t, r) = started();
    let new = l.config("edit", Some(&old), "explain").unwrap().bot;
    let next = l.prepare(Some(&new));
    l.grant(&next);
    let paused = l.change(&new, "disabled", None).unwrap();
    let impact = l.coord(|d, db| {
        d.preview_bot_impact(db, &l.s.actor_context(), NOW, &paused.id)
            .unwrap()
    });
    assert_eq!(impact.inflight_runs, [r.id.clone()]);
    assert!(!impact.can_delete);
    l.blocked(&next);
    let late = reply(&mut l, 0, "succeeded", "before pause");
    assert_eq!(l.chat.target_id, next.message.target_id);
    stream(&l);
    let mut l = l.reopen();
    history(&l, &old, &r, &[late]);
    l.frozen(&t, &old);
    l.blocked(&next);
    assert_eq!(l.ledger(), [1; 3]);
    assert_eq!(l.wire.counts(), [1; 4]);
}
