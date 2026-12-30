//! P1 uses the public Core APIs and V7's isolated database and counting ports.
#[path = "conversation_journey/baseline.rs"]
mod baseline;
#[path = "conversation_journey/fixture.rs"]
mod fixture;
#[path = "conversation_journey/ports.rs"]
mod ports;

use fixture::{page, read, ready, run, send, user, Scratch, CLOCK, NOW};
use handoff::api::{
    files::{BrowseMaterials, RegisterMaterial},
    project::{ChangeProject, CreateProject, Project, ProjectLink, ReadProject, SetProjectLink},
};
use ports::Wire;
use records::{
    chat::{AttemptState, ReadChatResult, SendVerdict},
    compose::SessionPrincipal,
    materials::{RegisterOutcome, SelectionPort, SelectionSnapshot},
    project::{Failure, ProjectView},
    Core,
};
use std::{cell::Cell, fs, path::PathBuf};

fn create(core: &Core, session: &SessionPrincipal, request: &str) -> Project {
    core.compose_create_project(
        session,
        &CreateProject {
            request_id: request.into(),
            name: "设计".into(),
            source_id: None,
            source_revision: None,
        },
    )
    .unwrap()
}

fn query(id: Option<&str>, name: Option<&str>, include_archived: bool) -> ReadProject {
    ReadProject {
        project_id: id.map(str::to_owned),
        name: name.map(str::to_owned),
        include_archived,
    }
}

fn selected(core: &Core, session: &SessionPrincipal, project: &Project) -> ProjectView {
    let mut views = core
        .compose_read_project(session, &query(Some(&project.id), None, project.archived))
        .unwrap();
    assert_eq!(views.len(), 1);
    let view = views.pop().unwrap();
    assert_eq!(view.project, *project);
    view
}

fn change(project: &Project, request: &str, intent: &str, name: Option<&str>) -> ChangeProject {
    ChangeProject {
        request_id: request.into(),
        project_id: project.id.clone(),
        expected_revision: project.revision,
        intent: intent.into(),
        name: name.map(str::to_owned),
    }
}

fn link(
    core: &Core,
    session: &SessionPrincipal,
    project: &mut Project,
    kind: &str,
    id: &str,
    revision: i64,
) -> ProjectLink {
    let result = core
        .compose_set_project_link(
            session,
            &SetProjectLink {
                request_id: format!("link-{kind}"),
                project_id: project.id.clone(),
                expected_revision: project.revision,
                target_kind: kind.into(),
                target_id: id.into(),
                target_revision: revision,
                linked: true,
            },
        )
        .unwrap();
    assert!(result.changed);
    assert_eq!(result.container_revision, project.revision + 1);
    project.revision = result.container_revision;
    ProjectLink {
        project_id: project.id.clone(),
        target_kind: kind.into(),
        target_id: id.into(),
        revision: project.revision,
    }
}

fn assert_events(db: &Scratch, id: &str, intents: &[&str]) {
    let reader =
        rusqlite::Connection::open_with_flags(&db.0, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let mut stmt = reader.prepare(
        "SELECT revision, payload FROM project_events WHERE kind='ProjectChanged' AND object_id=?1 ORDER BY seq",
    ).unwrap();
    let events = stmt
        .query_map([id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .unwrap();
    let mut seen = Vec::new();
    for event in events {
        let (revision, payload) = event.unwrap();
        let data: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(revision, seen.len() as i64 + 1);
        assert_eq!(data["projectId"], id);
        assert_eq!(data["revision"], revision);
        seen.push(data["intent"].as_str().unwrap().to_owned());
    }
    assert_eq!(seen, intents);
}

#[test]
fn p1_c01_normal() {
    let db = Scratch::new();
    let core = db.open();
    let s = user("local");
    let mut first = create(&core, &s, "first");
    let second = create(&core, &s, "second");
    assert_ne!(first.id, second.id);
    assert_eq!(create(&core, &s, "first"), first);
    assert!(selected(&core, &s, &first).links.is_empty());
    assert_eq!(db.count("SELECT count(*) FROM files_sources"), 0);
    assert!(!db.0.parent().unwrap().join(".git").exists());
    let by_name = query(None, Some("设计"), false);
    let Err(Failure::Ambiguous(candidates)) = core.compose_read_project(&s, &by_name) else {
        panic!("same-name lookup must ask for a stable identity");
    };
    assert_eq!(candidates, [first.clone(), second.clone()]);
    let mut wire = Wire::default();
    let chat = fixture::create(&core, &s, &mut wire, "notes");
    let original = link(&core, &s, &mut first, "Chat", &chat.id, chat.revision);
    let renamed = core
        .compose_change_project(&s, &change(&first, "rename", "rename", Some(" 新名 ")))
        .unwrap();
    assert_eq!(renamed.id, first.id);
    assert_eq!(renamed.revision, 3);
    assert_eq!(renamed.name, "新名");
    assert!(matches!(
        core.compose_read_project(&s, &query(Some(&first.id), Some("设计"), false)),
        Err(Failure::Denied)
    ));
    let archive = change(&renamed, "archive", "archive", None);
    let archived = core.compose_change_project(&s, &archive).unwrap();
    assert!(archived.archived);
    assert_eq!(archived.revision, 4);
    drop(core);

    let core = db.open();
    let active = core
        .compose_read_project(&s, &query(None, None, false))
        .unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].project, second);
    assert!(active[0].links.is_empty());
    assert_eq!(selected(&core, &s, &archived).links, [original.clone()]);
    let restored = core
        .compose_change_project(&s, &change(&archived, "restore", "restore", None))
        .unwrap();
    assert_eq!(
        restored,
        Project {
            revision: 5,
            ..renamed
        }
    );
    // Replaying an old successful request returns its receipt, without re-archiving.
    assert_eq!(core.compose_change_project(&s, &archive).unwrap(), archived);
    drop(core);
    let core = db.open();
    assert_eq!(selected(&core, &s, &restored).links, [original]);
    assert!(selected(&core, &s, &second).links.is_empty());
    assert_eq!(wire.counts(), [0; 4]);
    drop(core);
    assert_events(
        &db,
        &first.id,
        &["create", "link", "rename", "archive", "restore"],
    );
    assert_events(&db, &second.id, &["create"]);
    assert_eq!(db.count("SELECT count(*) FROM project_requests"), 6);
}

struct Selection {
    file: PathBuf,
    account: String,
    calls: Cell<u32>,
}

impl SelectionPort for Selection {
    fn resolve(&self, _: &str, id: &str) -> Option<SelectionSnapshot> {
        assert_eq!(id, "chosen");
        self.calls.set(self.calls.get() + 1);
        Some(SelectionSnapshot {
            selection_id: id.into(),
            origin_id: "origin".into(),
            account_id: self.account.clone(),
            root_id: "local".into(),
            host_id: None,
            object_id: "notes".into(),
            content_id: "version-one".into(),
            kind: "text".into(),
            content: Some(fs::read_to_string(&self.file).unwrap()),
            seq: 1,
            observed_at: NOW.into(),
        })
    }
}

impl Selection {
    fn register(&self, core: &Core, session: &SessionPrincipal) -> RegisterOutcome {
        fs::write(&self.file, "合成笔记").unwrap();
        core.compose_materials_register_material(
            session,
            CLOCK,
            &RegisterMaterial {
                request_id: "register".into(),
                selection_id: "chosen".into(),
                source_id: None,
                expected_revision: None,
            },
            self,
        )
        .unwrap()
    }

    fn assert_retained(&self, core: &Core, session: &SessionPrincipal, saved: &RegisterOutcome) {
        assert_eq!(self.calls.get(), 1);
        assert_eq!(fs::read_to_string(&self.file).unwrap(), "合成笔记");
        let view = core
            .compose_materials_browse_materials(
                session,
                CLOCK,
                &BrowseMaterials {
                    source_id: saved.source.id.clone(),
                    material_id: Some(saved.material.id.clone()),
                    version_ids: None,
                },
            )
            .unwrap();
        assert_eq!(view.source, saved.source);
        assert_eq!(view.materials.len(), 1);
        assert_eq!(view.materials[0].material, saved.material);
        assert_eq!(view.materials[0].versions, [saved.version.clone()]);
        assert!(view.materials[0].retained);
    }
}

#[test]
fn p1_c01_reject() {
    for accepted in [true, false] {
        archive_with_live_run(accepted);
    }
}

fn archive_with_live_run(accepted: bool) {
    let db = Scratch::new();
    let mut core = db.open();
    let s = user("local");
    let mut wire = Wire::default();
    // One synthetic V7 turn. No client, live account, tool approval or retry.
    let turn = ready(&mut core, &s, &mut wire);
    let verdict = send(&core, &s, &mut wire, &turn.req).unwrap();
    assert_eq!(verdict, SendVerdict::Attempt(AttemptState::Unknown));
    if accepted {
        assert!(
            core.execution_observe_receipt(NOW, &wire.receipt(0, "accepted"))
                .unwrap()
                .recorded
        );
    }
    let original_run = run(&core, &s, &turn);
    assert_eq!(
        original_run.state,
        if accepted { "accepted" } else { "unknown" }
    );
    let chat = core.with_chat(&s, CLOCK, None, None, |c| {
        let ReadChatResult::List(mut list) = c
            .read_chat(&s.chat_auth(), &read(&turn.req.chat_id, "list"))
            .unwrap()
        else {
            panic!("chat list")
        };
        assert_eq!(list.chats.len(), 1);
        list.chats.remove(0)
    });
    assert_eq!(chat.id, turn.req.chat_id);
    let file = Selection {
        file: db.0.with_extension("txt"),
        account: s.account_id().into(),
        calls: Cell::new(0),
    };
    let saved = file.register(&core, &s);
    let mut project = create(&core, &s, "first");
    let chat_link = link(&core, &s, &mut project, "Chat", &chat.id, chat.revision);
    let source_link = link(
        &core,
        &s,
        &mut project,
        "Source",
        &saved.source.id,
        saved.source.revision,
    );
    let links = [chat_link, source_link];
    let archived = core
        .compose_change_project(&s, &change(&project, "archive", "archive", None))
        .unwrap();
    assert!(archived.archived);
    assert_eq!(run(&core, &s, &turn), original_run);
    file.assert_retained(&core, &s, &saved);
    drop(core);

    let core = db.open();
    for stale in [
        change(&project, "old-rename", "rename", Some("覆盖")),
        change(&project, "old-archive", "archive", None),
        change(&project, "old-restore", "restore", None),
    ] {
        assert!(matches!(
            core.compose_change_project(&s, &stale),
            Err(Failure::Conflict(_))
        ));
    }
    assert_eq!(selected(&core, &s, &archived).links, links);
    let restored = core
        .compose_change_project(&s, &change(&archived, "restore", "restore", None))
        .unwrap();
    assert_eq!(selected(&core, &s, &restored).links, links);
    assert_eq!(
        page(&core, &s, &chat.id, 10, None).messages,
        [turn.message.clone()]
    );
    assert_eq!(run(&core, &s, &turn), original_run);
    file.assert_retained(&core, &s, &saved);
    assert_eq!(wire.counts(), [1; 4]);
    assert!(wire.stops.is_empty() && wire.answers.is_empty());
    drop(core);
    assert_events(
        &db,
        &project.id,
        &["create", "link", "link", "archive", "restore"],
    );
    assert_eq!(db.count("SELECT count(*) FROM project_requests"), 5);
    assert_eq!(
        db.count("SELECT count(*) FROM dispatch_run WHERE writer_held=1"),
        1
    );
    assert_eq!(db.count("SELECT count(*) FROM chat_attempts"), 1);
}
