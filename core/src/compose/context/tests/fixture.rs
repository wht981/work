use crate::chat::{iso8601, ReadChatResult, RegisterInbound};
use crate::compose::context::{Authority, ContextReader, Pending, Scope, Selection, Targets};
use crate::compose::SessionPrincipal;
use crate::harness::{ReadGrantInput, MODE_NEW};
use crate::materials::{SelectionPort, SelectionSnapshot, KIND_TEXT};
use crate::Core;
use handoff::api::chat::{CreateChat, ReadChat};
use handoff::api::files::{Reference, RegisterMaterial, SelectReference};
use handoff::api::harness::Harness;

pub(super) const NOW: i64 = 1_798_156_800;

pub(super) struct Policy {
    pub current: Targets,
    pub origin: Option<String>,
    pub revision: i64,
    pub allow_material: bool,
    approved: Vec<Selection>,
    target: String,
}

impl Authority for Policy {
    fn current(&self, _: &SessionPrincipal, _: &str) -> Option<Targets> {
        Some(self.current.clone())
    }

    fn message_session(&self, _: &str, id: &str, revision: i64) -> Option<String> {
        match &self.approved[0] {
            Selection::Message { id: selected, .. } if selected == id && revision == 1 => {
                self.origin.clone()
            }
            _ => None,
        }
    }

    fn approval_revision(&self, scope: &Scope, item: &Selection, now: i64) -> Option<i64> {
        (scope.disclose_ref.as_deref() == Some("permit")
            && scope.target.session_id == self.target
            && scope.purpose == "work"
            && now < NOW + 100
            && (item == &self.approved[0] || self.allow_material && item == &self.approved[1]))
            .then_some(self.revision)
    }
}

pub(super) struct History {
    pub core: Core,
    pub who: SessionPrincipal,
    pub chat: String,
    pub message: Selection,
    pub reference: Reference,
    pub policy: Policy,
    pub other_target: String,
}

fn bind(core: &mut Core, chat: &str, source: &str) -> String {
    let env = core
        .harness_register(
            &Harness {
                id: format!("env-{source}"),
                revision: 1,
                display_name: "同名".into(),
                source_id: source.into(),
                account_id: "account".into(),
                profile_id: "profile".into(),
                client_version: "fixture".into(),
                protocol_version: "1".into(),
            },
            None,
        )
        .unwrap();
    core.harness_register_read_grant(&ReadGrantInput {
        id: format!("read-{source}"),
        source_id: source.into(),
        account_id: env.account_id,
        profile_id: env.profile_id,
        expires_at: iso8601(NOW + 300),
    })
    .unwrap();
    let intent = core
        .harness_register_intent(chat, &env.id, MODE_NEW, None, None, "scope", None)
        .unwrap();
    // Same native thread number and display name, different source namespaces.
    core.harness_bind_session(&intent, "thread-7", &format!("run-{source}"), true)
        .unwrap()
        .id
}

struct Pick;
impl SelectionPort for Pick {
    fn resolve(&self, _: &str, selection_id: &str) -> Option<SelectionSnapshot> {
        Some(SelectionSnapshot {
            selection_id: selection_id.into(),
            origin_id: "origin".into(),
            account_id: "account".into(),
            root_id: "root".into(),
            host_id: None,
            object_id: "doc".into(),
            content_id: "version-one".into(),
            kind: KIND_TEXT.into(),
            content: Some("左许可片段右".into()),
            seq: 1,
            observed_at: iso8601(NOW),
        })
    }
}

fn select_material(core: &Core, who: &SessionPrincipal) -> Reference {
    let out = core
        .compose_materials_register_material(
            who,
            NOW,
            &RegisterMaterial {
                request_id: "register".into(),
                selection_id: "pick".into(),
                source_id: None,
                expected_revision: None,
            },
            &Pick,
        )
        .unwrap();
    core.compose_materials_select_reference(
        who,
        NOW,
        &SelectReference {
            request_id: "select".into(),
            material_id: out.material.id,
            version_id: out.version.id,
            expected_revision: out.material.revision,
            start: Some(1),
            end: Some(5),
        },
    )
    .unwrap()
    .reference
}

impl History {
    pub fn new() -> Self {
        let mut core = Core::memory().unwrap();
        let who = SessionPrincipal::for_user(
            "person",
            "one",
            "account",
            "profile",
            "archive",
            "scope",
            &["read", "write", "disclose"],
        )
        .offline();
        let (chat, message) = core.with_chat(&who, NOW, None, None, |c| {
            let auth = who.chat_auth();
            let chat = c
                .create_chat(
                    &auth,
                    &CreateChat {
                        request_id: "create".into(),
                        title: "历史".into(),
                        source_chat_id: None,
                        expected_revision: None,
                        cutoff_message_id: None,
                        cutoff_revision: None,
                        reference_ids: vec![],
                    },
                )
                .unwrap()
                .chat
                .id;
            let mut messages =
                ["左选中🌿右", "未选中的历史"]
                    .into_iter()
                    .enumerate()
                    .map(|(index, text)| {
                        c.register_inbound(
                            &auth,
                            &RegisterInbound {
                                request_id: format!("in-{index}"),
                                chat_id: chat.clone(),
                                source: "native".into(),
                                author_id: None,
                                // Historical imports have no verified local Run.
                                source_run_id: None,
                                source_ref: Some(format!("one:thread-7:{index}")),
                                text: Some(text.into()),
                                reference_ids: vec![],
                            },
                        )
                        .unwrap()
                        .message
                    });
            let first = messages.next().unwrap();
            assert_eq!(messages.count(), 1);
            (
                chat,
                Selection::Message {
                    id: first.id,
                    revision: first.revision,
                    start: 1,
                    end: 5,
                },
            )
        });
        let source = bind(&mut core, &chat, "one");
        let target = bind(&mut core, &chat, "two");
        let other_target = bind(&mut core, &chat, "three");
        let reference = select_material(&core, &who);
        let policy = Policy {
            current: Targets {
                source_session_id: source.clone(),
                target_session_id: target.clone(),
                selection: 1,
            },
            origin: Some(source),
            revision: 1,
            allow_material: false,
            approved: vec![message.clone(), Selection::Material(reference.clone())],
            target,
        };
        Self {
            core,
            who,
            chat,
            message,
            reference,
            policy,
            other_target,
        }
    }

    pub fn reader(&self) -> ContextReader<'_> {
        ContextReader {
            core: &self.core,
            principal: &self.who,
            now: NOW,
            authority: &self.policy,
        }
    }

    pub fn selected(&self) -> [Selection; 2] {
        [
            self.message.clone(),
            Selection::Material(self.reference.clone()),
        ]
    }

    pub fn prepare(&self) -> Pending {
        self.reader()
            .prepare_context(&self.chat, &self.selected(), Some("permit"))
            .unwrap()
    }

    pub fn history(&self) -> ReadChatResult {
        self.core.with_chat(&self.who, NOW, None, None, |c| {
            c.read_chat(
                &self.who.chat_auth(),
                &ReadChat {
                    view: "messages".into(),
                    chat_id: Some(self.chat.clone()),
                    message_id: None,
                    checkpoint_id: None,
                    cursor_id: None,
                    limit: None,
                    route_id: None,
                    options_id: None,
                    bot_id: None,
                    bot_config_version: None,
                    location_id: None,
                },
            )
            .unwrap()
        })
    }

    pub fn assert_no_actions(&self) {
        assert!(self.core.execution_events().unwrap().is_empty());
        for table in [
            "chat_attempts",
            "dispatch_run",
            "files_disclosures",
            "harness_read_log",
            "harness_subscription",
        ] {
            let count: i64 = self
                .core
                .db
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 0, "{table}");
        }
    }
}
