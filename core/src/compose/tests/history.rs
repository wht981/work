use super::approve_scope;
use super::exp_iso;
use super::full_session;
use super::now_iso;
use super::now_s;
use super::open_core;
use super::view_query;
use super::MockExecPort;
use super::MockSelections;
use super::SendMode;
use crate::compose::MaterialsAccessAdapter;
use crate::events::IncomingEvent;
use crate::events::IngestOutcome;
use crate::materials::MaterialsDomain;
use crate::materials::SelectionSnapshot;
use crate::materials::KIND_TEXT;
use crate::materials::STATE_UNAVAILABLE;
use handoff::api::chat::CreateChat;
use handoff::api::events::QueryView;
use handoff::api::events::ReadViewChanges;
use handoff::api::events::SubscribeView;
use handoff::api::execution::SubmitRun;
use handoff::api::project::ChangeTask;
use handoff::api::project::CreateTask;
use handoff::api::project::ReadTask;
use serde_json::json;

#[test]
fn send_mode_zero_send_and_observed_accept_and_files_execution_events_ingest() {
    let core = open_core();
    let session = full_session();

    // ZeroSend on send stage -> not_sent, release once, no resend.
    let _g = approve_scope(
        &core,
        &session,
        "sc-zs-send",
        "act-zs-send",
        "route-zs-send",
        "T-zs",
        "v1",
        1,
    );
    let mut pz = MockExecPort {
        send_mode: SendMode::ZeroSend,
        ..Default::default()
    };
    let rz = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "sub-zs-send".into(),
                expected_revision: 1,
                scope_id: "sc-zs-send".into(),
            },
            &mut pz,
        )
        .unwrap();
    assert_eq!(rz.run.state, crate::dispatch::RUN_NOT_SENT);
    assert_eq!((pz.send_calls, pz.release_calls), (1, 1));

    // ObservedAccepted on send -> run becomes accepted with one recorded receipt.
    let _ga = approve_scope(
        &core,
        &session,
        "sc-obs-acc",
        "act-obs-acc",
        "route-obs-acc",
        "T-oa",
        "v1",
        1,
    );
    let mut pa = MockExecPort {
        send_mode: SendMode::ObservedAccepted,
        ..Default::default()
    };
    let ra = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "sub-obs-acc".into(),
                expected_revision: 1,
                scope_id: "sc-obs-acc".into(),
            },
            &mut pa,
        )
        .unwrap();
    assert_eq!(
        ra.run.state,
        crate::dispatch::RUN_ACCEPTED,
        "observed accepted receipt transitions run"
    );

    // Real execution events from dispatch_event log -> ingest into events domain.
    let exec_evs = core.execution_events().unwrap();
    let mut run_changed_evs = Vec::new();
    for e in exec_evs {
        if let crate::dispatch::ExecutionEvent::RunChanged(rc) = e {
            run_changed_evs.push(IncomingEvent::new(
                "archive-1",
                "execution",
                "acctA",
                "RunChanged",
                serde_json::to_value(&rc).unwrap(),
            ));
        }
    }
    assert!(!run_changed_evs.is_empty());
    let out_r = core
        .compose_ingest_events(&session, now_s(), run_changed_evs)
        .unwrap();
    assert!(!out_r.is_empty(), "RunChanged events ingested: {out_r:?}");

    // Real materials SourceChanged & MaterialVersionObserved events -> ingest into events domain.
    let acc = MaterialsAccessAdapter {
        db: &core.db,
        session: &session,
        now: now_s(),
    };
    let dm = MaterialsDomain::with_access(&core.db, session.actor_id(), &acc);
    let sels = MockSelections {
        snap: SelectionSnapshot {
            selection_id: "sel-ev-m".into(),
            origin_id: "orig-ev-m".into(),
            account_id: session.account_id().into(),
            root_id: "root-ev".into(),
            host_id: Some("host-ev".into()),
            object_id: "obj-ev".into(),
            content_id: "c-ev-1".into(),
            kind: KIND_TEXT.into(),
            content: Some("ev".into()),
            seq: 1,
            observed_at: now_iso(),
        },
    };
    let m_out = dm
        .register_material(
            &handoff::api::files::RegisterMaterial {
                request_id: "reg-ev-m".into(),
                selection_id: "sel-ev-m".into(),
                source_id: None,
                expected_revision: None,
            },
            &sels,
        )
        .unwrap();
    dm.observe_source_state(&m_out.source.id, m_out.source.revision, STATE_UNAVAILABLE)
        .unwrap();
    let mut f_evs = Vec::new();
    {
        let mut st = core.db.prepare("SELECT kind, payload FROM files_events WHERE kind IN ('SourceChanged','MaterialVersionObserved')").unwrap();
        let rows: Vec<(String, String)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        for (kind, pl) in rows {
            f_evs.push(IncomingEvent::new(
                "archive-1",
                "files",
                "acctA",
                kind,
                serde_json::from_str(&pl).unwrap(),
            ));
        }
    }
    assert!(!f_evs.is_empty());
    let out_f = core
        .compose_ingest_events(&session, now_s(), f_evs)
        .unwrap();
    assert!(
        out_f
            .iter()
            .any(|o| matches!(o, IngestOutcome::Applied { .. })),
        "files events applied: {out_f:?}"
    );
}

#[test]
fn archived_read_consistency_and_old_closed_subscription_not_revived_by_regrant() {
    let core = open_core();
    let session = full_session();
    let t = core
        .compose_create_task(
            &session,
            &CreateTask {
                request_id: "arch-t-1".into(),
                title: "归档任务".into(),
                criteria: "c".into(),
                review_required: false,
                goal_ids: vec![],
                parent_id: None,
                parent_revision: None,
            },
        )
        .unwrap();
    core.compose_change_task(
        &session,
        &ChangeTask {
            request_id: "arch-t-go".into(),
            task_id: t.id.clone(),
            expected_revision: t.revision,
            intent: "archive".into(),
            reason: None,
            basis_id: None,
            version: None,
            basis_revision: None,
        },
    )
    .unwrap();
    assert!(core
        .compose_read_task(
            &session,
            &ReadTask {
                task_id: Some(t.id.clone()),
                goal_id: None,
                include_archived: false
            }
        )
        .unwrap()
        .is_empty());
    assert_eq!(
        core.compose_read_task(
            &session,
            &ReadTask {
                task_id: Some(t.id.clone()),
                goal_id: None,
                include_archived: true
            }
        )
        .unwrap()
        .len(),
        1
    );

    // Revoke read grant then re-grant a NEW read grant: old closed subscription/cursor is not resurrected.
    core.execution_register_read_grant("rg-old-1", "srcA", "acctA", "profA", &exp_iso())
        .unwrap();
    let mut core = core;
    let _ = &mut core;
    let chat_id = core.with_chat(&session, now_s(), None, None, |c| {
        c.create_chat(
            &session.chat_auth(),
            &CreateChat {
                request_id: "arch-chat".into(),
                title: "c".into(),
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
    core.compose_ingest_events(
        &session,
        now_s(),
        vec![IncomingEvent::new(
            "archive-1",
            "chat",
            "acctA",
            "ChatChanged",
            json!({"eventId":"ev-arch-c1","chatId":chat_id,"revision":1,"change":"create"}),
        )],
    )
    .unwrap();
    let q = view_query("q-arch-old", &chat_id, session.scope(), "progress", "Chat");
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
    let ch_cur = page.page.change_cursor_id.clone().unwrap();
    let sub = core
        .compose_subscribe_view(
            &session,
            now_s(),
            &SubscribeView {
                query_id: q.id.clone(),
                change_cursor_id: ch_cur.clone(),
                request_id: "sub-arch-old".into(),
            },
            &q,
        )
        .unwrap();
    core.execution_revoke_read_grant("rg-old-1").unwrap();
    assert!(core
        .compose_read_view_changes(
            &session,
            now_s(),
            &ReadViewChanges {
                subscription_id: sub.id.clone(),
                change_cursor_id: ch_cur.clone(),
            }
        )
        .is_err());
    // Re-grant a fresh live read grant -> old closed subscription remains closed and old read not served.
    core.execution_register_read_grant("rg-new-2", "srcA", "acctA", "profA", &exp_iso())
        .unwrap();
    assert!(core
        .compose_read_view_changes(
            &session,
            now_s(),
            &ReadViewChanges {
                subscription_id: sub.id.clone(),
                change_cursor_id: ch_cur,
            }
        )
        .is_err());
    let st: String = core
        .db
        .query_row(
            "SELECT state FROM events_subscriptions WHERE id=?1",
            [&sub.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(st, "closed");
}
