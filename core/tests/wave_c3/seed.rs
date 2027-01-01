//! Only Core writes. Keep the expected identities from the write receipts.
use super::fixture::{Case, NOW};
use handoff::api::{
    chat::SaveMessage,
    coordination::SetParticipation,
    files::{BrowseMaterials, RegisterMaterial},
    project::{CreateTask, Project},
};
use records::{
    compose::CoordHostInputs,
    materials::{SelectionPort, SelectionSnapshot},
};
use std::cell::Cell;

const STAMP: &str = "2026-12-25T00:00:00Z";

pub fn history(f: &Case, n: usize) -> (String, Vec<String>) {
    let (mut chat, first) = f.history();
    let mut ids = vec![first.id];
    f.core.with_chat(&f.user, NOW, None, None, |c| {
        for i in 1..n {
            let saved = c
                .save_message(
                    &f.user.chat_auth(),
                    &SaveMessage {
                        request_id: format!("save-{i}"),
                        chat_id: chat.id.clone(),
                        expected_revision: chat.revision,
                        text: format!("local-{i}"),
                        reference_ids: vec![],
                        target_id: None,
                        draft_revision: None,
                    },
                )
                .unwrap();
            assert_eq!(saved.message.sequence, (i + 1) as i64);
            ids.push(saved.message.id);
            chat.revision = saved.chat_revision;
        }
    });
    (chat.id, ids)
}

pub fn tasks(f: &Case, n: usize) -> (Project, Vec<String>) {
    let mut project = f.create("project");
    let mut inputs = CoordHostInputs::default();
    inputs.manageable_containers.insert(project.id.clone());
    f.core
        .compose_set_participation(
            &f.user,
            &inputs,
            STAMP,
            &SetParticipation {
                request_id: "join".into(),
                subject_kind: "User".into(),
                subject_id: f.user.user_id().into(),
                container_kind: "Project".into(),
                container_id: project.id.clone(),
                container_revision: project.revision,
                present: true,
                expected_revision: 0,
            },
        )
        .unwrap();
    project = f.view(&project).project;
    let mut ids = Vec::new();
    for i in 0..n {
        let task = f
            .core
            .compose_create_task(
                &f.user,
                &CreateTask {
                    request_id: format!("create-{i}"),
                    title: format!("task-{i}"),
                    criteria: "verify".into(),
                    review_required: false,
                    goal_ids: vec![],
                    parent_id: None,
                    parent_revision: None,
                },
            )
            .unwrap();
        assert_eq!(task.revision, 1);
        f.link(
            &mut project,
            &format!("link-{i}"),
            "Task",
            &task.id,
            task.revision,
            true,
        );
        ids.push(task.id);
    }
    // All tasks have the same sort timestamp. The stable key is Task:<id>.
    ids.sort();
    (project, ids)
}

#[derive(Default)]
pub struct Picks(pub Cell<usize>);

impl SelectionPort for Picks {
    fn resolve(&self, actor: &str, key: &str) -> Option<SelectionSnapshot> {
        assert_eq!(actor, "owner");
        self.0.set(self.0.get() + 1);
        Some(SelectionSnapshot {
            selection_id: key.into(),
            origin_id: "synthetic".into(),
            account_id: "acct".into(),
            root_id: "root".into(),
            host_id: None,
            object_id: format!("note-{key}"),
            content_id: format!("text-{key}"),
            kind: "text".into(),
            content: Some(format!("synthetic-{key}")),
            seq: key.parse().unwrap(),
            observed_at: STAMP.into(),
        })
    }
}

pub fn materials(f: &Case, picks: &Picks, n: usize) -> (BrowseMaterials, Vec<(String, String)>) {
    let mut source = None;
    let mut expected = vec![];
    for i in 1..=n {
        let saved = f
            .core
            .compose_materials_register_material(
                &f.user,
                NOW,
                &RegisterMaterial {
                    request_id: format!("pick-{i}"),
                    selection_id: i.to_string(),
                    source_id: None,
                    expected_revision: None,
                },
                picks,
            )
            .unwrap();
        assert_eq!(
            source.get_or_insert(saved.source.id.clone()),
            &saved.source.id
        );
        expected.push((saved.material.id, saved.version.id));
    }
    expected.sort();
    (
        BrowseMaterials {
            source_id: source.unwrap(),
            material_id: None,
            version_ids: None,
        },
        expected,
    )
}
