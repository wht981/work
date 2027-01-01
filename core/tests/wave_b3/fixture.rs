use super::links::{self, Local, NOW};
use handoff::api::{
    chat::{ReadChat, SelectChatTarget},
    coordination::{Bot, SaveBot},
    files::{InspectLocation, WorkLocation},
    harness::{Harness, PreviewSessionRoute, RefreshHarnessCapabilities},
    project::SetTaskLink,
};
use records::{
    chat::{iso8601, ReadChatResult},
    compose::{CoordHostInputs, ScopeGrantFact, SessionPrincipal},
    coordination::BotConfigDraft,
    harness::*,
    materials::{
        DirFact, InspectReply, LocationOutcome, PortResult, ReadReply, ReadRequest, SourceReadPort,
    },
    Core,
};
use std::{cell::Cell, path::Path};

const UNTIL: &str = "2090-01-01T00:00:00Z";
const CLIENT: &str = "/fixture/work-client";
pub fn allowed() -> [(&'static str, &'static Path); 1] {
    [("local", Path::new(CLIENT))]
}
pub fn client(id: &str) -> ClientObservation<'_> {
    ClientObservation {
        source_id: "local",
        account_id: Some("local"),
        profile_id: "profile",
        executable: Some(Path::new(CLIENT)),
        client_version: "1",
        protocol_version: "1",
        generation: 1,
        online: true,
        verified_at: "2026-12-24T00:00:00Z",
        expires_at: UNTIL,
        model: Some(ModelObservation {
            capabilities_id: id,
            revision: 1,
            model_id: "model",
            actions: &["new", "resume", "send"],
        }),
    }
}

#[derive(Default)]
pub struct Ports {
    pub inspections: Cell<usize>,
    pub catalogs: usize,
}

impl SourceReadPort for Ports {
    fn inspect(&self, req: &records::materials::InspectRequest) -> PortResult<InspectReply> {
        self.inspections.set(self.inspections.get() + 1);
        Ok(InspectReply::Resolved(DirFact {
            host_id: req.host_id.clone(),
            root_id: req.root_id.clone(),
            directory_id: req.candidate_id.clone(),
            root_path: "/fixture".into(),
            resolved_path: "/fixture/docs".into(),
            link_escaped: false,
            repository_id: None,
            worktree_id: None,
            worktree_fact: None,
        }))
    }
    fn read(&self, _: &ReadRequest) -> PortResult<ReadReply> {
        panic!("binding must not read material")
    }
}
impl HarnessPort for Ports {
    fn read_catalog(&mut self, req: &CatalogRequest) -> Option<CatalogPage> {
        self.catalogs += 1;
        Some(CatalogPage {
            scope_key: req.scope_key.clone(),
            generation: req.generation,
            revision: 1,
            complete: true,
            missing: None,
            model_ids: vec!["model".into()],
            actions: ["new", "resume", "send"].map(String::from).into(),
            evidence_id: "verified".into(),
            observed_at: iso8601(NOW),
            expires_at: UNTIL.into(),
        })
    }
    fn inspect(&mut self, _: &InspectRequest) -> Option<NativeObservation> {
        panic!("unexpected session read")
    }
    fn subscribe(&mut self, _: &SubscribeRequest) -> Option<String> {
        panic!("unexpected subscription")
    }
    fn unsubscribe(&mut self, _: &str) {
        panic!("unexpected unsubscribe")
    }
}

pub struct Case {
    pub db: Local,
    pub who: SessionPrincipal,
    pub task: (String, i64),
    pub chat: (String, i64),
    pub inspect: InspectLocation,
    pub grant: ScopeGrantFact,
    pub location: WorkLocation,
    pub model: ModelSelection,
    pub ports: Ports,
}
impl Case {
    pub fn new(label: &str) -> Self {
        let db = Local::new(label);
        let mut core = db.open();
        let who = links::session("local", "profile");
        let chat = links::chat(&core, &who);
        let task = links::task(&core, &who);
        let source = db.source(&core, &who);
        let project = links::project(&core, &who, "project");
        for request in [
            links::link("source", &project, 1, "Source", &source),
            links::link("chat-link", &project, 2, "Chat", &chat),
            links::link("task-link", &project, 3, "Task", &task),
        ] {
            assert!(
                core.compose_set_project_link(&who, &request)
                    .unwrap()
                    .changed
            );
        }
        let inspect = InspectLocation {
            source_id: source.0,
            source_revision: source.1,
            candidate_id: "docs".into(),
            scope_id: "files".into(),
            project_id: Some(project.id),
            harness_id: Some("env".into()),
        };
        let grant = ScopeGrantFact {
            scope_id: "files".into(),
            host_id: "local".into(),
            root_id: "root".into(),
            directory_id: Some("docs".into()),
            revision: 1,
        };
        let mut ports = Ports::default();
        let LocationOutcome::Verified(location) = core
            .compose_materials_inspect_location(
                &who,
                NOW,
                "inspect",
                &inspect,
                std::slice::from_ref(&grant),
                Some(&ports),
            )
            .unwrap()
        else {
            panic!("location missing")
        };
        let (who, model) = environment(&mut core, &chat.0, &location, &mut ports);
        let case = Self {
            db,
            who,
            task,
            chat,
            inspect,
            grant,
            location,
            model,
            ports,
        };
        case.link("Chat", &case.chat.0, 0, "assigned");
        case
    }

    pub fn link(&self, kind: &str, id: &str, rev: i64, mark: &str) {
        assert_eq!(
            self.db
                .open()
                .compose_set_task_link(
                    &self.who,
                    &SetTaskLink {
                        request_id: format!("link-{kind}-{rev}"),
                        task_id: self.task.0.clone(),
                        target_kind: kind.into(),
                        target_id: id.into(),
                        expected_revision: rev,
                        linked: true,
                        mark: Some(mark.into())
                    }
                )
                .unwrap(),
            rev + 1
        );
    }

    pub fn bot(&self, previous: Option<&Bot>) -> Bot {
        let mut inputs = CoordHostInputs::default();
        let rev = previous.map_or(0, |b| b.revision);
        inputs.config_drafts.insert(
            "config".into(),
            BotConfigDraft {
                duty: format!("review-{rev}"),
                skill_refs: vec![],
                tools: vec![],
                harness_id: Some("env".into()),
                model_ref: Some("model".into()),
            },
        );
        self.db
            .open()
            .compose_save_bot(
                &self.who,
                &inputs,
                &iso8601(NOW),
                &SaveBot {
                    request_id: format!("bot-{rev}"),
                    bot_id: previous.map(|b| b.id.clone()),
                    expected_revision: rev,
                    name: "review".into(),
                    config_ref: "config".into(),
                },
            )
            .unwrap()
            .bot
    }

    pub fn select(&mut self, bot: Option<&Bot>) {
        self.chat.1 = self.db.open().with_chat(&self.who, NOW, None, None, |c| {
            let auth = self.who.chat_auth();
            let ReadChatResult::Targets(view) = c
                .read_chat(
                    &auth,
                    &ReadChat {
                        view: "targets".into(),
                        chat_id: Some(self.chat.0.clone()),
                        message_id: None,
                        checkpoint_id: None,
                        cursor_id: None,
                        limit: None,
                        route_id: Some(self.model.route().id.clone()),
                        options_id: None,
                        bot_id: bot.map(|b| b.id.clone()),
                        bot_config_version: bot.map(|b| b.config_version),
                        location_id: Some(self.location.id.clone()),
                    },
                )
                .unwrap()
            else {
                panic!("target missing")
            };
            c.select_chat_target(
                &auth,
                &SelectChatTarget {
                    request_id: format!("select-{}", self.chat.1),
                    chat_id: self.chat.0.clone(),
                    expected_revision: self.chat.1,
                    target_id: Some(view.target.unwrap().id),
                    location_id: None,
                },
            )
            .unwrap()
            .chat
            .revision
        });
    }
    pub fn idle(&self) {
        self.db.check_effects(3);
        links::check_history(&self.db.open(), &self.who, &self.chat.0);
        assert_eq!((self.ports.inspections.get(), self.ports.catalogs), (1, 1));
        for table in [
            "dispatch_grant",
            "harness_intent",
            "harness_session",
            "files_references",
        ] {
            let count: i64 = self
                .db
                .db()
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 0, "{table}");
        }
    }
}

fn environment(
    core: &mut Core,
    chat: &str,
    location: &WorkLocation,
    ports: &mut Ports,
) -> (SessionPrincipal, ModelSelection) {
    let now = iso8601(NOW);
    core.harness_register(
        &Harness {
            id: "env".into(),
            revision: 1,
            display_name: "test".into(),
            source_id: "local".into(),
            account_id: "local".into(),
            profile_id: "profile".into(),
            client_version: "1".into(),
            protocol_version: "1".into(),
        },
        None,
    )
    .unwrap();
    core.harness_register_read_grant(&ReadGrantInput {
        id: "read".into(),
        source_id: "local".into(),
        account_id: "local".into(),
        profile_id: "profile".into(),
        expires_at: UNTIL.into(),
    })
    .unwrap();
    let scope = core
        .harness_select_scope(
            chat,
            "env",
            Some(location.id.clone()),
            ScopeFacts {
                host_id: location.host_id.clone(),
                root_id: location.root_id.clone(),
                directory_id: location.directory_id.clone(),
                online: true,
                compatible: true,
                bounded: true,
                can_create_independent: true,
                disclose_ok: true,
                ..Default::default()
            },
        )
        .unwrap();
    let caps = core
        .harness_refresh_capabilities(
            ports,
            &now,
            &RefreshHarnessCapabilities {
                request_id: "catalog".into(),
                harness_id: "env".into(),
                scope_id: scope.scope_id.clone(),
                selection: scope.selection,
            },
        )
        .unwrap()
        .capabilities;
    let who = SessionPrincipal::for_user(
        "owner",
        "local",
        "local",
        "profile",
        "archive",
        &scope.scope_id,
        &["read", "write", "external_read"],
    );
    let model = core
        .harness_preview_model(
            &now,
            &PreviewSessionRoute {
                chat_id: chat.into(),
                harness_id: "env".into(),
                scope_id: scope.scope_id,
                selection: scope.selection,
                mode: MODE_NEW.into(),
                model_id: Some("model".into()),
                session_id: None,
                source_session_id: None,
                cutoff_id: None,
                material_ids: vec![],
            },
            &allowed(),
            &client(&caps.id),
        )
        .unwrap();
    (who, model)
}

impl Case {
    pub fn input(&self) -> (&str, &InspectLocation, &ScopeGrantFact) {
        ("inspect", &self.inspect, &self.grant)
    }
    pub fn task(&self) -> (&str, i64) {
        (&self.task.0, self.task.1)
    }
}
