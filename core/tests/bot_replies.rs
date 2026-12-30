//! B5 uses the ordinary counting port and isolated SQLite fixture. The only
//! synthetic upstream input is the B3/B4 pin, absent on the planning commit.
#[path = "conversation_journey/baseline.rs"]
mod baseline;
#[path = "conversation_journey/fixture.rs"]
mod fixture;
#[path = "conversation_journey/ports.rs"]
mod ports;

use fixture::*;
use handoff::api::{chat::SelectChatTarget, events::*};
use ports::Wire;
use records::{
    chat::ReadChatResult,
    compose::{chat_event_to_incoming, execution_event_to_incoming, SessionPrincipal},
    events::{Failure, IncomingEvent, IngestOutcome},
    Core,
};
use rusqlite::Connection;

fn setup() -> (Scratch, SessionPrincipal, Wire, Turn) {
    let db = Scratch::new();
    let s = user("a");
    let mut wire = Wire::default();
    let mut core = db.open();
    let turn = ready(&mut core, &s, &mut wire);
    let s = SessionPrincipal::for_user(
        s.user_id(),
        s.source_id(),
        s.account_id(),
        s.profile_id(),
        "archive",
        &turn.route.scope_id,
        &[
            "read",
            "write",
            "external_read",
            "execute",
            "approve",
            "disclose",
        ],
    );
    send(&core, &s, &mut wire, &turn.req).unwrap();
    assert_eq!(wire.counts(), [1; 4]);
    let original = run(&core, &s, &turn);
    assert_eq!(original.state, "unknown");
    drop(core);
    // Simulate ONLY the missing Bot fields. Keep the original request, link,
    // sender, route, message, grant, and all receipt and event journals real.
    let mut conn = Connection::open(&db.0).unwrap();
    let tx = conn.transaction().unwrap();
    assert_eq!(
        tx.execute(
            "UPDATE chat_targets SET bot_id='alpha', bot_config_version=7
        WHERE id=(SELECT target_id FROM chat_chats WHERE id=?1)",
            [&turn.req.chat_id]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        tx.execute(
            "UPDATE chat_attempts SET frozen=json_set(frozen,
        '$.targetId',(SELECT target_id FROM chat_chats WHERE id=chat_attempts.chat_id),
        '$.botId','alpha','$.botConfigVersion',7) WHERE request_id=?1",
            [&turn.req.request_id]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        tx.execute(
            "UPDATE dispatch_run SET bot_id='alpha' WHERE id=?1",
            [&original.id]
        )
        .unwrap(),
        1
    );
    tx.commit().unwrap();
    (db, s, wire, turn)
}

fn switch(
    core: &Core,
    s: &SessionPrincipal,
    t: &Turn,
    bot: &str,
    version: i64,
    revision: i64,
) -> i64 {
    core.with_chat(s, CLOCK, None, None, |c| {
        let auth = s.chat_auth();
        let ReadChatResult::Targets(preview) = c
            .read_chat(
                &auth,
                &handoff::api::chat::ReadChat {
                    route_id: Some(t.route.id.clone()),
                    bot_id: Some(bot.into()),
                    bot_config_version: Some(version),
                    ..read(&t.req.chat_id, "targets")
                },
            )
            .unwrap()
        else {
            panic!("missing target")
        };
        c.select_chat_target(
            &auth,
            &SelectChatTarget {
                request_id: format!("choose-{bot}-{version}"),
                chat_id: t.req.chat_id.clone(),
                expected_revision: revision,
                target_id: Some(preview.target.unwrap().id),
                location_id: None,
            },
        )
        .unwrap()
        .chat
        .revision
    })
}

fn query(s: &SessionPrincipal, t: &Turn) -> ViewQuery {
    ViewQuery {
        id: "bot-progress".into(),
        entry: "Chat".into(),
        anchor_id: t.req.chat_id.clone(),
        scope_id: s.scope().into(),
        mode: "progress".into(),
        term: None,
        day: None,
        zone: None,
        limit: 20,
    }
}

fn rows(core: &Core, s: &SessionPrincipal, q: &ViewQuery) -> Vec<ViewRow> {
    core.compose_query_view(
        s,
        CLOCK,
        &QueryView {
            query_id: q.id.clone(),
            page_cursor_id: None,
        },
        q,
    )
    .unwrap()
    .rows
}

fn last_event(core: &Core, s: &SessionPrincipal) -> IncomingEvent {
    let event = core.execution_events().unwrap().pop().unwrap();
    execution_event_to_incoming(&event, "archive", s.account_id())
}

fn assert_origin(row: &ViewRow, run: &str) {
    for tag in [
        format!("run:{run}"),
        "bot:alpha".into(),
        "botConfigVersion:7".into(),
    ] {
        assert!(row.provenance.contains(&tag), "{row:?}");
    }
    assert_eq!(row.version.as_deref(), Some("7"));
}

#[test]
fn b5_c05_normal() {
    let (db, s, wire, t) = setup();
    let core = db.open();
    let q = query(&s, &t);
    let rev = switch(&core, &s, &t, "alpha", 8, 3);
    switch(&core, &s, &t, "beta", 1, rev);
    assert!(rows(&core, &s, &q).is_empty());
    let obs = wire.receipt(0, "accepted");
    assert!(core.execution_observe_receipt(NOW, &obs).unwrap().recorded);
    let e = last_event(&core, &s);
    assert_eq!(e.kind, "ReceiptRecorded");
    assert!(matches!(
        core.compose_ingest_events(&s, CLOCK, vec![e.clone()])
            .unwrap()[0],
        IngestOutcome::Applied { .. }
    ));
    let saved = rows(&core, &s, &q);
    assert_eq!(saved.len(), 1);
    assert_origin(&saved[0], &obs.run_id);
    let mut stream = core.compose_message_stream(&s, CLOCK, &q.id, 0).unwrap();
    let original = messages(&core, &s);
    assert_eq!(original.len(), 1);
    core.compose_ingest_message(&s, CLOCK, &mut stream, 1, original[0].clone())
        .unwrap();
    let fragments = observe_fragments(&core, &s, &wire, &t);
    replay_fragments(&core, &s, &mut stream);
    let before = rows(&core, &s, &q);
    assert_eq!(before.len(), 4);
    let status = before.iter().find(|r| r.source_kind == "Run").unwrap();
    assert!(status.summary.ends_with("succeeded"));
    assert_origin(status, &obs.run_id);
    for m in &fragments {
        let fragment = before.iter().find(|r| r.source_id == m.id).unwrap();
        assert_origin(fragment, &obs.run_id);
        assert!(!fragment.summary.contains(m.text.as_ref().unwrap()));
    }
    let log = db.count("SELECT count(*) FROM events_log");
    let late = core
        .execution_events()
        .unwrap()
        .iter()
        .filter_map(|event| {
            let incoming = execution_event_to_incoming(event, "archive", s.account_id());
            (incoming.kind == "RunChanged").then_some(incoming)
        })
        .collect();
    core.compose_ingest_events(&s, CLOCK, late).unwrap();
    assert_eq!(db.count("SELECT count(*) FROM events_log"), log);
    drop(core);
    let reopened = db.open();
    assert_eq!(rows(&reopened, &s, &q), before);
    assert_eq!(
        reopened
            .compose_rebuild_view(
                &s,
                CLOCK,
                &RebuildView {
                    query_id: q.id.clone()
                }
            )
            .unwrap()
            .rows,
        before
    );
    assert_eq!(
        page(&reopened, &s, &q.anchor_id, 10, None).messages[1..],
        fragments
    );
    assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 1);
    assert_eq!(db.count("SELECT count(*) FROM dispatch_receipt"), 3);
    assert_eq!(wire.counts(), [1; 4]);
}

#[test]
fn b5_c05_reject() {
    let (db, s, wire, t) = setup();
    let core = db.open();
    let q = query(&s, &t);
    reject_forged_event(&core, &s, &q, &db);
    let accepted = wire.receipt(0, "accepted");
    assert!(
        core.execution_observe_receipt(NOW, &accepted)
            .unwrap()
            .recorded
    );
    let proof = wire.receipt(0, "progress");
    assert!(core
        .compose_register_bot_reply(&s, CLOCK, &proof, "no receipt")
        .is_err());
    assert!(
        core.execution_observe_receipt(NOW, &proof)
            .unwrap()
            .recorded
    );
    let event = last_event(&core, &s);
    reject_foreign_sources(&core, &s, &proof, &event);
    assert_eq!(db.count("SELECT count(*) FROM chat_messages"), 1);
    assert_eq!(db.count("SELECT count(*) FROM events_log"), 0);
    let sub = subscribe(&core, &s, &q);
    for session in [
        s.clone().without_permission("external_read"),
        s.clone().without_permission("write"),
        s.clone().with_grant_expiry(1, CLOCK),
    ] {
        assert!(core
            .compose_register_bot_reply(&session, CLOCK, &proof, "denied")
            .is_err());
    }
    let reply = core
        .compose_register_bot_reply(&s, CLOCK, &proof, "kept")
        .unwrap();
    core.compose_ingest_events(&s, CLOCK, vec![event.clone()])
        .unwrap();
    let cached = core.compose_read_view_changes(&s, CLOCK, &sub).unwrap();
    assert_eq!(cached.rows.len(), 1);
    assert_origin(&cached.rows[0], &proof.run_id);
    assert!(
        core.execution_revoke_read_grants_for_subject(
            s.source_id(),
            s.account_id(),
            s.profile_id()
        )
        .unwrap()
            > 0
    );
    assert!(core
        .compose_register_bot_reply(&s, CLOCK, &proof, "kept")
        .is_err());
    assert!(matches!(
        core.compose_ingest_events(&s, CLOCK, vec![event]),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        core.compose_ingest_events(&s, CLOCK, messages(&core, &s)),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        core.compose_read_view_changes(&s, CLOCK, &sub),
        Err(Failure::Denied)
    ));
    drop(core);
    let reopened = db.open();
    assert!(matches!(
        reopened.compose_rebuild_view(
            &s,
            CLOCK,
            &RebuildView {
                query_id: q.id.clone()
            }
        ),
        Err(Failure::Denied)
    ));
    assert_eq!(
        page(&reopened, &s, &q.anchor_id, 10, None).messages[1],
        reply.message
    );
    assert_eq!(db.count("SELECT count(*) FROM chat_messages"), 2);
    assert_eq!(db.count("SELECT count(*) FROM events_log"), 1);
    assert_eq!(wire.counts(), [1; 4]);
}

fn messages(core: &Core, s: &SessionPrincipal) -> Vec<IncomingEvent> {
    core.with_chat(s, CLOCK, None, None, |chat| {
        chat.events(0)
            .unwrap()
            .iter()
            .filter(|r| r.kind == "MessageSaved")
            .map(|r| chat_event_to_incoming(r, "archive", s.account_id()))
            .collect()
    })
}

fn subscribe(core: &Core, s: &SessionPrincipal, q: &ViewQuery) -> ReadViewChanges {
    let cursor = core
        .compose_query_view(
            s,
            CLOCK,
            &QueryView {
                query_id: q.id.clone(),
                page_cursor_id: None,
            },
            q,
        )
        .unwrap()
        .page
        .change_cursor_id
        .unwrap();
    let sub = core
        .compose_subscribe_view(
            s,
            CLOCK,
            &SubscribeView {
                request_id: "listen".into(),
                query_id: q.id.clone(),
                change_cursor_id: cursor.clone(),
            },
            q,
        )
        .unwrap();
    ReadViewChanges {
        subscription_id: sub.id,
        change_cursor_id: cursor,
    }
}

fn observe_fragments(
    core: &Core,
    s: &SessionPrincipal,
    wire: &Wire,
    t: &Turn,
) -> Vec<handoff::api::chat::Message> {
    let mut fragments = Vec::new();
    for (kind, text) in [("progress", "第一段"), ("succeeded", "末段")] {
        let proof = wire.receipt(0, kind);
        assert!(
            core.execution_observe_receipt(NOW, &proof)
                .unwrap()
                .recorded
        );
        let reply = core
            .compose_register_bot_reply(s, CLOCK, &proof, text)
            .unwrap();
        assert_eq!(reply.message.source_run_id.as_ref(), Some(&proof.run_id));
        assert_eq!(reply.message.author_id.as_deref(), Some("alpha"));
        assert_eq!(reply.message.route_id.as_ref(), Some(&t.route.id));
        assert_eq!(
            core.compose_register_bot_reply(s, CLOCK, &proof, text)
                .unwrap()
                .message,
            reply.message
        );
        assert!(core
            .compose_register_bot_reply(s, CLOCK, &proof, "changed")
            .is_err());
        fragments.push(reply.message);
        let event = last_event(core, s);
        assert!(matches!(
            core.compose_ingest_events(s, CLOCK, vec![event.clone()])
                .unwrap()[0],
            IngestOutcome::Applied { .. }
        ));
        assert_eq!(
            core.compose_ingest_events(s, CLOCK, vec![event]).unwrap(),
            [IngestOutcome::Replayed]
        );
    }
    fragments
}

fn reject_foreign_sources(
    core: &Core,
    s: &SessionPrincipal,
    proof: &records::dispatch::ReceiptObservation,
    event: &IncomingEvent,
) {
    let at_scope = |source: &str, account: &str, profile: &str| {
        SessionPrincipal::for_user(
            s.user_id(),
            source,
            account,
            profile,
            "archive",
            s.scope(),
            &[
                "read",
                "write",
                "external_read",
                "execute",
                "approve",
                "disclose",
            ],
        )
    };
    for foreign in [
        user("a"), // Same actor and account but a different scope.
        s.clone().with_grant_expiry(0, CLOCK + 30),
        s.clone().as_bot_actor(s.actor_id()),
        at_scope("unknown", s.account_id(), s.profile_id()),
        at_scope(s.source_id(), "old", s.profile_id()),
        at_scope(s.source_id(), s.account_id(), "old"),
    ] {
        assert!(core
            .compose_register_bot_reply(&foreign, CLOCK, proof, "foreign")
            .is_err());
        let mut relabeled = event.clone();
        relabeled.account = foreign.account_id().into();
        assert!(core
            .compose_ingest_events(&foreign, CLOCK, vec![relabeled])
            .is_err());
    }
    for field in [
        "accountId",
        "sourceId",
        "routeId",
        "runId",
        "eventId",
        "targetVersion",
        "nativeObjectId",
        "nativeRunId",
        "evidenceId",
        "generation",
    ] {
        let mut changed = serde_json::to_value(proof).unwrap();
        assert!(changed.get(field).is_some());
        changed[field] = if field == "generation" {
            99.into()
        } else {
            "foreign".into()
        };
        let invalid = serde_json::from_value(changed).unwrap();
        assert!(
            core.compose_register_bot_reply(s, CLOCK, &invalid, "unknown")
                .is_err(),
            "{field}"
        );
    }
}

// A cached row cannot survive loss of its evidence, even if the Bot's current
// version happens to match the corrupt attempt.
#[test]
fn pin_mismatch_hides_cached_and_rebuilt_replies() {
    let (db, s, wire, t) = setup();
    let core = db.open();
    let q = query(&s, &t);
    switch(&core, &s, &t, "alpha", 8, 3);
    let sub = subscribe(&core, &s, &q);
    let proof = wire.receipt(0, "succeeded");
    assert!(
        core.execution_observe_receipt(NOW, &proof)
            .unwrap()
            .recorded
    );
    let reply = core
        .compose_register_bot_reply(&s, CLOCK, &proof, "final")
        .unwrap();
    let event = last_event(&core, &s);
    let incoming = messages(&core, &s).pop().unwrap();
    core.compose_ingest_events(&s, CLOCK, vec![incoming.clone(), event.clone()])
        .unwrap();
    assert_eq!(
        core.compose_read_view_changes(&s, CLOCK, &sub)
            .unwrap()
            .rows
            .len(),
        2
    );
    drop(core);
    let conn = Connection::open(&db.0).unwrap();
    assert_eq!(
        conn.execute(
            "UPDATE chat_attempts SET frozen=json_set(frozen,'$.botConfigVersion',8)",
            []
        )
        .unwrap(),
        1
    );
    drop(conn);
    let core = db.open();
    assert!(rows(&core, &s, &q).is_empty());
    assert!(core
        .compose_read_view_changes(&s, CLOCK, &sub)
        .unwrap()
        .rows
        .is_empty());
    assert!(core
        .compose_rebuild_view(&s, CLOCK, &RebuildView { query_id: q.id })
        .is_err());
    assert!(core.compose_ingest_events(&s, CLOCK, vec![event]).is_err());
    assert!(core
        .compose_ingest_events(&s, CLOCK, vec![incoming])
        .is_err());
    assert!(core
        .compose_register_bot_reply(&s, CLOCK, &proof, "final")
        .is_err());
    assert_eq!(reply.message.sequence, 2);
    assert_eq!(db.count("SELECT count(*) FROM events_log"), 2);
    assert_eq!(wire.counts(), [1; 4]);
}

fn replay_fragments(
    core: &Core,
    s: &SessionPrincipal,
    stream: &mut records::events::MessageStream,
) {
    let entries = messages(core, s);
    assert_eq!(entries.len(), 3);
    for n in [3, 3, 2, 2] {
        let results = core
            .compose_ingest_message(s, CLOCK, stream, n, entries[n as usize - 1].clone())
            .unwrap();
        assert!(!results
            .iter()
            .any(|r| matches!(r, IngestOutcome::Quarantined { .. })));
    }
    assert_eq!(stream.gap(), None);
    // Both sequence numbers are behind the cursor, but a terminal fragment
    // replayed at the progress fragment's position isn't an identical frame.
    assert!(matches!(
        core.compose_ingest_message(s, CLOCK, stream, 2, entries[2].clone()),
        Err(Failure::Reset(_))
    ));
}

fn reject_forged_event(core: &Core, s: &SessionPrincipal, q: &ViewQuery, db: &Scratch) {
    let mut forged = last_event(core, s);
    assert_eq!(forged.kind, "RunChanged");
    forged.payload["eventId"] = "unknown".into();
    assert!(core.compose_ingest_events(s, CLOCK, vec![forged]).is_err());
    assert!(rows(core, s, q).is_empty());
    assert_eq!(db.count("SELECT count(*) FROM events_log"), 0);
}
