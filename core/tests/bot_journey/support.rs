use crate::{fixture::*, ports::Wire};
use handoff::api::{chat::*, coordination::*, harness::*, ApiError};
use records::{
    chat::{CatalogObservation, ReadChatResult, SendRequest},
    compose::{CoordFactsAdapter, CoordHostInputs, SessionPrincipal},
    coordination::{BotConfigDraft, BotSaveResult, CoordinationDomain, ReadCoordinationResult},
    Core,
};
use rusqlite::{Connection, OpenFlags};

pub struct Lab {
    pub core: Core,
    pub s: SessionPrincipal,
    pub inputs: CoordHostInputs,
    pub chat: Chat,
    pub dir: Directory,
    pub wire: Wire,
    pub db: Scratch,
}

impl Lab {
    pub fn new() -> Self {
        let db = Scratch::new();
        let mut core = db.open();
        let s = user("one");
        let mut wire = Wire::default();
        let chat = create(&core, &s, &mut wire, "bot");
        let (dir, s) = crate::environment::setup(&mut core, &s, &chat.id);
        let mut inputs = CoordHostInputs::default();
        for duty in ["review", "explain"] {
            inputs.config_drafts.insert(
                duty.into(),
                BotConfigDraft {
                    duty: duty.into(),
                    skill_refs: vec![],
                    tools: vec![],
                    harness_id: Some(dir.caps.harness_id.clone()),
                    model_ref: Some("A".into()),
                },
            );
        }
        Self {
            core,
            s,
            chat,
            dir,
            wire,
            db,
            inputs,
        }
    }

    pub fn reopen(mut self) -> Self {
        drop(self.core);
        self.core = self.db.open();
        self.chat = self.current();
        self
    }

    pub fn current(&self) -> Chat {
        self.core.with_chat(&self.s, CLOCK, None, None, |c| {
            let ReadChatResult::List(p) = c
                .read_chat(&self.s.chat_auth(), &read(&self.chat.id, "list"))
                .unwrap()
            else {
                panic!("chat list")
            };
            assert_eq!(p.chats.len(), 1);
            assert_eq!(p.chats[0].id, self.chat.id);
            p.chats.into_iter().next().unwrap()
        })
    }

    // Public domain commands take a connection. Core performs the migrations;
    // pass this second handle to the commands, never seed their tables by SQL.
    pub fn coord<T>(&self, f: impl FnOnce(&CoordinationDomain<'_>, &Connection) -> T) -> T {
        let facts = CoordFactsAdapter::for_core(&self.core, &self.s, &self.inputs);
        let db =
            Connection::open_with_flags(&self.db.0, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        f(&CoordinationDomain::new(&facts), &db)
    }

    pub fn config(
        &self,
        request: &str,
        prior: Option<&Bot>,
        duty: &str,
    ) -> Result<BotSaveResult, ApiError> {
        self.coord(|domain, db| {
            domain.save_bot(
                db,
                &self.s.actor_context(),
                NOW,
                &SaveBot {
                    request_id: request.into(),
                    bot_id: prior.map(|b| b.id.clone()),
                    expected_revision: prior.map_or(0, |b| b.revision),
                    name: "peer".into(),
                    config_ref: duty.into(),
                },
            )
        })
    }

    pub fn bot(&self) -> Bot {
        self.config("create-bot", None, "review").unwrap().bot
    }

    pub fn view(&self, b: &Bot, view: &str, now: &str) -> ReadCoordinationResult {
        self.core
            .compose_read_coordination(
                &self.s,
                &self.inputs,
                now,
                &ReadCoordination {
                    scope_ref: self.s.scope().into(),
                    view: view.into(),
                    target_ref: Some(b.id.clone()),
                    page_ref: None,
                },
            )
            .unwrap()
    }

    pub fn change(&self, b: &Bot, state: &str, impact: Option<String>) -> Result<Bot, ApiError> {
        self.coord(|domain, db| {
            domain
                .change_bot_state(
                    db,
                    &self.s.actor_context(),
                    NOW,
                    &ChangeBotState {
                        request_id: format!("{}-{}-{}", b.id, b.revision, state),
                        bot_id: b.id.clone(),
                        expected_revision: b.revision,
                        state: state.into(),
                        impact_ref: impact,
                    },
                )
                .map(|r| r.bot)
        })
    }

    pub fn route(&mut self) -> SessionRoute {
        self.core
            .harness_preview_route(
                NOW,
                &PreviewSessionRoute {
                    chat_id: self.chat.id.clone(),
                    harness_id: self.dir.caps.harness_id.clone(),
                    selection: self.dir.selection,
                    scope_id: self.dir.caps.scope_id.clone(),
                    mode: "new".into(),
                    model_id: Some("A".into()),
                    session_id: None,
                    source_session_id: None,
                    cutoff_id: None,
                    material_ids: vec![],
                },
            )
            .unwrap()
            .route
            .unwrap()
    }

    pub fn target(
        &self,
        route: &SessionRoute,
        bot: Option<&Bot>,
    ) -> Result<Option<ChatTarget>, ApiError> {
        self.core.with_chat(&self.s, CLOCK, None, None, |c| {
            let ReadChatResult::Targets(p) = c.read_chat(
                &self.s.chat_auth(),
                &ReadChat {
                    route_id: Some(route.id.clone()),
                    bot_id: bot.map(|b| b.id.clone()),
                    bot_config_version: bot.map(|b| b.config_version),
                    ..read(&self.chat.id, "targets")
                },
            )?
            else {
                panic!("target preview")
            };
            Ok(p.target)
        })
    }

    pub fn select(
        &mut self,
        target: &ChatTarget,
        revision: i64,
    ) -> Result<CatalogObservation, ApiError> {
        let chosen = self.core.with_chat(&self.s, CLOCK, None, None, |c| {
            c.select_chat_target(
                &self.s.chat_auth(),
                &SelectChatTarget {
                    request_id: format!("pick-{}-{revision}", target.id),
                    chat_id: self.chat.id.clone(),
                    expected_revision: revision,
                    target_id: Some(target.id.clone()),
                    location_id: None,
                },
            )
        })?;
        self.chat = chosen.chat;
        assert_eq!(self.chat.target_id.as_ref(), Some(&target.id));
        Ok(CatalogObservation {
            chat_id: self.chat.id.clone(),
            route_id: target.route_id.clone(),
            selection: chosen.selection,
            generation: self.dir.generation,
            revision: self.dir.caps.revision,
            expires_at: CLOCK + 86400,
            complete: true,
            model_ids: self.dir.caps.model_ids.clone(),
        })
    }

    pub fn choose(&mut self, bot: Option<&Bot>) -> (SessionRoute, CatalogObservation) {
        let route = self.route();
        let target = self.target(&route, bot).unwrap().unwrap();
        assert_eq!(target.bot_id.as_ref(), bot.map(|b| &b.id));
        assert_eq!(target.bot_config_version, bot.map(|b| b.config_version));
        let obs = self.select(&target, self.chat.revision).unwrap();
        assert!(observe(&self.core, &self.s, &obs));
        (route, obs)
    }

    pub fn message(&mut self, (route, obs): (SessionRoute, CatalogObservation)) -> Turn {
        let message = save(&self.core, &self.s, &mut self.chat, "synthetic");
        assert_eq!(message.target_id, self.chat.target_id);
        let req = SendRequest {
            request_id: format!("send-{}", message.id),
            message_id: message.id.clone(),
            chat_id: self.chat.id.clone(),
            thread: route.id.clone(),
        };
        Turn {
            route,
            obs,
            message,
            req,
        }
    }

    pub fn prepare(&mut self, bot: Option<&Bot>) -> Turn {
        let selected = self.choose(bot);
        self.message(selected)
    }

    pub fn grant(&self, t: &Turn) {
        approve(&self.core, &self.s, t, scope(&self.s, t)).unwrap();
    }

    pub fn ledger(&self) -> [i64; 3] {
        [
            self.db.count("SELECT count(*) FROM chat_attempts"),
            self.db.count("SELECT count(*) FROM dispatch_run"),
            self.db
                .count("SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL"),
        ]
    }
    pub fn quiet(&self) {
        assert_eq!(self.wire.counts(), [0; 4]);
        assert_eq!(self.ledger(), [0; 3]);
    }
}
