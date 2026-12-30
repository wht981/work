use crate::project::{Authority, Choice, Live, Preview, ProjectContext, Scope};
use handoff::api::chat::{CreateChat, ReadChat, SaveCheckpoint};
use handoff::api::files::{RegisterMaterial, RevokeSource, SelectReference};
use handoff::api::harness::Harness;
use handoff::api::project::{CreateProject, SetProjectLink};
use records::chat::{iso8601, ReadChatResult, RegisterInbound};
use records::compose::SessionPrincipal;
use records::harness::{ReadGrantInput, MODE_NEW};
use records::materials::{
    DisclosePort, DiscloseReply, DiscloseRequest, DiscloseVerdict, PortResult, RegisterOutcome,
    SelectionPort, SelectionSnapshot, KIND_TEXT,
};
use records::Core;
use rusqlite::{Connection, OpenFlags};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

pub const NOW: i64 = 1_798_156_800;

#[derive(Default)]
pub struct Sink {
    pub authorized: Cell<usize>,
    pub delivered: RefCell<Vec<DiscloseRequest>>,
    pub unknown: bool,
    pub deny: bool,
    pub revoke: Option<Rc<Cell<i64>>>,
}

impl DisclosePort for Sink {
    fn authorize(&self, req: &DiscloseRequest) -> DiscloseVerdict {
        self.authorized.set(self.authorized.get() + 1);
        assert_eq!(req.text, "选🌱段");
        if let Some(revision) = &self.revoke {
            revision.set(0);
        }
        if self.deny {
            DiscloseVerdict::Denied
        } else {
            DiscloseVerdict::Approved
        }
    }

    fn deliver(&self, req: &DiscloseRequest) -> PortResult<DiscloseReply> {
        self.delivered.borrow_mut().push(req.clone());
        Ok(if self.unknown {
            DiscloseReply::Unknown
        } else {
            DiscloseReply::Delivered {
                receipt: "received".into(),
            }
        })
    }
}

struct Pick(i64);
impl SelectionPort for Pick {
    fn resolve(&self, _: &str, id: &str) -> Option<SelectionSnapshot> {
        Some(SelectionSnapshot {
            selection_id: id.into(),
            origin_id: "origin".into(),
            account_id: "first".into(),
            root_id: "root".into(),
            host_id: Some("local".into()),
            object_id: "object".into(),
            content_id: format!("content-{}", self.0),
            kind: KIND_TEXT.into(),
            content: Some(
                if self.0 == 1 {
                    "左选🌱段右"
                } else {
                    "新版本"
                }
                .into(),
            ),
            seq: self.0,
            observed_at: iso8601(NOW + self.0),
        })
    }
}

fn bind(core: &mut Core, chat: &str, account: &str) -> String {
    let source = if account == "first" {
        "local"
    } else {
        "remote"
    };
    let env = core
        .harness_register(
            &Harness {
                id: format!("env-{account}"),
                revision: 1,
                display_name: "同名".into(),
                source_id: source.into(),
                account_id: account.into(),
                profile_id: "profile".into(),
                client_version: "fixture".into(),
                protocol_version: "1".into(),
            },
            None,
        )
        .unwrap();
    core.harness_register_read_grant(&ReadGrantInput {
        id: format!("read-{account}"),
        source_id: source.into(),
        account_id: account.into(),
        profile_id: "profile".into(),
        expires_at: iso8601(NOW + 300),
    })
    .unwrap();
    let intent = core
        .harness_register_intent(chat, &env.id, MODE_NEW, None, None, "scope", None)
        .unwrap();
    core.harness_bind_session(&intent, "native-thread", &format!("run-{account}"), true)
        .unwrap()
        .id
}

fn local_chat(core: &Core, who: &SessionPrincipal) -> String {
    core.with_chat(who, NOW, None, None, |chat| {
        let auth = who.chat_auth();
        let id = chat
            .create_chat(
                &auth,
                &CreateChat {
                    request_id: "new".into(),
                    title: "只在 Work".into(),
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
        chat.register_inbound(
            &auth,
            &RegisterInbound {
                request_id: "history".into(),
                chat_id: id.clone(),
                source: "native".into(),
                author_id: None,
                source_run_id: None,
                source_ref: Some("local:native-thread".into()),
                text: Some("不披露的历史".into()),
                reference_ids: vec![],
            },
        )
        .unwrap();
        let draft = chat.open_draft(&auth, &id).unwrap();
        chat.save_checkpoint(
            &auth,
            &SaveCheckpoint {
                request_id: "checkpoint".into(),
                chat_id: id.clone(),
                draft_id: draft.id,
                expected_revision: draft.revision,
                text: "未发送的草稿".into(),
                reference_ids: vec![],
                anchor: 1,
                focus: 1,
                scroll_top: 0.,
                focus_area: "draft".into(),
                material_id: None,
                material_version_id: None,
                position_id: None,
            },
        )
        .unwrap();
        id
    })
}

struct Directory(PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

pub struct Fixture {
    pub core: Core,
    pub who: SessionPrincipal,
    pub choice: Choice,
    pub other: String,
    pub approval: Rc<Cell<i64>>,
    pub(super) db: Connection,
    dir: Directory,
}

impl Authority for Fixture {
    fn current(&self, _: &SessionPrincipal, _: i64) -> Option<Choice> {
        Some(self.choice.clone())
    }

    fn approval(&self, _: &SessionPrincipal, scope: &Scope, now: i64) -> Option<i64> {
        (scope.reference == self.choice.reference
            && scope.target_session == self.choice.target_session
            && scope.bot == self.choice.bot
            && now < NOW + 120)
            .then(|| self.approval.get())
    }
}

fn register(core: &Core, who: &SessionPrincipal, seq: i64) -> RegisterOutcome {
    core.compose_materials_register_material(
        who,
        NOW,
        &RegisterMaterial {
            request_id: format!("register-{seq}"),
            selection_id: format!("pick-{seq}"),
            source_id: None,
            expected_revision: None,
        },
        &Pick(seq),
    )
    .unwrap()
}

fn link_project(
    core: &Core,
    who: &SessionPrincipal,
    db: &Connection,
    chat_id: &str,
    source_id: &str,
    source_revision: i64,
    key: &str,
) -> String {
    let project = core
        .compose_create_project(
            who,
            &CreateProject {
                request_id: format!("project-{key}"),
                name: "同名".into(),
                source_id: Some(source_id.into()),
                source_revision: Some(source_revision),
            },
        )
        .unwrap();
    let revision = db
        .query_row(
            "SELECT revision FROM chat_chats WHERE id=?1",
            [chat_id],
            |r| r.get(0),
        )
        .unwrap();
    core.compose_set_project_link(
        who,
        &SetProjectLink {
            request_id: format!("link-{key}"),
            project_id: project.id.clone(),
            expected_revision: project.revision,
            target_kind: "Chat".into(),
            target_id: chat_id.into(),
            target_revision: revision,
            linked: true,
        },
    )
    .unwrap();
    project.id
}

impl Fixture {
    pub fn second_project(&self) -> String {
        link_project(
            &self.core,
            &self.who,
            &self.db,
            &self.choice.chat_id,
            &self.choice.reference.source_id,
            1,
            "second",
        )
    }

    pub fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("work-p7-{label}-{}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let dir = Directory(path);
        let file = dir.0.join("work.sqlite");
        let mut core = Core::open(&file).unwrap();
        let db = Connection::open_with_flags(&file, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let who = SessionPrincipal::for_user(
            "person",
            "local",
            "first",
            "profile",
            "archive",
            "scope",
            &["read", "write", "disclose"],
        );
        let chat_id = local_chat(&core, &who);
        let source_session = bind(&mut core, &chat_id, "first");
        let target_session = bind(&mut core, &chat_id, "second");
        let other = bind(&mut core, &chat_id, "third");
        let item = register(&core, &who, 1);
        let reference = core
            .compose_materials_select_reference(
                &who,
                NOW,
                &SelectReference {
                    request_id: "select".into(),
                    material_id: item.material.id,
                    version_id: item.version.id,
                    expected_revision: item.material.revision,
                    start: Some(1),
                    end: Some(5),
                },
            )
            .unwrap()
            .reference;
        let project_id = link_project(
            &core,
            &who,
            &db,
            &chat_id,
            &item.source.id,
            item.source.revision,
            "first",
        );
        let choice = Choice {
            request_id: "p7-intent".into(),
            chat_id,
            project_id,
            reference,
            source_session,
            target_session,
            bot: Some(("bot".into(), 7)),
            selection: 1,
            read_revision: 1,
        };
        Self {
            core,
            who,
            choice,
            other,
            db,
            dir,
            approval: Rc::new(Cell::new(1)),
        }
    }

    pub fn live(&self) -> Live<'_> {
        Live {
            core: &self.core,
            who: &self.who,
            now: NOW,
            authority: self,
        }
    }

    pub fn confirmed(&self, slot: &mut ProjectContext) -> Rc<Preview> {
        let preview = slot.preview(&self.live()).unwrap();
        slot.confirm(&self.live(), &preview, preview.scope())
            .unwrap();
        preview
    }

    pub fn revoke(&self) {
        self.core
            .compose_materials_revoke_source(
                &self.who,
                NOW,
                &RevokeSource {
                    request_id: "revoke".into(),
                    source_id: self.choice.reference.source_id.clone(),
                    expected_revision: 1,
                },
            )
            .unwrap();
    }

    pub fn replace(&self) {
        assert_ne!(
            register(&self.core, &self.who, 2).version.id,
            self.choice.reference.version_id
        );
    }

    pub fn reopen(&mut self) {
        self.core = Core::open(&self.dir.0.join("work.sqlite")).unwrap();
    }

    pub fn assert_local(&self, state: Option<&str>) {
        self.core.with_chat(&self.who, NOW, None, None, |chat| {
            let id = &self.choice.chat_id;
            let auth = self.who.chat_auth();
            let page = chat
                .read_chat(
                    &auth,
                    &ReadChat {
                        view: "messages".into(),
                        chat_id: Some(id.clone()),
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
                .unwrap();
            let ReadChatResult::Messages(page) = page else {
                panic!("messages")
            };
            assert_eq!(page.messages.len(), 1);
            assert_eq!(page.messages[0].chat_id, *id);
            assert_eq!(page.messages[0].text.as_deref(), Some("不披露的历史"));
            assert_eq!(chat.open_draft(&auth, id).unwrap().text, "未发送的草稿");
        });
        for table in [
            "chat_attempts",
            "dispatch_run",
            "dispatch_grant",
            "harness_read_log",
            "harness_subscription",
        ] {
            let n: i64 = self
                .db
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 0, "{table}");
        }
        let (n, actual): (i64, Option<String>) = self
            .db
            .query_row(
                "SELECT count(*), min(state) FROM files_disclosures",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(n, i64::from(state.is_some()));
        assert_eq!(actual.as_deref(), state);
    }
}
