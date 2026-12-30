//! B4 uses the ordinary chat facade, explicit decisions and a counting port.
//! Only the synthetic test database is opened by the coordination fixture.
#[path = "conversation_journey/baseline.rs"]
mod baseline;
#[path = "conversation_journey/fixture.rs"]
mod fixture;
#[path = "conversation_journey/ports.rs"]
mod ports;

#[path = "bot_send/environment.rs"]
mod environment;
#[path = "bot_send/interleaving.rs"]
mod interleaving;

use fixture::*;
use handoff::api::{
    chat::{Chat, ReadChat, SelectChatTarget},
    coordination::{Bot, ChangeBotState, SaveBot},
    harness::PreviewSessionRoute,
};
use ports::{Catalog, Wire};
use records::{
    chat::{AttemptState, CatalogObservation, ReadChatResult, SendRequest, SendVerdict},
    compose::{CoordFactsAdapter, CoordHostInputs, SessionPrincipal},
    coordination::{BotConfigDraft, CoordinationDomain},
};
use rusqlite::Connection;

fn save_bot(db: &Scratch, s: &SessionPrincipal, old: Option<&Bot>, model: &str) -> Bot {
    let core = db.open();
    let mut inputs = CoordHostInputs::default();
    let revision = old.map_or(0, |b| b.revision);
    inputs.config_drafts.insert(
        "draft".into(),
        BotConfigDraft {
            duty: format!("synthetic role {revision}"),
            skill_refs: vec![],
            tools: vec![],
            harness_id: Some(s.profile_id().into()),
            model_ref: (!model.is_empty()).then(|| model.into()),
        },
    );
    let facts = CoordFactsAdapter::for_core(&core, s, &inputs);
    CoordinationDomain::new(&facts)
        .save_bot(
            &Connection::open(&db.0).unwrap(),
            &s.actor_context(),
            NOW,
            &SaveBot {
                request_id: format!("bot-{revision}"),
                bot_id: old.map(|b| b.id.clone()),
                expected_revision: revision,
                name: "test".into(),
                config_ref: "draft".into(),
            },
        )
        .unwrap()
        .bot
}

fn state(db: &Scratch, s: &SessionPrincipal, bot: &Bot, next: &str) -> Bot {
    let core = db.open();
    let inputs = CoordHostInputs::default();
    let facts = CoordFactsAdapter::for_core(&core, s, &inputs);
    CoordinationDomain::new(&facts)
        .change_bot_state(
            &Connection::open(&db.0).unwrap(),
            &s.actor_context(),
            NOW,
            &ChangeBotState {
                request_id: format!("state-{}", bot.revision),
                bot_id: bot.id.clone(),
                expected_revision: bot.revision,
                state: next.into(),
                impact_ref: None,
            },
        )
        .unwrap()
        .bot
}

struct Example {
    db: Scratch,
    s: SessionPrincipal,
    chat: Chat,
    dir: Directory,
    bot: Bot,
}

impl Example {
    fn new() -> Self {
        let db = Scratch::new();
        let mut core = db.open();
        let s = user("b4");
        let chat = create(&core, &s, &mut Wire::default(), "B4");
        let mut dir = directory(&mut core, &s, &chat, &mut Catalog::default());
        let s = environment::verify(&mut core, &s, &mut dir);
        let bot = save_bot(&db, &s, None, "A");
        Self {
            db,
            s,
            chat,
            dir,
            bot,
        }
    }

    fn turn(&mut self, version: i64, model: &str) -> Turn {
        let mut core = self.db.open();
        let s = &self.s;
        let route = core
            .harness_preview_route(
                NOW,
                &PreviewSessionRoute {
                    chat_id: self.chat.id.clone(),
                    harness_id: self.dir.caps.harness_id.clone(),
                    selection: self.dir.selection,
                    mode: "new".into(),
                    scope_id: self.dir.caps.scope_id.clone(),
                    model_id: Some(model.into()),
                    session_id: None,
                    source_session_id: None,
                    cutoff_id: None,
                    material_ids: vec![],
                },
            )
            .unwrap()
            .route
            .unwrap();
        let selected = core.with_chat(s, CLOCK, None, None, |c| {
            let ReadChatResult::Targets(p) = c
                .read_chat(
                    &s.chat_auth(),
                    &ReadChat {
                        route_id: Some(route.id.clone()),
                        bot_id: Some(self.bot.id.clone()),
                        bot_config_version: Some(version),
                        ..read(&self.chat.id, "targets")
                    },
                )
                .unwrap()
            else {
                panic!("missing target")
            };
            c.select_chat_target(
                &s.chat_auth(),
                &SelectChatTarget {
                    request_id: format!("select-{}", self.chat.revision),
                    chat_id: self.chat.id.clone(),
                    expected_revision: self.chat.revision,
                    target_id: Some(p.target.unwrap().id),
                    location_id: None,
                },
            )
            .unwrap()
        });
        self.chat = selected.chat;
        let obs = CatalogObservation {
            chat_id: self.chat.id.clone(),
            route_id: route.id.clone(),
            selection: selected.selection,
            generation: self.dir.generation,
            revision: self.dir.caps.revision,
            expires_at: CLOCK + 86400,
            complete: true,
            model_ids: self.dir.caps.model_ids.clone(),
        };
        assert!(observe(&core, s, &obs));
        let message = save(&core, s, &mut self.chat, "only this turn");
        let req = SendRequest {
            request_id: format!("send-{}", message.id),
            chat_id: self.chat.id.clone(),
            message_id: message.id.clone(),
            thread: route.id.clone(),
        };
        Turn {
            route,
            obs,
            message,
            req,
        }
    }

    fn grant(&self, t: &Turn) -> String {
        approve(&self.db.open(), &self.s, t, scope(&self.s, t)).unwrap()
    }

    fn assert_pin(&self, t: &Turn, version: i64, grant: &str) {
        let r = run(&self.db.open(), &self.s, t);
        assert_eq!(r.bot_id.as_deref(), Some(self.bot.id.as_str()));
        let db = Connection::open(&self.db.0).unwrap();
        let json: String = db
            .query_row(
                "SELECT a.frozen FROM chat_attempts a
             JOIN compose_attempt_link l ON l.chat_request_id=a.request_id
             JOIN dispatch_run d ON d.id=l.run_id AND d.grant_id=l.grant_id
             JOIN dispatch_grant g ON g.id=d.grant_id AND g.spent_by=d.id
             JOIN dispatch_event e ON e.kind='RunChanged' AND json_extract(e.payload,'$.runId')=d.id
             WHERE d.id=? AND a.request_id=? AND g.id=?",
                [&r.id, &t.req.request_id, grant],
                |row| row.get(0),
            )
            .unwrap();
        let data: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(data["targetId"], t.message.target_id.as_deref().unwrap());
        assert_eq!(data["botId"], self.bot.id);
        assert_eq!(data["botConfigVersion"], version);
        assert_eq!(data["messageRevision"], t.message.revision);
        assert_eq!(data["messageId"], t.message.id);
        assert_eq!(data["routeId"], t.route.id);
        assert_eq!(data["generation"], t.obs.generation);
        assert_eq!(data["selection"], t.obs.selection);
        assert_eq!(data["modelId"], "A");
        assert_eq!(data["text"], "only this turn");
    }
}

#[test]
fn b4_c04_normal() {
    let mut ex = Example::new();
    let first = ex.turn(1, "A");
    let grant = ex.grant(&first);
    ex.bot = save_bot(&ex.db, &ex.s, Some(&ex.bot), "A");
    assert_eq!(ex.bot.config_version, 2);
    let mut wire = Wire::default();
    let unknown = SendVerdict::Attempt(AttemptState::Unknown);
    assert_eq!(
        send(&ex.db.open(), &ex.s, &mut wire, &first.req).unwrap(),
        unknown
    );
    assert_eq!(wire.counts(), [1; 4]);
    assert_eq!(wire.sends[0].content_ref, scope(&ex.s, &first).content_ref);
    assert_eq!(wire.sends[0].target_id, first.message.id);
    assert_eq!(wire.sends[0].route_ref, first.route.id);
    ex.assert_pin(&first, 1, &grant);

    let second = ex.turn(2, "A");
    let second_grant = ex.grant(&second);
    // A new destination cannot supersede the first unresolved writer.
    assert!(send(&ex.db.open(), &ex.s, &mut wire, &second.req).is_err());
    assert_eq!(wire.counts(), [1; 4]);
    let mut lookup = ports::Lookup {
        reply: Some(wire.receipt(0, "succeeded")),
        ..Default::default()
    };
    let old = ex
        .db
        .open()
        .with_chat(&ex.s, CLOCK, None, Some(&mut lookup), |c| {
            c.reconcile(&ex.s.chat_auth(), &first.req.request_id, "original")
                .unwrap()
        });
    assert_eq!(old.state, AttemptState::Succeeded);
    assert_eq!(lookup.calls.len(), 1);
    assert_eq!(
        send(&ex.db.open(), &ex.s, &mut wire, &second.req).unwrap(),
        unknown
    );
    assert_eq!(
        send(&ex.db.open(), &ex.s, &mut wire, &first.req).unwrap(),
        SendVerdict::Attempt(AttemptState::Succeeded)
    );
    assert_eq!(wire.counts(), [2; 4]);
    ex.assert_pin(&first, 1, &grant);
    ex.assert_pin(&second, 2, &second_grant);

    let plain = Scratch::new();
    let mut core = plain.open();
    let t = ready(&mut core, &ex.s, &mut wire);
    assert_eq!(send(&core, &ex.s, &mut wire, &t.req).unwrap(), unknown);
    assert_eq!(wire.counts(), [3; 4]);
    let plain_run = run(&core, &ex.s, &t);
    assert!(plain_run.bot_id.is_none());
    assert!(core
        .execution_bind_run_context(
            &plain_run.id,
            &records::dispatch::RunContext {
                bot_id: Some(ex.bot.id.clone()),
                ..Default::default()
            }
        )
        .is_err());
    assert!(run(&core, &ex.s, &t).bot_id.is_none());
}

fn zero(ex: &Example, s: &SessionPrincipal, t: &Turn, expected: &str) {
    let mut wire = Wire::default();
    let error = send(&ex.db.open(), s, &mut wire, &t.req).unwrap_err();
    assert_eq!(error.code, expected, "{error:?}");
    assert_eq!(wire.counts(), [0; 4]);
    for table in [
        "chat_attempts",
        "compose_attempt_link",
        "dispatch_run",
        "compose_key_reservation",
    ] {
        assert_eq!(ex.db.count(&format!("SELECT count(*) FROM {table}")), 0);
    }
    assert_eq!(
        ex.db
            .count("SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL"),
        0
    );
    assert_eq!(
        ex.db
            .count("SELECT count(*) FROM dispatch_event WHERE kind='RunChanged'"),
        0
    );
    assert_eq!(
        ex.db
            .count("SELECT count(*) FROM dispatch_request WHERE action='SubmitRun'"),
        0
    );
    assert_eq!(
        page(&ex.db.open(), &ex.s, &t.req.chat_id, 10, None).messages,
        [t.message.clone()]
    );
}

#[test]
fn b4_c04_reject() {
    use handoff::api::code;
    for (version, model) in [(8, "A"), (1, "B")] {
        let mut ex = Example::new();
        let t = ex.turn(version, model);
        ex.grant(&t);
        zero(&ex, &ex.s, &t, code::TEMPORARILY_UNAVAILABLE);
    }
    let mut ex = Example::new();
    let t = ex.turn(1, "A");
    zero(&ex, &ex.s, &t, code::NOT_PERMITTED);
    ex.grant(&t);
    for p in ["read", "execute", "disclose", "external_read"] {
        zero(
            &ex,
            &ex.s.clone().without_permission(p),
            &t,
            code::NOT_PERMITTED,
        );
    }
    zero(
        &ex,
        &ex.s.clone().as_bot_actor(ex.s.user_id()),
        &t,
        code::TEMPORARILY_UNAVAILABLE,
    );
    // Same owner, source, account and profile, different Harness scope.
    zero(&ex, &user("b4"), &t, code::TEMPORARILY_UNAVAILABLE);
    let paused = state(&ex.db, &ex.s, &ex.bot, "disabled");
    zero(&ex, &ex.s, &t, code::TEMPORARILY_UNAVAILABLE);
    state(&ex.db, &ex.s, &paused, "enabled");
    zero(&ex, &ex.s, &t, code::TEMPORARILY_UNAVAILABLE);
}

#[test]
fn duplicate_clicks_and_unknown_never_send_again() {
    let mut ex = Example::new();
    let t = ex.turn(1, "A");
    let grant = ex.grant(&t);
    let start = std::sync::Barrier::new(2);
    let counts = std::thread::scope(|scope| {
        let handles = [ex.db.open(), ex.db.open()].map(|core| {
            let (s, req, start) = (&ex.s, &t.req, &start);
            scope.spawn(move || {
                let mut wire = Wire::default();
                start.wait();
                assert_eq!(
                    send(&core, s, &mut wire, req).unwrap(),
                    SendVerdict::Attempt(AttemptState::Unknown)
                );
                wire.counts()
            })
        });
        handles.map(|h| h.join().unwrap())
    });
    assert!(counts.contains(&[1; 4]) && counts.contains(&[0; 4]));
    let mut wire = Wire::default();
    let core = ex.db.open();
    let next = SendRequest {
        request_id: "again".into(),
        ..t.req.clone()
    };
    let mut fresh = scope(&ex.s, &t);
    fresh.id = "fresh".into();
    let new_grant = approve(&core, &ex.s, &t, fresh).unwrap();
    assert!(send(&core, &ex.s, &mut wire, &next).is_err());
    assert!(core
        .with_chat(&ex.s, CLOCK, Some(&mut wire), None, |c| {
            c.retry_message(&next, &t.req.request_id, &new_grant, true)
        })
        .is_err());
    assert_eq!(
        send(&core, &ex.s, &mut wire, &t.req).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(wire.counts(), [0; 4]);
    ex.assert_pin(&t, 1, &grant);
    assert_eq!(
        ex.db
            .count("SELECT count(*) FROM dispatch_run WHERE writer_held=1 AND state='unknown'"),
        1
    );
    assert_eq!(
        ex.db
            .count("SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL"),
        1
    );
}

#[test]
fn same_route_cannot_reuse_permission_after_version_drift() {
    let mut ex = Example::new();
    let t = ex.turn(1, "A");
    ex.grant(&t);
    let updated = save_bot(&ex.db, &ex.s, Some(&ex.bot), "A");
    assert_eq!(updated.config_version, 2);
    // Simulate a conflicting pin. Both versions exist and use the same model.
    let db = Connection::open(&ex.db.0).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE chat_targets SET bot_config_version=2 WHERE id=?",
            [&t.message.target_id],
        )
        .unwrap(),
        1
    );
    zero(&ex, &ex.s, &t, handoff::api::code::TEMPORARILY_UNAVAILABLE);
}

#[test]
fn saved_reference_needs_separate_disclosure() {
    let mut ex = Example::new();
    let mut t = ex.turn(1, "A");
    let core = ex.db.open();
    let saved = core.with_chat(&ex.s, CLOCK, None, None, |c| {
        c.save_message(
            &ex.s.chat_auth(),
            &handoff::api::chat::SaveMessage {
                request_id: "with-ref".into(),
                chat_id: ex.chat.id.clone(),
                expected_revision: ex.chat.revision,
                text: "reference".into(),
                reference_ids: vec!["private-memory".into()],
                target_id: None,
                draft_revision: None,
            },
        )
        .unwrap()
    });
    t.message = saved.message;
    t.req.message_id.clone_from(&t.message.id);
    ex.grant(&t);
    let mut wire = Wire::default();
    assert!(send(&core, &ex.s, &mut wire, &t.req).is_err());
    assert_eq!(wire.counts(), [0; 4]);
    assert_eq!(
        ex.db
            .count("SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL"),
        0
    );
    assert_eq!(ex.db.count("SELECT count(*) FROM chat_attempts"), 0);
    assert_eq!(
        page(&core, &ex.s, &t.req.chat_id, 10, None).messages.len(),
        2
    );
}

#[test]
fn route_cannot_supply_a_missing_configured_model() {
    let mut ex = Example::new();
    ex.bot = save_bot(&ex.db, &ex.s, Some(&ex.bot), "");
    let t = ex.turn(ex.bot.config_version, "A");
    ex.grant(&t);
    zero(&ex, &ex.s, &t, handoff::api::code::TEMPORARILY_UNAVAILABLE);
}
