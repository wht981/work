use super::*;
use handoff::api::{
    coordination::{SetParticipation, User},
    project::ReadProject,
};
use records::compose::CoordHostInputs;

fn leader() -> SessionPrincipal {
    SessionPrincipal::for_user(
        "leader",
        "local",
        "other",
        "one",
        "archive",
        "scope",
        &["read", "write"],
    )
}

fn membership(core: &Core, id: &str, revision: i64, prior: i64, present: bool) {
    let mut inputs = CoordHostInputs::default();
    inputs.manageable_containers.insert(id.into());
    inputs.users.push(User {
        id: "alice".into(),
        name: "成员".into(),
        revision: 1,
    });
    core.compose_set_participation(
        &leader(),
        &inputs,
        "2026-12-25T00:00:00Z",
        &SetParticipation {
            request_id: format!("membership-{prior}"),
            subject_kind: "User".into(),
            subject_id: "alice".into(),
            container_kind: "Project".into(),
            container_id: id.into(),
            container_revision: revision,
            present,
            expected_revision: prior,
        },
    )
    .unwrap();
}

fn as_member(core: &Core, files: &Files<'_>) -> Selection {
    select_with_project(core, files, |source, revision| {
        let project = core
            .compose_create_project(
                &leader(),
                &CreateProject {
                    request_id: "create".into(),
                    name: "合作项目".into(),
                    source_id: None,
                    source_revision: None,
                },
            )
            .unwrap();
        membership(core, &project.id, project.revision, 0, true);
        let editor = SessionPrincipal::for_user(
            "alice",
            "source",
            "account",
            "profile",
            "archive",
            &project.id,
            &["read", "write"],
        );
        let link = core
            .compose_set_project_link(
                &editor,
                &SetProjectLink {
                    request_id: "link".into(),
                    project_id: project.id.clone(),
                    expected_revision: project.revision,
                    target_kind: "Source".into(),
                    target_id: source.into(),
                    target_revision: revision,
                    linked: true,
                },
            )
            .unwrap();
        assert!(link.changed);
        Some((project.id, link.container_revision))
    })
}

impl Selection {
    fn change_member(&self, core: &Core, prior: i64, present: bool) {
        membership(
            core,
            self.location.project_id.as_deref().unwrap(),
            self.location.project_revision.unwrap(),
            prior,
            present,
        );
    }

    fn read(&self, core: &Core, key: &str, files: &Files<'_>) -> PortResult<ReadOutcome> {
        core.compose_materials_read_material(
            &owner().without_permission("write"),
            NOW,
            key,
            &self.read,
            &grants(),
            Some(files),
        )
    }

    fn inspect(&self, core: &Core, key: &str, files: &Files<'_>) -> PortResult<LocationOutcome> {
        core.compose_materials_inspect_location(
            &owner().without_permission("write"),
            NOW,
            key,
            &self.inspect,
            &grants(),
            Some(files),
        )
    }
}

#[test]
fn revoked_member_cannot_replay_or_refresh_project_location_after_reopen() {
    let db = Database::new("participation");
    let core = db.open();
    let files = Files::default();
    let selected = as_member(&core, &files);
    let saved = selected.read(&core, "saved", &files).unwrap();
    assert!(matches!(&saved, ReadOutcome::Content(c) if c.text == "😀"));
    selected.change_member(&core, 1, false);
    drop(core);

    let core = db.open();
    let query = ReadProject {
        project_id: selected.location.project_id.clone(),
        name: None,
        include_archived: true,
    };
    assert!(matches!(
        core.compose_read_project(&owner(), &query),
        Err(records::project::Failure::Denied)
    ));
    let reads = ["saved", "fresh"].map(|k| selected.read(&core, k, &files));
    let inspections = ["inspect", "refresh"].map(|k| selected.inspect(&core, k, &files));
    assert_eq!((files.inspections.get(), files.reads.get()), (1, 1));
    for result in reads {
        assert_eq!(result, Err(Failure::Denied));
    }
    for result in inspections {
        assert_eq!(result, Err(Failure::Denied));
    }

    selected.change_member(&core, 2, true);
    assert_eq!(
        core.compose_read_project(&owner(), &query).unwrap().len(),
        1
    );
    assert_eq!(
        selected.inspect(&core, "refresh", &files),
        Ok(LocationOutcome::Verified(selected.location.clone()))
    );
    assert_eq!(selected.read(&core, "fresh", &files), Ok(saved));
    assert_eq!((files.inspections.get(), files.reads.get()), (2, 2));
}

#[test]
fn loss_of_membership_during_read_discards_the_fragment_even_after_restoration() {
    let db = Database::new("member-read");
    let core = db.open();
    let mut files = Files::default();
    let selected = as_member(&core, &files);
    let revoke = || selected.change_member(&core, 1, false);
    files.during_read = Some(&revoke);
    let result = selected.read(&core, "pending", &files);
    let replay = selected.read(&core, "pending", &files);
    assert_eq!(
        (result, replay),
        (Err(Failure::Denied), Err(Failure::Denied))
    );
    assert_eq!(files.reads.get(), 1);
    drop(core);

    let core = db.open();
    let files = Files::default();
    assert_eq!(
        selected.read(&core, "pending", &files),
        Err(Failure::Denied)
    );
    selected.change_member(&core, 2, true);
    assert_eq!(
        selected.read(&core, "pending", &files),
        Err(Failure::Unknown)
    );
    assert_eq!(files.reads.get(), 0);
    assert!(
        matches!(selected.read(&core, "retry-new", &files), Ok(ReadOutcome::Content(c)) if c.text == "😀")
    );
    assert_eq!(files.reads.get(), 1);
}

#[test]
fn loss_of_membership_during_inspection_cannot_verify_or_cache_location() {
    let db = Database::new("member-inspect");
    let core = db.open();
    let mut files = Files::default();
    let selected = as_member(&core, &files);
    let revoke = || selected.change_member(&core, 1, false);
    files.during_inspect = Some(&revoke);
    assert_eq!(
        selected.inspect(&core, "check", &files),
        Err(Failure::Denied)
    );
    selected.change_member(&core, 2, true);
    assert_eq!(
        selected.inspect(&core, "check", &files),
        Err(Failure::Unknown)
    );
    assert_eq!(files.inspections.get(), 2);
}

#[test]
fn owned_source_without_project_still_allows_scoped_reads() {
    let db = Database::new("no-project");
    let files = Files::default();
    let selected = select_with_project(&db.open(), &files, |_, _| None);
    for key in ["cached", "cached", "fresh"] {
        assert!(
            matches!(selected.read(&db.open(), key, &files), Ok(ReadOutcome::Content(c)) if c.text == "😀")
        );
    }
    assert_eq!((files.inspections.get(), files.reads.get()), (1, 2));
}
