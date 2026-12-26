use super::full_session;
use super::now_iso;
use super::now_s;
use super::open_core;
use super::uniq;
use crate::compose::CoordHostInputs;
use crate::compose::EventsAccessAdapter;
use crate::events::ViewAccessPort;

use crate::events::IncomingEvent;
use crate::events::IngestOutcome;
use handoff::api::chat::CreateChat;
use handoff::api::coordination::SetParticipation;
use handoff::api::project::CreateProject;
use handoff::api::project::CreateTask;
use handoff::api::project::ReadProject;
use handoff::api::project::SetProjectLink;
use handoff::api::project::SetTaskLink;
use serde_json::json;

#[test]
fn r2_f_r2_1_internal_events_projection_zero_residue_and_current_tombstones() {
    let core = open_core();
    let session = full_session();
    let p1 = core
        .compose_create_project(
            &session,
            &CreateProject {
                request_id: uniq("r2i-p1"),
                name: "P1".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    let p2 = core
        .compose_create_project(
            &session,
            &CreateProject {
                request_id: uniq("r2i-p2"),
                name: "P2".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    let mut inputs = CoordHostInputs::default();
    inputs.manageable_containers.insert(p1.id.clone());
    inputs.manageable_containers.insert(p2.id.clone());
    for pid in [&p1.id, &p2.id] {
        core.compose_set_participation(
            &session,
            &inputs,
            &now_iso(),
            &SetParticipation {
                request_id: uniq("r2i-sp"),
                subject_kind: "User".into(),
                subject_id: "user-1".into(),
                container_kind: "Project".into(),
                container_id: pid.clone(),
                container_revision: 1,
                present: true,
                expected_revision: 0,
            },
        )
        .unwrap();
    }
    let chat_id = core.with_chat(&session, now_s(), None, None, |c| {
        c.create_chat(
            &session.chat_auth(),
            &CreateChat {
                request_id: uniq("r2i-chat"),
                title: "t".into(),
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
                request_id: uniq("r2i-t"),
                title: "t".into(),
                criteria: "c".into(),
                review_required: false,
                goal_ids: vec![],
                parent_id: None,
                parent_revision: None,
            },
        )
        .unwrap();
    let proj_rev = |core: &crate::Core, pid: &str| -> i64 {
        core.compose_read_project(
            &session,
            &ReadProject {
                project_id: Some(pid.into()),
                name: None,
                include_archived: true,
            },
        )
        .unwrap()[0]
            .project
            .revision
    };
    for (pid, rev) in [(&p1.id, p1.revision), (&p2.id, p2.revision)] {
        core.compose_set_project_link(
            &session,
            &SetProjectLink {
                request_id: uniq("r2i-plink"),
                project_id: pid.clone(),
                expected_revision: proj_rev(&core, pid).max(rev),
                target_kind: "Task".into(),
                target_id: t.id.clone(),
                target_revision: t.revision,
                linked: true,
            },
        )
        .unwrap();
    }
    let base = format!("TaskLink|{}|Chat|{chat_id}", t.id);
    let ingest_tl =
        |core: &crate::Core, rev: i64, linked: bool, mark: Option<&str>, ev_id: &str| {
            core.compose_ingest_events(
                &session,
                now_s(),
                vec![IncomingEvent::new(
                    "archive-1",
                    "project",
                    "acctA",
                    "TaskLinkChanged",
                    json!({
                        "eventId": ev_id,
                        "taskId": t.id,
                        "targetKind": "Chat",
                        "targetId": chat_id,
                        "revision": rev,
                        "linked": linked,
                        "mark": mark,
                        "changeId": uniq("r2i-chg"),
                        "at": now_iso(),
                    }),
                )],
            )
            .unwrap()
        };
    let r1 = core
        .compose_set_task_link(
            &session,
            &SetTaskLink {
                request_id: uniq("r2i-stl1"),
                task_id: t.id.clone(),
                target_kind: "Chat".into(),
                target_id: chat_id.clone(),
                expected_revision: 0,
                linked: true,
                mark: Some("related".into()),
            },
        )
        .unwrap();
    assert!(matches!(
        ingest_tl(&core, r1, true, Some("related"), &uniq("r2i-e1"))[0],
        IngestOutcome::Applied { .. }
    ));
    let count_live_in_proj = |core: &crate::Core| -> usize {
        let mut stmt = core
            .db
            .prepare("SELECT fact FROM events_projection")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        let mut n = 0;
        for r in rows {
            let f: crate::events::RowFact = serde_json::from_str(&r.unwrap()).unwrap();
            if f.source_id == base && !f.deleted {
                n += 1;
            }
        }
        n
    };
    assert_eq!(count_live_in_proj(&core), 2);

    let r2 = core
        .compose_set_task_link(
            &session,
            &SetTaskLink {
                request_id: uniq("r2i-stl2"),
                task_id: t.id.clone(),
                target_kind: "Chat".into(),
                target_id: chat_id.clone(),
                expected_revision: r1,
                linked: false,
                mark: None,
            },
        )
        .unwrap();
    let out_unlink = ingest_tl(&core, r2, false, None, &uniq("r2i-e2"));
    assert!(matches!(out_unlink[0], IngestOutcome::Applied { .. }));
    assert_eq!(
        count_live_in_proj(&core),
        0,
        "events_projection must hold zero live rows for unlinked TaskLink"
    );
    // Also total rows (including non-deleted stale) for base in events_projection is zero.
    let mut stmt = core
        .db
        .prepare("SELECT fact FROM events_projection")
        .unwrap();
    let all_facts: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert!(all_facts.iter().all(|txt| {
        let f: crate::events::RowFact = serde_json::from_str(txt).unwrap();
        f.source_id != base
    }));

    // Defense-in-depth: a stale non-deleted TaskLink row is rejected by live
    // row_permitted, while row_permitted_for_removal still allows authorized remove.
    let stale_live = crate::events::RowFact {
        row_id: format!("{base}@{}", p1.id),
        source_kind: "TaskLink".into(),
        source_id: base.clone(),
        revision: r2,
        source_revision: r2,
        updated_at: Some(now_iso()),
        summary: "related".into(),
        provenance: vec![],
        gaps: vec![],
        allowed: vec![],
        version: None,
        deleted: false,
        summary_visible: true,
        audience: vec!["Task".into()],
        modes: vec!["links".into()],
        due_day: None,
        anchor_id: Some(p1.id.clone()),
        scope_id: Some(session.scope().to_string()),
    };
    let reader = crate::events::Reader::new(
        "archive-1",
        session.actor_id(),
        session.account_id(),
        session.scope(),
        session.purpose.clone(),
    );
    let access = EventsAccessAdapter::for_core(&core, &session, now_s());
    assert!(!access.row_permitted(&reader, "archive-1", &stale_live));
    assert!(access.row_permitted_for_removal(&reader, "archive-1", &stale_live));
}
