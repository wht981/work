use handoff::api::{
    chat::{CreateChat, ReadChat, SaveMessage},
    files::RegisterMaterial,
    project::{CreateProject, CreateTask, Project, ReadProject, SetProjectLink},
};
use records::{
    chat::ReadChatResult,
    compose::SessionPrincipal,
    materials::{SelectionPort, SelectionSnapshot},
    Core,
};
use rusqlite::{Connection, OpenFlags};
use std::{cell::Cell, fs, path::PathBuf};

pub const NOW: i64 = 1_798_156_800;
pub const NAME: &str = "同名项目";

pub struct Local {
    path: PathBuf,
    pub selections: Cell<usize>,
}

impl Local {
    pub fn new(case: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("work-links-{}-{case}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self {
            path: dir.join("db"),
            selections: Cell::new(0),
        }
    }

    pub fn open(&self) -> Core {
        Core::open(&self.path).unwrap()
    }

    pub fn db(&self) -> Connection {
        Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
    }

    pub fn check_effects(&self, writes: i64) {
        let db = self.db();
        let count = |sql| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(
            count("SELECT count(*) FROM project_requests WHERE action='SetProjectLink'"),
            writes
        );
        assert_eq!(count("SELECT count(*) FROM chat_attempts"), 0);
        assert_eq!(count("SELECT count(*) FROM dispatch_run"), 0);
        assert_eq!(count("SELECT count(*) FROM files_disclosures"), 0);
        assert_eq!(self.selections.get(), 1);
    }

    pub fn source(&self, core: &Core, s: &SessionPrincipal) -> (String, i64) {
        let result = core
            .compose_materials_register_material(
                s,
                NOW,
                &RegisterMaterial {
                    request_id: "register".into(),
                    selection_id: "picked".into(),
                    source_id: None,
                    expected_revision: None,
                },
                self,
            )
            .unwrap();
        assert_eq!(self.selections.get(), 1);
        (result.source.id, result.source.revision)
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        fs::remove_dir_all(self.path.parent().unwrap()).unwrap();
    }
}

impl SelectionPort for Local {
    fn resolve(&self, actor: &str, id: &str) -> Option<SelectionSnapshot> {
        self.selections.set(self.selections.get() + 1);
        assert_eq!((actor, id), ("owner", "picked"));
        Some(SelectionSnapshot {
            selection_id: id.into(),
            origin_id: "origin".into(),
            account_id: "local".into(),
            root_id: "root".into(),
            host_id: None,
            object_id: "obj".into(),
            content_id: "v1".into(),
            kind: "text".into(),
            content: Some("样本".into()),
            seq: 1,
            observed_at: "2026-12-25T00:00:00Z".into(),
        })
    }
}

pub fn session(account: &str, profile: &str) -> SessionPrincipal {
    SessionPrincipal::for_user(
        "owner",
        "local",
        account,
        profile,
        "archive",
        "scope",
        &["read", "write", "external_read"],
    )
}

pub fn project(core: &Core, s: &SessionPrincipal, request: &str) -> Project {
    core.compose_create_project(
        s,
        &CreateProject {
            request_id: request.into(),
            name: NAME.into(),
            source_id: None,
            source_revision: None,
        },
    )
    .unwrap()
}

pub fn query(id: &str) -> ReadProject {
    ReadProject {
        project_id: Some(id.into()),
        name: None,
        include_archived: true,
    }
}

pub fn task(core: &Core, s: &SessionPrincipal) -> (String, i64) {
    let task = core
        .compose_create_task(
            s,
            &CreateTask {
                request_id: "task".into(),
                title: "本地任务".into(),
                criteria: "核对关联".into(),
                review_required: false,
                goal_ids: vec![],
                parent_id: None,
                parent_revision: None,
            },
        )
        .unwrap();
    (task.id, task.revision)
}

pub fn chat(core: &Core, s: &SessionPrincipal) -> (String, i64) {
    core.with_chat(s, NOW, None, None, |c| {
        let item = c
            .create_chat(
                &s.chat_auth(),
                &CreateChat {
                    request_id: "chat".into(),
                    title: "本地对话".into(),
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
                &s.chat_auth(),
                &SaveMessage {
                    request_id: "message".into(),
                    chat_id: item.id.clone(),
                    expected_revision: item.revision,
                    text: "保留这条历史".into(),
                    reference_ids: vec![],
                    target_id: None,
                    draft_revision: None,
                },
            )
            .unwrap();
        (item.id, saved.chat_revision)
    })
}

pub fn check_history(core: &Core, s: &SessionPrincipal, id: &str) {
    let messages = core.with_chat(s, NOW, None, None, |c| {
        c.read_chat(
            &s.chat_auth(),
            &ReadChat {
                view: "messages".into(),
                chat_id: Some(id.into()),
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
    });
    let ReadChatResult::Messages(page) = messages else {
        panic!("missing history")
    };
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].text.as_deref(), Some("保留这条历史"));
    assert_eq!(page.messages[0].chat_id, id);
}

pub fn link(
    request: &str,
    project: &Project,
    rev: i64,
    kind: &str,
    target: &(String, i64),
) -> SetProjectLink {
    SetProjectLink {
        request_id: request.into(),
        project_id: project.id.clone(),
        expected_revision: rev,
        target_kind: kind.into(),
        target_id: target.0.clone(),
        target_revision: target.1,
        linked: true,
    }
}
