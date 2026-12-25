use super::full_session;
use super::now_iso;
use super::now_s;
use super::open_core;
use super::sql_count;
use super::view_query;
use crate::compose::CoordHostInputs;
use crate::compose::EventsSnapshotsAdapter;
use crate::compose::SessionPrincipal;
use crate::events::SnapshotReadPort;

use crate::events::IncomingEvent;
use crate::events::IngestOutcome;
use crate::events::PairRead;
use handoff::api::chat::CreateChat;
use handoff::api::coordination::SetParticipation;
use handoff::api::events::QueryView;
use handoff::api::events::ReadViewChanges;
use handoff::api::events::SubscribeView;
use handoff::api::project::ChangeProject;
use handoff::api::project::CreateProject;
use handoff::api::project::CreateTask;
use handoff::api::project::ReadProject;
use handoff::api::project::SetProjectLink;
use handoff::api::project::SetTaskLink;
use serde_json::json;

#[test]
fn participation_row_permission_revocation_and_tasklink_pair_and_coord_events() {
    let core = open_core();
    let session = full_session();
    let mut inputs = CoordHostInputs::default();
    inputs.users.push(handoff::api::coordination::User {
        id: "user-1".into(),
        name: "u1".into(),
        revision: 1,
    });

    let p = core
        .compose_create_project(
            &session,
            &CreateProject {
                request_id: "pa-create".into(),
                name: "P-A".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    inputs.manageable_containers.insert(p.id.clone());

    // Point 1: SetProjectLink rejects User/Bot targets and writes 0 rows.
    let link_before = sql_count(&core.db, "SELECT count(*) FROM project_links");
    let u_res = core.compose_set_project_link(
        &session,
        &SetProjectLink {
            request_id: "pl-user".into(),
            project_id: p.id.clone(),
            expected_revision: p.revision,
            target_kind: "User".into(),
            target_id: "user-1".into(),
            target_revision: 1,
            linked: true,
        },
    );
    assert!(matches!(u_res, Err(crate::project::Failure::Invalid(_))));
    let b_res = core.compose_set_project_link(
        &session,
        &SetProjectLink {
            request_id: "pl-bot".into(),
            project_id: p.id.clone(),
            expected_revision: p.revision,
            target_kind: "Bot".into(),
            target_id: "bot-x".into(),
            target_revision: 1,
            linked: true,
        },
    );
    assert!(matches!(b_res, Err(crate::project::Failure::Invalid(_))));
    assert_eq!(
        sql_count(&core.db, "SELECT count(*) FROM project_links"),
        link_before
    );

    // Point 1 & 8: SetParticipation single writer on coordination_participation, stale containerRevision rejected.
    let sp = core
        .compose_set_participation(
            &session,
            &inputs,
            &now_iso(),
            &SetParticipation {
                request_id: "part-add-1".into(),
                subject_kind: "User".into(),
                subject_id: "user-1".into(),
                container_kind: "Project".into(),
                container_id: p.id.clone(),
                container_revision: p.revision,
                present: true,
                expected_revision: 0,
            },
        )
        .unwrap();
    assert!(sp.participation.present);
    assert_eq!(
        sql_count(&core.db, "SELECT count(*) FROM project_links"),
        link_before
    );

    // Read project members via compose projection.
    let members = core
        .compose_project_members(&session, &inputs, &p.id)
        .unwrap();
    assert_eq!(members.len(), 1);
    // Other principal without read scope cannot read project members projection.
    let other = SessionPrincipal::for_user(
        "user-2",
        "srcA",
        "acctB",
        "profA",
        "archive-1",
        "other-scope",
        &["read"],
    );
    let other_res = core.compose_project_members(&other, &inputs, &p.id);
    assert!(
        other_res.is_err(),
        "non-participant other scope must not read participation projection"
    );

    // Ingest ProjectChanged for p -> visible in progress query while participation present.
    let ev = IncomingEvent::new(
        "archive-1",
        "project",
        "acctA",
        "ProjectChanged",
        json!({"eventId": "ev-part-p", "projectId": p.id, "revision": p.revision, "intent": "create"}),
    );
    core.compose_ingest_events(&session, now_s(), vec![ev])
        .unwrap();
    let q = view_query("q-part", &p.id, session.scope(), "progress", "Task");
    let page = core
        .compose_query_view(
            &session,
            now_s(),
            &QueryView {
                query_id: q.id.clone(),
                page_cursor_id: None,
            },
            &q,
        )
        .unwrap();
    assert_eq!(page.rows.len(), 1);
    let ch_cur = page.page.change_cursor_id.clone().unwrap();
    let sub = core
        .compose_subscribe_view(
            &session,
            now_s(),
            &SubscribeView {
                query_id: q.id.clone(),
                change_cursor_id: ch_cur.clone(),
                request_id: "sub-part-1".into(),
            },
            &q,
        )
        .unwrap();
    assert_ne!(sub.state, "closed");

    // Stale containerRevision after project revision bump is rejected and participation unchanged.
    let p2 = core
        .compose_change_project(
            &session,
            &ChangeProject {
                request_id: "p-rename-part".into(),
                project_id: p.id.clone(),
                expected_revision: p.revision,
                intent: "rename".into(),
                name: Some("P-A2".into()),
            },
        )
        .unwrap();
    let stale_sp = core.compose_set_participation(
        &session,
        &inputs,
        &now_iso(),
        &SetParticipation {
            request_id: "part-stale".into(),
            subject_kind: "User".into(),
            subject_id: "user-1".into(),
            container_kind: "Project".into(),
            container_id: p.id.clone(),
            container_revision: p.revision,
            present: false,
            expected_revision: 1,
        },
    );
    assert!(stale_sp.is_err());
    assert_eq!(
        core.compose_project_members(&session, &inputs, &p.id)
            .unwrap()
            .len(),
        1
    );

    // Same `present` repeated emits no new business event.
    let ev_before = sql_count(
        &core.db,
        "SELECT count(*) FROM coordination_event WHERE kind='ParticipantChanged'",
    );
    let noop_sp = core
        .compose_set_participation(
            &session,
            &inputs,
            &now_iso(),
            &SetParticipation {
                request_id: "part-same".into(),
                subject_kind: "User".into(),
                subject_id: "user-1".into(),
                container_kind: "Project".into(),
                container_id: p.id.clone(),
                container_revision: p2.revision,
                present: true,
                expected_revision: 1,
            },
        )
        .unwrap();
    assert!(noop_sp.participation.present);
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM coordination_event WHERE kind='ParticipantChanged'"
        ),
        ev_before
    );

    // Revoke participation (present=false) -> row_permitted/grant deny, query subscription closes.
    let rev_sp = core
        .compose_set_participation(
            &session,
            &inputs,
            &now_iso(),
            &SetParticipation {
                request_id: "part-revoke".into(),
                subject_kind: "User".into(),
                subject_id: "user-1".into(),
                container_kind: "Project".into(),
                container_id: p.id.clone(),
                container_revision: p2.revision,
                present: false,
                expected_revision: 1,
            },
        )
        .unwrap();
    assert!(!rev_sp.participation.present);
    let _read_res = core.compose_read_view_changes(
        &session,
        now_s(),
        &ReadViewChanges {
            subscription_id: sub.id.clone(),
            change_cursor_id: ch_cur.clone(),
        },
    );
    // read_view_changes precheck_reader(None) doesn't check query anchor; query_view(precheck_query) or row filter must deny/hide.
    let q_err = core
        .compose_query_view(
            &session,
            now_s(),
            &QueryView {
                query_id: q.id.clone(),
                page_cursor_id: None,
            },
            &q,
        )
        .unwrap_err();
    assert!(
        matches!(q_err, crate::events::Failure::Denied),
        "participation revoke closes query subscription: {q_err:?}"
    );
    let sub_state: String = core
        .db
        .query_row(
            "SELECT state FROM events_subscriptions WHERE id=?1",
            [&sub.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(sub_state, "closed");
    // Members projection also excludes present=false rows.
    let after_members = core.compose_project_members(&session, &inputs, &p.id);
    assert!(after_members.map(|v| v.is_empty()).unwrap_or(true));
    let present_db: bool = core.db.query_row(
        "SELECT present FROM coordination_participation WHERE subject_kind='User' AND subject_id='user-1' AND container_id=?1",
        [&p.id], |r| r.get(0),
    ).unwrap();
    assert!(!present_db);

    // Point 7: TaskLinkChanged exact pair read & Coordination events ingest & atomic batch rollback.
    let chat_id = core.with_chat(&session, now_s(), None, None, |c| {
        c.create_chat(
            &session.chat_auth(),
            &CreateChat {
                request_id: "tl-chat".into(),
                title: "tl".into(),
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
    let t = core
        .compose_create_task(
            &session,
            &CreateTask {
                request_id: "task-tl-1".into(),
                title: "任务".into(),
                criteria: "c1".into(),
                review_required: false,
                goal_ids: vec![],
                parent_id: None,
                parent_revision: None,
            },
        )
        .unwrap();
    let snap_adapter = EventsSnapshotsAdapter {
        db: &core.db,
        session: &session,
    };
    assert!(matches!(
        snap_adapter.read_link_pair(&crate::events::LinkReadRequest {
            archive: "archive-1".into(),
            source: "project".into(),
            account: "acctA".into(),
            task_id: t.id.clone(),
            target_kind: "Chat".into(),
            target_id: "nonexistent".into(),
            min_revision: 1,
        }),
        PairRead::Missing
    ));

    let rev_link = core
        .compose_set_task_link(
            &session,
            &SetTaskLink {
                request_id: "set-tl-1".into(),
                task_id: t.id.clone(),
                target_kind: "Chat".into(),
                target_id: chat_id.clone(),
                expected_revision: 0,
                linked: true,
                mark: Some("assigned".into()),
            },
        )
        .unwrap();
    assert!(rev_link >= 1);
    match snap_adapter.read_link_pair(&crate::events::LinkReadRequest {
        archive: "archive-1".into(),
        source: "project".into(),
        account: "acctA".into(),
        task_id: t.id.clone(),
        target_kind: "Chat".into(),
        target_id: chat_id.clone(),
        min_revision: rev_link,
    }) {
        PairRead::Present(f) => {
            assert_eq!(f.mark, "assigned");
            assert_eq!(f.task_id, t.id);
            assert_eq!(f.target_id, chat_id);
        }
        other => panic!("expected Present link pair, got {other:?}"),
    }

    let tl_proj = core
        .compose_read_project(
            &session,
            &ReadProject {
                project_id: Some(p.id.clone()),
                name: None,
                include_archived: true,
            },
        )
        .unwrap()
        .remove(0)
        .project;
    core.compose_set_project_link(
        &session,
        &SetProjectLink {
            request_id: "set-plink-tl-1".into(),
            project_id: p.id.clone(),
            expected_revision: tl_proj.revision,
            target_kind: "Task".into(),
            target_id: t.id.clone(),
            target_revision: t.revision,
            linked: true,
        },
    )
    .unwrap();

    // Ingest TaskLinkChanged from real project event log.
    let (_ev_id, payload_str): (String, String) = core.db.query_row(
        "SELECT event_id, payload FROM project_events WHERE kind='TaskLinkChanged' ORDER BY seq DESC LIMIT 1",
        [], |r| Ok((r.get(0)?, r.get(1)?)),
    ).unwrap();
    let payload_val: serde_json::Value = serde_json::from_str(&payload_str).unwrap();
    let tl_ev = IncomingEvent::new(
        "archive-1",
        "project",
        "acctA",
        "TaskLinkChanged",
        payload_val,
    );
    let tl_out = core
        .compose_ingest_events(&session, now_s(), vec![tl_ev])
        .unwrap();
    assert!(
        matches!(tl_out[0], IngestOutcome::Applied { .. }),
        "TaskLinkChanged applied: {tl_out:?}"
    );

    // Nonexistent pair in TaskLinkChanged -> Reset and zero partial log writes.
    let log_before = sql_count(&core.db, "SELECT count(*) FROM events_log");
    let bad_pair_ev = IncomingEvent::new(
        "archive-1",
        "project",
        "acctA",
        "TaskLinkChanged",
        json!({"eventId": "ev-bad-pair", "taskId": t.id, "targetKind": "Chat", "targetId": "missing-chat", "revision": 1, "linked": true, "mark": "assigned", "changeId": "c-bad", "actorId": "user-1", "at": now_iso()}),
    );
    assert!(core
        .compose_ingest_events(&session, now_s(), vec![bad_pair_ev])
        .is_err());
    assert_eq!(
        sql_count(&core.db, "SELECT count(*) FROM events_log"),
        log_before
    );

    // #71 4 coordination events real payloads ingest with kind = event name (not payload.kind).
    core.compose_set_participation(
        &session,
        &inputs,
        &now_iso(),
        &SetParticipation {
            request_id: "part-readd".into(),
            subject_kind: "User".into(),
            subject_id: "user-1".into(),
            container_kind: "Project".into(),
            container_id: p.id.clone(),
            container_revision: core
                .compose_read_project(
                    &session,
                    &ReadProject {
                        project_id: Some(p.id.clone()),
                        name: None,
                        include_archived: true,
                    },
                )
                .unwrap()[0]
                .project
                .revision,
            present: true,
            expected_revision: 2,
        },
    )
    .unwrap(); // participation present=true again (project still exists)
    let mut stmt = core
        .db
        .prepare("SELECT kind, payload FROM coordination_event")
        .unwrap();
    let c_rows: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert!(!c_rows.is_empty());
    for (kind, pl) in &c_rows {
        let v: serde_json::Value = serde_json::from_str(pl).unwrap();
        let ie = IncomingEvent::new("archive-1", "coordination", "acctA", kind.clone(), v);
        let out = core.compose_ingest_events(&session, now_s(), vec![ie]);
        assert!(
            out.is_ok(),
            "coordination event {kind} must ingest cleanly: {out:?}"
        );
    }

    // Foreign/wrong-source envelope in a batch rolls back whole batch atomically (projection/log zero new writes).
    let log_before = sql_count(&core.db, "SELECT count(*) FROM events_log");
    let good = IncomingEvent::new(
        "archive-1",
        "project",
        "acctA",
        "ProjectChanged",
        json!({"eventId":"good-batch-1","projectId":p.id,"revision":p2.revision,"intent":"rename"}),
    );
    let wrong_src = IncomingEvent::new(
        "archive-1",
        "project",
        "acctA",
        "RunChanged",
        json!({"eventId":"bad-src-1","runId":"x","revision":1}),
    );
    assert!(core
        .compose_ingest_events(&session, now_s(), vec![good, wrong_src])
        .is_err());
    assert_eq!(
        sql_count(&core.db, "SELECT count(*) FROM events_log"),
        log_before
    );
}
