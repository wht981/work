use handoff::api::{chat::*, files::*, project::*};
use records::{
    chat::ReadChatResult, compose::SessionPrincipal, materials::*, project::ProjectView, Core,
};
use rusqlite::{Connection, OpenFlags};
use std::{
    cell::Cell,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

pub const NOW: i64 = 1_798_156_800;
pub const PIECE: &str = "🌿片段";
pub const DEST: &str = "bot-red/v1@env-b";
pub const PRIVATE: &str = "留在 Work 的本地消息";
pub struct Case {
    pub core: Core,
    pub user: SessionPrincipal,
    pub picks: Cell<usize>,
    // Declared last so SQLite closes before cleanup, including on panic.
    scratch: Scratch,
}
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
impl Case {
    pub fn new() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "work-p8-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let scratch = Scratch(path);
        Self {
            core: Core::open(&scratch.0.join("local.db")).unwrap(),
            user: principal("acct"),
            picks: Cell::new(0),
            scratch,
        }
    }
    pub fn reopen(self) -> Self {
        let Case {
            core,
            user,
            picks,
            scratch,
        } = self;
        drop(core);
        Self {
            core: Core::open(&scratch.0.join("local.db")).unwrap(),
            user,
            picks,
            scratch,
        }
    }
    pub fn observer(&self) -> Connection {
        Connection::open_with_flags(
            self.scratch.0.join("local.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap()
    }
    pub fn count(&self, sql: &str) -> i64 {
        self.observer().query_row(sql, [], |r| r.get(0)).unwrap()
    }
    pub fn event(&self, kind: &str, id: &str, rev: i64) {
        let n: i64 = self
            .observer()
            .query_row(
                "SELECT count(*) FROM (
                SELECT kind,object_id,revision FROM project_events
                UNION ALL SELECT kind,object_id,revision FROM files_events
             ) WHERE kind=?1 AND object_id=?2 AND revision=?3",
                rusqlite::params![kind, id, rev],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "{kind} {id} rev {rev}");
    }
    pub fn create(&self, key: &str) -> Project {
        self.core
            .compose_create_project(
                &self.user,
                &CreateProject {
                    request_id: key.into(),
                    name: "同名".into(),
                    source_id: None,
                    source_revision: None,
                },
            )
            .unwrap()
    }
    pub fn view(&self, p: &Project) -> ProjectView {
        let mut v = self
            .core
            .compose_read_project(
                &self.user,
                &ReadProject {
                    project_id: Some(p.id.clone()),
                    name: None,
                    include_archived: true,
                },
            )
            .unwrap();
        assert_eq!(v.len(), 1);
        v.pop().unwrap()
    }
    pub fn link(&self, p: &mut Project, key: &str, kind: &str, id: &str, rev: i64, linked: bool) {
        let out = self
            .core
            .compose_set_project_link(
                &self.user,
                &SetProjectLink {
                    request_id: key.into(),
                    project_id: p.id.clone(),
                    expected_revision: p.revision,
                    target_kind: kind.into(),
                    target_id: id.into(),
                    target_revision: rev,
                    linked,
                },
            )
            .unwrap();
        assert!(out.changed);
        p.revision = out.container_revision;
        self.event("ProjectChanged", &p.id, p.revision);
    }
    pub fn history(&self) -> (Chat, Message) {
        self.core.with_chat(&self.user, NOW, None, None, |c| {
            let auth = self.user.chat_auth();
            let mut chat = c
                .create_chat(
                    &auth,
                    &CreateChat {
                        request_id: "chat".into(),
                        title: "本地".into(),
                        source_chat_id: None,
                        expected_revision: None,
                        cutoff_message_id: None,
                        cutoff_revision: None,
                        reference_ids: vec![],
                    },
                )
                .unwrap()
                .chat;
            let saved = c
                .save_message(
                    &auth,
                    &SaveMessage {
                        request_id: "private".into(),
                        chat_id: chat.id.clone(),
                        expected_revision: chat.revision,
                        text: PRIVATE.into(),
                        reference_ids: vec![],
                        target_id: None,
                        draft_revision: None,
                    },
                )
                .unwrap();
            chat.revision = saved.chat_revision;
            (chat, saved.message)
        })
    }
    pub fn assert_history(&self, chat: &Chat, msg: &Message) {
        self.core.with_chat(&self.user, NOW, None, None, |c| {
            let ReadChatResult::Messages(page) = c
                .read_chat(
                    &self.user.chat_auth(),
                    &ReadChat {
                        view: "messages".into(),
                        chat_id: Some(chat.id.clone()),
                        limit: Some(10),
                        message_id: None,
                        checkpoint_id: None,
                        cursor_id: None,
                        route_id: None,
                        options_id: None,
                        bot_id: None,
                        bot_config_version: None,
                        location_id: None,
                    },
                )
                .unwrap()
            else {
                panic!("missing local history")
            };
            assert_eq!(page.messages.as_slice(), std::slice::from_ref(msg));
        });
    }
    pub fn register(&self, key: &str) -> PortResult<RegisterOutcome> {
        self.core.compose_materials_register_material(
            &self.user,
            NOW,
            &RegisterMaterial {
                request_id: format!("pick-{key}"),
                selection_id: key.into(),
                source_id: None,
                expected_revision: None,
            },
            self,
        )
    }
    pub fn selection(&self, r: &RegisterOutcome) -> SelectReference {
        SelectReference {
            request_id: format!("select-{}", r.version.id),
            material_id: r.material.id.clone(),
            version_id: r.version.id.clone(),
            expected_revision: r.material.revision,
            start: Some(5),
            end: Some(1),
        }
    }
    pub fn select(&self, r: &RegisterOutcome) -> Reference {
        let view = self
            .core
            .compose_materials_select_reference(&self.user, NOW, &self.selection(r))
            .unwrap();
        assert_eq!(view.direction, "backward");
        let a = view.reference;
        assert_eq!((a.start, a.end), (Some(1), Some(5)));
        assert_eq!(a.version_id, r.version.id);
        self.event("ReferenceChanged", &a.id, a.revision);
        a
    }
    pub fn preview(&self, a: &Reference) -> PreviewOutcome {
        self.core
            .compose_materials_preview_reference(
                &self.user,
                NOW,
                &PreviewReference {
                    reference_id: a.id.clone(),
                    destination_id: Some(DEST.into()),
                },
            )
            .unwrap()
    }
    pub fn revoke(&self, r: &RegisterOutcome) -> RevokeOutcome {
        let out = self
            .core
            .compose_materials_revoke_source(
                &self.user,
                NOW,
                &RevokeSource {
                    request_id: format!("revoke-{}", r.source.id),
                    source_id: r.source.id.clone(),
                    expected_revision: r.source.revision,
                },
            )
            .unwrap();
        assert_eq!(out.source.state, "revoked");
        self.event("SourceChanged", &r.source.id, r.source.revision + 1);
        out
    }
}
pub fn principal(account: &str) -> SessionPrincipal {
    SessionPrincipal::for_user(
        "owner",
        "origin",
        account,
        "profile",
        "archive",
        "local",
        &["read", "write", "external_read", "disclose"],
    )
}
impl SelectionPort for Case {
    fn resolve(&self, actor: &str, key: &str) -> Option<SelectionSnapshot> {
        self.picks.set(self.picks.get() + 1);
        assert_eq!(actor, "owner");
        let (origin, seq, content) = match key {
            "v1" => ("a", 1, Some("前🌿片段后")),
            "v2" => ("a", 2, Some("前已换版后")),
            "other" => ("b", 1, Some("前另一项目后")),
            "binary" => ("c", 1, None),
            _ => return None,
        };
        Some(SelectionSnapshot {
            selection_id: key.into(),
            origin_id: origin.into(),
            account_id: "acct".into(),
            root_id: "root".into(),
            host_id: Some("host".into()),
            object_id: "note.txt".into(),
            content_id: format!("content-{key}"),
            kind: if content.is_some() { "text" } else { "binary" }.into(),
            content: content.map(String::from),
            seq,
            observed_at: format!("2026-12-25T00:00:0{seq}Z"),
        })
    }
}
