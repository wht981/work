use super::fixture::{project, query, session, Local};
use handoff::api::{
    code,
    coordination::{SetParticipation, User},
    project::{ChangeProject, CreateProject, Project},
};
use records::{
    compose::{CoordHostInputs, SessionPrincipal},
    project::Failure,
    Core,
};

fn guest(scope: &str) -> SessionPrincipal {
    SessionPrincipal::for_user(
        "guest",
        "local",
        "other",
        "one",
        "archive",
        scope,
        &["read", "write"],
    )
}

fn change(project: &Project, intent: &str) -> ChangeProject {
    ChangeProject {
        request_id: format!("change-{intent}"),
        project_id: project.id.clone(),
        expected_revision: project.revision,
        intent: intent.into(),
        name: (intent == "rename").then(|| "新名称".into()),
    }
}

// Count both durable effects. A forbidden no-op must not reserve a request id.
fn changes(local: &Local) -> (i64, i64) {
    local
        .db()
        .query_row(
            "SELECT (SELECT count(*) FROM project_requests),
                (SELECT count(*) FROM project_events WHERE kind='ProjectChanged')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

#[test]
fn unrelated_writer_cannot_rename_even_with_exact_id_and_revision() {
    let local = Local::new("unrelated");
    let core = local.open();
    let owner = session("local", "one");
    let original = project(&core, &owner, "create");
    let request = change(&original, "rename");
    for other in [guest("scope"), guest(&original.id)] {
        assert!(matches!(
            core.compose_read_project(&other, &query(&original.id)),
            Err(Failure::Denied)
        ));
        assert_eq!(
            core.compose_change_project(&other, &request),
            Err(Failure::Denied)
        );
    }
    assert_eq!(changes(&local), (1, 1));
    drop(core);
    let core = local.open();
    assert_eq!(
        core.compose_read_project(&owner, &query(&original.id))
            .unwrap()[0]
            .project,
        original
    );
    let renamed = core.compose_change_project(&owner, &request).unwrap();
    assert_eq!((renamed.name.as_str(), renamed.revision), ("新名称", 2));
    assert_eq!(changes(&local), (2, 2));
}

#[test]
fn archive_and_restore_check_current_grant_before_write_and_replay() {
    let local = Local::new("expiry");
    let core = local.open();
    let owner = session("local", "one");
    let expired = owner.clone().with_grant_expiry(1, 0);
    let original = project(&core, &owner, "create");
    let archive = change(&original, "archive");
    assert!(matches!(
        core.compose_read_project(&expired, &query(&original.id)),
        Err(Failure::Expired)
    ));
    assert_eq!(
        core.compose_change_project(&expired, &archive),
        Err(Failure::Expired)
    );
    assert_eq!(changes(&local), (1, 1));
    let archived = core.compose_change_project(&owner, &archive).unwrap();
    assert!(archived.archived);
    assert_eq!(archived.revision, 2);
    drop(core);

    let core = local.open();
    let restore = change(&archived, "restore");
    for request in [&archive, &restore] {
        assert_eq!(
            core.compose_change_project(&expired, request),
            Err(Failure::Expired)
        );
        for denied in [
            owner.clone().without_permission("read"),
            owner.clone().without_permission("write"),
            owner.clone().with_grant_expiry(0, i64::MAX),
        ] {
            assert_eq!(
                core.compose_change_project(&denied, request),
                Err(Failure::Denied)
            );
        }
    }
    assert_eq!(changes(&local), (2, 2));
    let restored = core.compose_change_project(&owner, &restore).unwrap();
    assert!(!restored.archived);
    assert_eq!(restored.revision, 3);
    assert_eq!(
        core.compose_change_project(&owner, &archive).unwrap(),
        archived
    );
    assert_eq!(
        core.compose_read_project(&owner, &query(&original.id))
            .unwrap()[0]
            .project,
        restored
    );
    assert_eq!(changes(&local), (3, 3));
}

fn membership(core: &Core, owner: &SessionPrincipal, project: &Project, present: bool) {
    let mut inputs = CoordHostInputs::default();
    inputs.manageable_containers.insert(project.id.clone());
    inputs.users.push(User {
        id: "guest".into(),
        name: "访客".into(),
        revision: 1,
    });
    core.compose_set_participation(
        owner,
        &inputs,
        "2026-12-25T00:00:00Z",
        &SetParticipation {
            request_id: format!("participation-{present}"),
            subject_kind: "User".into(),
            subject_id: "guest".into(),
            container_kind: "Project".into(),
            container_id: project.id.clone(),
            container_revision: project.revision,
            present,
            expected_revision: if present { 0 } else { 1 },
        },
    )
    .unwrap();
}

#[test]
fn scoped_member_loses_receipt_and_edit_rights_after_revocation() {
    let local = Local::new("revoked-editor");
    let core = local.open();
    let owner = session("local", "one");
    let original = project(&core, &owner, "create");
    let member = guest(&original.id);
    membership(&core, &owner, &original, true);
    let read = |s| {
        core.compose_read_project(s, &query(&original.id))
            .unwrap()
            .remove(0)
            .project
    };
    let unscoped = guest("other-scope");
    let rename = change(&read(&unscoped), "rename");
    assert_eq!(
        core.compose_change_project(&unscoped, &rename),
        Err(Failure::Denied)
    );
    let receipt = core.compose_change_project(&member, &rename).unwrap();
    assert_eq!(
        core.compose_change_project(&member, &rename).unwrap(),
        receipt
    );
    assert_eq!(
        core.compose_change_project(&unscoped, &rename),
        Err(Failure::Denied)
    );
    membership(&core, &owner, &receipt, false);
    let expected = read(&owner);
    let before = changes(&local);
    drop(core);
    let core = local.open();
    for request in [rename, change(&expected, "archive")] {
        assert_eq!(
            core.compose_change_project(&member, &request),
            Err(Failure::Denied)
        );
    }
    assert_eq!(
        core.compose_read_project(&owner, &query(&original.id))
            .unwrap()[0]
            .project,
        expected
    );
    assert_eq!(changes(&local), before);
}

#[test]
fn expired_grant_cannot_create_or_replay_a_project_without_a_source() {
    let local = Local::new("create-expired");
    let core = local.open();
    let owner = session("local", "one");
    let expired = owner.clone().with_grant_expiry(1, 0);
    let create = CreateProject {
        request_id: "create".into(),
        name: "本地项目".into(),
        source_id: None,
        source_revision: None,
    };
    assert_eq!(
        core.compose_create_project(&expired, &create),
        Err(Failure::Expired)
    );
    assert_eq!(changes(&local), (0, 0));
    core.compose_create_project(&owner, &create).unwrap();
    assert_eq!(
        core.compose_create_project(&expired, &create),
        Err(Failure::Expired)
    );
    assert_eq!(changes(&local), (1, 1));
}

#[test]
fn expired_member_cannot_read_the_project_roster() {
    let local = Local::new("expired-roster");
    let core = local.open();
    let owner = session("local", "one");
    let original = project(&core, &owner, "create");
    membership(&core, &owner, &original, true);
    let member = guest(&original.id);
    let inputs = CoordHostInputs::default();
    assert_eq!(
        core.compose_project_members(&member, &inputs, &original.id)
            .unwrap()
            .len(),
        1
    );
    let expired = member.with_grant_expiry(1, 0);
    assert_eq!(
        core.compose_project_members(&expired, &inputs, &original.id)
            .unwrap_err()
            .code,
        code::AUTHORIZATION_EXPIRED
    );
}

#[test]
fn task_entry_points_share_the_grant_check_before_read_or_replay() {
    use handoff::api::project::{CreateTask, ReadTask};
    let local = Local::new("task-grant");
    let core = local.open();
    let owner = session("local", "one");
    let expired = owner.clone().with_grant_expiry(1, 0);
    let create = CreateTask {
        request_id: "create-task".into(),
        title: "本地任务".into(),
        criteria: "验证许可".into(),
        review_required: false,
        goal_ids: vec![],
        parent_id: None,
        parent_revision: None,
    };
    let task = core.compose_create_task(&owner, &create).unwrap();
    assert_eq!(
        core.compose_create_task(&expired, &create),
        Err(Failure::Expired)
    );
    let read = ReadTask {
        task_id: Some(task.id),
        goal_id: None,
        include_archived: false,
    };
    assert!(matches!(
        core.compose_read_task(&expired, &read),
        Err(Failure::Expired)
    ));
    assert_eq!(core.compose_read_task(&owner, &read).unwrap().len(), 1);
}
