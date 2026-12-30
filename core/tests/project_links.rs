#[path = "project_links/authorization.rs"]
mod authorization;
#[path = "project_links/fixture.rs"]
mod fixture;

use fixture::*;
use handoff::api::{
    files::RevokeSource,
    project::{PreviewRemoval, ReadProject, SetProjectLink},
};
use records::project::Failure;

#[test]
fn p2_c02_normal() {
    let local = Local::new("normal");
    let s = session("local", "one");
    let core = local.open();
    let a = project(&core, &s, "a");
    let b = project(&core, &s, "b");
    assert_ne!(a.id, b.id);
    let chat = chat(&core, &s);
    let task = task(&core, &s);
    let source = local.source(&core, &s);
    let first = link("a-chat", &a, 1, "Chat", &chat);
    for request in [
        first.clone(),
        link("b-chat", &b, 1, "Chat", &chat),
        link("b-task", &b, 2, "Task", &task),
        link("b-source", &b, 3, "Source", &source),
    ] {
        let result = core.compose_set_project_link(&s, &request).unwrap();
        assert!(result.changed);
        assert_eq!(result.container_revision, request.expected_revision + 1);
    }
    let unlink = SetProjectLink {
        request_id: "remove-a".into(),
        expected_revision: 2,
        linked: false,
        ..first.clone()
    };
    assert_eq!(
        core.compose_set_project_link(&s, &unlink)
            .unwrap()
            .container_revision,
        3
    );
    drop(core);

    let core = local.open();
    assert_eq!(
        core.compose_set_project_link(&s, &first)
            .unwrap()
            .container_revision,
        2
    );
    let left = core
        .compose_read_project(&s, &query(&a.id))
        .unwrap()
        .remove(0);
    assert_eq!(left.project.revision, 3);
    assert!(left.links.is_empty());
    let right = core
        .compose_read_project(&s, &query(&b.id))
        .unwrap()
        .remove(0);
    assert_eq!(right.project.revision, 4);
    let links: Vec<_> = right
        .links
        .iter()
        .map(|l| {
            assert_eq!(l.project_id, b.id);
            (l.target_kind.as_str(), &l.target_id, l.revision)
        })
        .collect();
    assert_eq!(
        links,
        [
            ("Chat", &chat.0, 2),
            ("Source", &source.0, 4),
            ("Task", &task.0, 3)
        ]
    );
    check_history(&core, &s, &chat.0);
    let db = local.db();
    let mut statement = db
        .prepare(
            "SELECT object_id,revision,json_extract(payload,'$.intent')
         FROM project_events WHERE kind='ProjectChanged' ORDER BY seq",
        )
        .unwrap();
    let events: Vec<(String, i64, String)> = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        events,
        vec![
            (a.id.clone(), 1, "create".into()),
            (b.id.clone(), 1, "create".into()),
            (a.id.clone(), 2, "link".into()),
            (b.id.clone(), 2, "link".into()),
            (b.id.clone(), 3, "link".into()),
            (b.id, 4, "link".into()),
            (a.id, 3, "unlink".into())
        ]
    );
    local.check_effects(5);
}

#[test]
fn p2_c02_reject() {
    let local = Local::new("reject");
    let s = session("local", "one");
    let core = local.open();
    let a = project(&core, &s, "a");
    let b = project(&core, &s, "b");
    let chat = chat(&core, &s);
    let task = task(&core, &s);
    let source = local.source(&core, &s);
    assert!(matches!(core.compose_read_project(&s, &ReadProject {
        name: Some(NAME.into()), project_id: None, include_archived: false,
    }), Err(Failure::Ambiguous(candidates)) if candidates.len()==2));
    let req = link("attach", &a, 1, "Source", &source);
    core.compose_set_project_link(&s, &req).unwrap();
    let revoked = core
        .compose_materials_revoke_source(
            &s,
            NOW,
            &RevokeSource {
                request_id: "revoke".into(),
                source_id: source.0.clone(),
                expected_revision: source.1,
            },
        )
        .unwrap()
        .source;
    drop(core);

    let core = local.open();
    let view = core
        .compose_read_project(&s, &query(&a.id))
        .unwrap()
        .remove(0);
    assert!(view.links.is_empty(), "revoked source still visible");
    let preview = core
        .compose_preview_removal(
            &s,
            &PreviewRemoval {
                object_kind: "Project".into(),
                object_id: a.id.clone(),
            },
        )
        .unwrap();
    assert!(preview.references.is_empty());
    assert!(matches!(
        core.compose_set_project_link(&s, &req),
        Err(Failure::Unavailable(_))
    ));
    let current = SetProjectLink {
        request_id: "retry".into(),
        expected_revision: 2,
        target_revision: revoked.revision,
        ..req
    };
    assert!(matches!(
        core.compose_set_project_link(&s, &current),
        Err(Failure::Unavailable(_))
    ));
    let remove = SetProjectLink {
        request_id: "detach".into(),
        linked: false,
        ..current
    };
    core.compose_set_project_link(&s, &remove).unwrap();
    for denied in [
        s.clone().without_permission("read"),
        s.clone().without_permission("write"),
    ] {
        assert_eq!(
            core.compose_set_project_link(&denied, &link("task", &b, 1, "Task", &task)),
            Err(Failure::Denied)
        );
    }
    assert_eq!(
        core.compose_set_project_link(
            &s.clone().with_grant_expiry(1, 0),
            &link("expired", &b, 1, "Task", &task)
        ),
        Err(Failure::Expired)
    );
    let attach = link("chat-link", &b, 1, "Chat", &chat);
    core.compose_set_project_link(&s, &attach).unwrap();
    for other in [session("foreign", "one"), session("local", "two")] {
        assert_eq!(
            core.compose_set_project_link(&other, &attach),
            Err(Failure::Denied)
        );
        assert!(core.compose_read_project(&other, &query(&b.id)).unwrap()[0]
            .links
            .is_empty());
    }
    assert_eq!(
        core.compose_read_project(&s, &query(&b.id)).unwrap()[0]
            .links
            .len(),
        1
    );
    check_history(&core, &s, &chat.0);
    local.check_effects(3);
}

#[test]
fn same_name_candidates_and_source_access_follow_current_identity() {
    use handoff::api::coordination::{SetParticipation, User};
    use records::compose::{CoordHostInputs, SessionPrincipal};

    let local = Local::new("identity");
    let core = local.open();
    let s = session("local", "one");
    let guest = SessionPrincipal::for_user(
        "guest",
        "local",
        "local",
        "one",
        "archive",
        "scope",
        &["read", "write"],
    );
    let a = project(&core, &s, "a");
    let b = project(&core, &guest, "b");
    let source = local.source(&core, &s);
    let attach = link("attach", &a, 1, "Source", &source);
    core.compose_set_project_link(&s, &attach).unwrap();

    let by_name = ReadProject {
        project_id: None,
        name: Some(NAME.into()),
        include_archived: false,
    };
    let visible = core.compose_read_project(&guest, &by_name).unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].project.id, b.id);
    let foreign = session("other", "one");
    assert!(
        core.compose_read_project(&foreign, &query(&a.id)).unwrap()[0]
            .links
            .is_empty()
    );
    assert_eq!(
        core.compose_set_project_link(&foreign, &attach),
        Err(Failure::Denied)
    );
    assert_eq!(
        core.compose_set_project_link(&guest, &link("copy", &b, 1, "Source", &source)),
        Err(Failure::Denied)
    );

    let mut inputs = CoordHostInputs::default();
    inputs.manageable_containers.insert(a.id.clone());
    inputs.users.push(User {
        id: "guest".into(),
        name: "访客".into(),
        revision: 1,
    });
    let participate = |present, expected_revision| {
        let revision = core.compose_read_project(&s, &query(&a.id)).unwrap()[0]
            .project
            .revision;
        core.compose_set_participation(
            &s,
            &inputs,
            "2026-12-25T00:00:00Z",
            &SetParticipation {
                request_id: format!("guest-{expected_revision}"),
                subject_kind: "User".into(),
                subject_id: "guest".into(),
                container_kind: "Project".into(),
                container_id: a.id.clone(),
                container_revision: revision,
                present,
                expected_revision,
            },
        )
        .unwrap();
    };
    participate(true, 0);
    assert!(
        matches!(core.compose_read_project(&guest,&by_name),Err(Failure::Ambiguous(c)) if c.len()==2)
    );
    assert!(core.compose_read_project(&guest, &query(&a.id)).unwrap()[0]
        .links
        .is_empty());
    let guest_task = task(&core, &guest);
    assert_eq!(
        core.compose_set_project_link(&guest, &link("unscoped", &a, 2, "Task", &guest_task)),
        Err(Failure::Denied)
    );
    participate(false, 1);
    drop(core);
    let core = local.open();
    assert!(matches!(
        core.compose_read_project(&guest, &query(&a.id)),
        Err(Failure::Denied)
    ));
    assert_eq!(
        core.compose_read_project(&s, &query(&a.id)).unwrap()[0].links[0].target_id,
        source.0
    );
    local.check_effects(1);
}

#[test]
fn late_unlink_cannot_overwrite_a_new_relation_or_remove_the_target() {
    let local = Local::new("relink");
    let s = session("local", "one");
    let core = local.open();
    let a = project(&core, &s, "a");
    let source = local.source(&core, &s);
    let task = task(&core, &s);
    for (kind, target, revision) in [("Task", &task, 1), ("Source", &source, 4)] {
        let request = |step, rev| link(&format!("{kind}-{step}"), &a, rev, kind, target);
        let remove = SetProjectLink {
            linked: false,
            ..request("remove", revision + 1)
        };
        core.compose_set_project_link(&s, &request("start", revision))
            .unwrap();
        let receipt = core.compose_set_project_link(&s, &remove).unwrap();
        core.compose_set_project_link(&s, &request("again", revision + 2))
            .unwrap();
        assert_eq!(core.compose_set_project_link(&s, &remove).unwrap(), receipt);
        let stale = SetProjectLink {
            request_id: format!("{kind}-late"),
            ..remove
        };
        assert!(matches!(
            core.compose_set_project_link(&s, &stale),
            Err(Failure::Conflict(_))
        ));
    }
    drop(core);
    let core = local.open();
    let view = core
        .compose_read_project(&s, &query(&a.id))
        .unwrap()
        .remove(0);
    assert_eq!(view.project.revision, 7);
    assert_eq!(view.links.len(), 2);
    assert_eq!(
        (&view.links[0].target_id, view.links[0].revision),
        (&source.0, 7)
    );
    assert_eq!(
        (&view.links[1].target_id, view.links[1].revision),
        (&task.0, 4)
    );
    local.check_effects(6);
}

#[test]
fn removal_receipt_rechecks_sources_and_never_cascades_to_materials() {
    use handoff::api::{files::BrowseMaterials, project::ConfirmRemoval};

    let local = Local::new("receipt");
    let core = local.open();
    let s = session("local", "one");
    let a = project(&core, &s, "a");
    let source = local.source(&core, &s);
    let missing = link("missing", &a, 1, "Source", &("not-a-source".into(), 1));
    assert_eq!(
        core.compose_set_project_link(&s, &missing),
        Err(Failure::Denied)
    );
    let attach = link("source", &a, 1, "Source", &source);
    core.compose_set_project_link(&s, &attach).unwrap();
    let preview = core
        .compose_preview_removal(
            &s,
            &PreviewRemoval {
                object_kind: "Project".into(),
                object_id: a.id.clone(),
            },
        )
        .unwrap();
    assert_eq!(preview.references, [format!("Source:{}", source.0)]);
    let request = ConfirmRemoval {
        request_id: "remove".into(),
        object_kind: "Project".into(),
        object_id: a.id.clone(),
        expected_revision: preview.revision,
        preview_id: preview.preview_id,
    };
    let removed = core.compose_confirm_removal(&s, &request).unwrap();
    assert_eq!(removed.invalidated, preview.references);
    core.compose_materials_browse_materials(
        &s,
        NOW,
        &BrowseMaterials {
            source_id: source.0.clone(),
            material_id: None,
            version_ids: None,
        },
    )
    .unwrap();
    core.compose_materials_revoke_source(
        &s,
        NOW,
        &RevokeSource {
            request_id: "revoke".into(),
            source_id: source.0,
            expected_revision: source.1,
        },
    )
    .unwrap();
    drop(core);
    let core = local.open();
    let replay = core.compose_confirm_removal(&s, &request).unwrap();
    assert!(replay.invalidated.is_empty());
    assert_eq!(replay.last_revision, removed.last_revision);
    assert!(matches!(
        core.compose_read_project(&s, &query(&a.id)),
        Err(Failure::Denied)
    ));
    local.check_effects(1);
}

#[test]
fn another_account_cannot_attach_a_source_even_with_the_current_revision() {
    let local = Local::new("account");
    let owner = session("local", "one");
    let other = session("other", "one");
    let core = local.open();
    let a = project(&core, &owner, "a");
    let b = project(&core, &owner, "b");
    let source = local.source(&core, &owner);
    let attach = link("other-account", &a, 1, "Source", &source);
    assert_eq!(
        core.compose_set_project_link(&other, &attach),
        Err(Failure::Denied)
    );
    drop(core);

    let core = local.open();
    for id in [&a.id, &b.id] {
        let project = core
            .compose_read_project(&owner, &query(id))
            .unwrap()
            .remove(0);
        assert!(project.links.is_empty());
        assert_eq!(project.project.revision, 1);
    }
    let db = local.db();
    let counts: (i64, i64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM project_links),
                (SELECT count(*) FROM project_events WHERE kind='ProjectChanged')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(counts, (0, 2));
    local.check_effects(0);
    assert!(
        core.compose_set_project_link(&owner, &attach)
            .unwrap()
            .changed
    );
    local.check_effects(1);
}
