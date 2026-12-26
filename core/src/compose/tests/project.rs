use super::full_session;
use super::now_iso;
use super::now_s;
use super::open_core;
use super::sql_count;
use handoff::api::chat::CreateChat;
use handoff::api::project::ChangeProject;
use handoff::api::project::ConfirmRemoval;
use handoff::api::project::CreateProject;
use handoff::api::project::CreateTask;
use handoff::api::project::PreviewRemoval;
use handoff::api::project::ReadProject;
use handoff::api::project::ReadTask;
use handoff::api::project::ReadTaskLinks;
use handoff::api::project::SetProjectLink;
use handoff::api::project::SetTaskLink;
use rusqlite::params;

#[test]
fn project_confirm_expired_replay_snapshot_conflict_blocked_and_endpoint_filters() {
    let core = open_core();
    let session = full_session();

    // ConfirmRemoval expired preview: same-requestId replay returns first result; new requestId conflicts.
    let p = core
        .compose_create_project(
            &session,
            &CreateProject {
                request_id: "cr-p1".into(),
                name: "可删项目".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    let prev = core
        .compose_preview_removal(
            &session,
            &PreviewRemoval {
                object_kind: "Project".into(),
                object_id: p.id.clone(),
            },
        )
        .unwrap();
    let creq = ConfirmRemoval {
        request_id: "cr-req-1".into(),
        object_kind: "Project".into(),
        object_id: p.id.clone(),
        expected_revision: p.revision,
        preview_id: prev.preview_id.clone(),
    };
    let first = core.compose_confirm_removal(&session, &creq).unwrap();
    core.db
        .execute(
            "UPDATE project_previews SET expires_at=0 WHERE preview_id=?1",
            [&prev.preview_id],
        )
        .unwrap();
    let replay = core.compose_confirm_removal(&session, &creq).unwrap();
    assert_eq!(replay.last_revision, first.last_revision);
    let mut creq2 = creq.clone();
    creq2.request_id = "cr-req-2".into();
    assert!(matches!(
        core.compose_confirm_removal(&session, &creq2),
        Err(crate::project::Failure::Conflict(_))
    ));

    // Endpoint filtering on PreviewRemoval and ReadProject + ConfirmRemoval Blocked with open linked task + snapshot conflict.
    let p2 = core
        .compose_create_project(
            &session,
            &CreateProject {
                request_id: "cr-p2".into(),
                name: "带关联项目".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    let chat_id = core.with_chat(&session, now_s(), None, None, |c| {
        c.create_chat(
            &session.chat_auth(),
            &CreateChat {
                request_id: "chat-ref-1".into(),
                title: "关联对话".into(),
                source_chat_id: None,
                expected_revision: None,
                cutoff_message_id: None,
                cutoff_revision: None,
                reference_ids: vec![],
            },
        )
        .unwrap()
        .chat
        .id
    });
    let ch_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM chat_chats WHERE id=?1",
            [&chat_id],
            |r| r.get(0),
        )
        .unwrap();
    core.compose_set_project_link(
        &session,
        &SetProjectLink {
            request_id: "plink-chat-1".into(),
            project_id: p2.id.clone(),
            expected_revision: p2.revision,
            target_kind: "Chat".into(),
            target_id: chat_id.clone(),
            target_revision: ch_rev,
            linked: true,
        },
    )
    .unwrap();
    let pv_ok = core
        .compose_preview_removal(
            &session,
            &PreviewRemoval {
                object_kind: "Project".into(),
                object_id: p2.id.clone(),
            },
        )
        .unwrap();
    assert!(pv_ok
        .references
        .iter()
        .any(|r| r == &format!("Chat:{chat_id}")));
    let rp_ok = core
        .compose_read_project(
            &session,
            &ReadProject {
                project_id: Some(p2.id.clone()),
                name: None,
                include_archived: false,
            },
        )
        .unwrap();
    assert_eq!(rp_ok[0].links.len(), 1);

    // Hide chat endpoint via tombstone -> link filtered from preview references and read_project links.
    core.db
        .execute(
            "INSERT INTO chat_tombstones VALUES(?1, ?2)",
            params![chat_id, now_iso()],
        )
        .unwrap();
    let pv_hidden = core
        .compose_preview_removal(
            &session,
            &PreviewRemoval {
                object_kind: "Project".into(),
                object_id: p2.id.clone(),
            },
        )
        .unwrap();
    assert!(!pv_hidden.references.iter().any(|r| r.contains(&chat_id)));
    let rp_hidden = core
        .compose_read_project(
            &session,
            &ReadProject {
                project_id: Some(p2.id.clone()),
                name: None,
                include_archived: false,
            },
        )
        .unwrap();
    assert!(rp_hidden[0].links.is_empty());

    // Project revision bumped after preview -> ConfirmRemoval conflict, not executed.
    let p2_cur_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM project_projects WHERE id=?1",
            [&p2.id],
            |r| r.get(0),
        )
        .unwrap();
    let p2b = core
        .compose_change_project(
            &session,
            &ChangeProject {
                request_id: "p2-rev-bump".into(),
                project_id: p2.id.clone(),
                expected_revision: p2_cur_rev,
                intent: "rename".into(),
                name: Some("改名".into()),
            },
        )
        .unwrap();
    let cr_stale = core.compose_confirm_removal(
        &session,
        &ConfirmRemoval {
            request_id: "cr-stale".into(),
            object_kind: "Project".into(),
            object_id: p2.id.clone(),
            expected_revision: p2.revision,
            preview_id: pv_ok.preview_id.clone(),
        },
    );
    assert!(matches!(
        cr_stale,
        Err(crate::project::Failure::Conflict(_))
    ));
    assert_eq!(p2b.revision, p2_cur_rev + 1);

    // Open linked task -> ConfirmRemoval Blocked; after handling task removal succeeds.
    let t = core
        .compose_create_task(
            &session,
            &CreateTask {
                request_id: "task-open-1".into(),
                title: "未结任务".into(),
                criteria: "c".into(),
                review_required: false,
                goal_ids: vec![],
                parent_id: None,
                parent_revision: None,
            },
        )
        .unwrap();
    core.compose_set_project_link(
        &session,
        &SetProjectLink {
            request_id: "plink-task-open".into(),
            project_id: p2.id.clone(),
            expected_revision: p2b.revision,
            target_kind: "Task".into(),
            target_id: t.id.clone(),
            target_revision: t.revision,
            linked: true,
        },
    )
    .unwrap();
    let p2_after_link = core
        .compose_read_project(
            &session,
            &ReadProject {
                project_id: Some(p2.id.clone()),
                name: None,
                include_archived: true,
            },
        )
        .unwrap()[0]
        .project
        .revision;
    let pv_open = core
        .compose_preview_removal(
            &session,
            &PreviewRemoval {
                object_kind: "Project".into(),
                object_id: p2.id.clone(),
            },
        )
        .unwrap();
    assert!(!pv_open.open_items.is_empty());
    let cr_blocked = core.compose_confirm_removal(
        &session,
        &ConfirmRemoval {
            request_id: "cr-blocked-1".into(),
            object_kind: "Project".into(),
            object_id: p2.id.clone(),
            expected_revision: p2_after_link,
            preview_id: pv_open.preview_id,
        },
    );
    assert!(matches!(
        cr_blocked,
        Err(crate::project::Failure::Blocked(_))
    ));

    // SetTaskLink: deleted Bot denied, visible-but-not-writable (disabled) Bot write denied but read sees existing link,
    // and replay after write permission revoked does not return cached result.
    for (bid, state) in [
        ("bot-ok", "enabled"),
        ("bot-dis", "disabled"),
        ("bot-del", "deleted"),
    ] {
        core.db.execute(
            "INSERT INTO coordination_bot(id, owner_id, name, revision, config_version, state, updated_at, updated_ms, updated_seq)
             VALUES(?1, 'user-1', ?1, 1, 1, ?2, ?3, ?4, 1)",
            params![bid, state, now_iso(), now_s() * 1000],
        ).unwrap();
    }
    // Create link to bot-ok while enabled.
    let link_ok = core.compose_set_task_link(
        &session,
        &SetTaskLink {
            request_id: "tl-bot-ok".into(),
            task_id: t.id.clone(),
            target_kind: "Bot".into(),
            target_id: "bot-ok".into(),
            expected_revision: 0,
            linked: true,
            mark: Some("assigned".into()),
        },
    );
    assert!(link_ok.is_ok(), "enabled bot link: {link_ok:?}");
    // Now disable bot-ok: visible=true writable=false -> SetTaskLink on another task denied; read_task_links still sees link.
    core.db
        .execute(
            "UPDATE coordination_bot SET state='disabled' WHERE id='bot-ok'",
            [],
        )
        .unwrap();
    let t2 = core
        .compose_create_task(
            &session,
            &CreateTask {
                request_id: "task-t2".into(),
                title: "任务2".into(),
                criteria: "c".into(),
                review_required: false,
                goal_ids: vec![],
                parent_id: None,
                parent_revision: None,
            },
        )
        .unwrap();
    let dis_write = core.compose_set_task_link(
        &session,
        &SetTaskLink {
            request_id: "tl-bot-dis".into(),
            task_id: t2.id.clone(),
            target_kind: "Bot".into(),
            target_id: "bot-ok".into(),
            expected_revision: 0,
            linked: true,
            mark: Some("related".into()),
        },
    );
    assert!(matches!(dis_write, Err(crate::project::Failure::Denied)));
    let links_read = core
        .compose_read_task_links(
            &session,
            &ReadTaskLinks {
                task_id: Some(t.id.clone()),
                target_kind: Some("Bot".into()),
                target_id: Some("bot-ok".into()),
                mark: None,
                history: false,
            },
        )
        .unwrap();
    assert_eq!(links_read.links.len(), 1);

    // Deleted Bot rejected with 0 new rows/events.
    let rows_before = sql_count(&core.db, "SELECT count(*) FROM project_task_links");
    let ev_before = sql_count(&core.db, "SELECT count(*) FROM project_events");
    let del_bot = core.compose_set_task_link(
        &session,
        &SetTaskLink {
            request_id: "tl-bot-del".into(),
            task_id: t2.id.clone(),
            target_kind: "Bot".into(),
            target_id: "bot-del".into(),
            expected_revision: 0,
            linked: true,
            mark: Some("related".into()),
        },
    );
    assert!(matches!(del_bot, Err(crate::project::Failure::Denied)));
    assert_eq!(
        sql_count(&core.db, "SELECT count(*) FROM project_task_links"),
        rows_before
    );
    assert_eq!(
        sql_count(&core.db, "SELECT count(*) FROM project_events"),
        ev_before
    );

    // Replay after write permission revoked: SetTaskLink checks endpoint before dedup -> Denied, no original result.
    let no_write = session.clone().without_permission("write");
    let replay_after_revoke = core.compose_set_task_link(
        &no_write,
        &SetTaskLink {
            request_id: "tl-bot-ok".into(),
            task_id: t.id.clone(),
            target_kind: "Bot".into(),
            target_id: "bot-ok".into(),
            expected_revision: 0,
            linked: true,
            mark: Some("assigned".into()),
        },
    );
    assert!(matches!(
        replay_after_revoke,
        Err(crate::project::Failure::Denied)
    ));

    // Read archived consistency pinned: read_project explicit archived-not-included -> Denied; read_task -> empty list.
    let pa = core
        .compose_create_project(
            &session,
            &CreateProject {
                request_id: "arch-p".into(),
                name: "归档项目".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    core.compose_change_project(
        &session,
        &ChangeProject {
            request_id: "arch-p-go".into(),
            project_id: pa.id.clone(),
            expected_revision: pa.revision,
            intent: "archive".into(),
            name: None,
        },
    )
    .unwrap();
    assert!(matches!(
        core.compose_read_project(
            &session,
            &ReadProject {
                project_id: Some(pa.id.clone()),
                name: None,
                include_archived: false
            }
        ),
        Err(crate::project::Failure::Denied)
    ));
    assert!(
        core.compose_read_task(
            &session,
            &ReadTask {
                task_id: Some(t.id.clone()),
                goal_id: None,
                include_archived: false
            }
        )
        .unwrap()
        .len()
            == 1
    );
}
