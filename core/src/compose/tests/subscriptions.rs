use super::exp_iso;
use super::full_session;
use super::now_iso;
use super::now_s;
use super::open_core;
use super::sql_count;
use super::view_query;
use crate::compose::EventsAccessAdapter;
use crate::events::IncomingEvent;
use crate::events::IngestOutcome;
use crate::events::RowFact;
use crate::events::ViewAccessPort;
use handoff::api::chat::CreateChat;
use handoff::api::code;
use handoff::api::events::QueryView;
use handoff::api::events::ReadViewChanges;
use handoff::api::events::SubscribeView;
use handoff::api::events::ViewQuery;
use handoff::api::project::ChangeProject;
use handoff::api::project::CreateProject;
use rusqlite::params;
use serde_json::json;

// ===========================================================================
// 4. Events hard defects, row-level permissions and M7 context.
// ===========================================================================

#[test]
fn events_checkpoint_saved_and_replay_after_source_advance() {
    let core = open_core();
    let session = full_session();
    let chat_id = core.with_chat(&session, now_s(), None, None, |c| {
        c.create_chat(
            &session.chat_auth(),
            &CreateChat {
                request_id: "cp-chat-create".into(),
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
    core.db
        .execute(
            "INSERT INTO chat_checkpoints(id, chat_id, draft_id, draft_revision, anchor, focus, scroll_top, focus_area, text, reference_ids, saved_at)
             VALUES('cp-1', ?2, 'd-1', 3, 0, 0, 0.0, 'body', 't', '[]', ?1)",
            params![now_iso(), chat_id],
        )
        .unwrap();

    let cp_ev = IncomingEvent::new(
        "archive-1",
        "chat",
        "acctA",
        "CheckpointSaved",
        json!({
            "eventId": "ev-cp-1", "chatId": chat_id, "checkpointId": "cp-1",
            "draftId": "d-1", "draftRevision": 3
        }),
    );
    let out = core
        .compose_ingest_events(&session, now_s(), vec![cp_ev])
        .unwrap();
    assert!(
        matches!(out[0], IngestOutcome::Applied { .. }),
        "exact contract CheckpointSaved without revision must apply"
    );

    // ProjectChanged replay after source advanced must be Replayed, not Quarantined.
    let p = core
        .compose_create_project(
            &session,
            &CreateProject {
                request_id: "p-ev-1".into(),
                name: "事件项目".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    let ev = IncomingEvent::new(
        "archive-1",
        "project",
        "acctA",
        "ProjectChanged",
        json!({"eventId": "ev-p-1", "projectId": p.id, "revision": p.revision, "intent": "create"}),
    );
    let out1 = core
        .compose_ingest_events(&session, now_s(), vec![ev.clone()])
        .unwrap();
    assert!(matches!(out1[0], IngestOutcome::Applied { .. }));
    let changed = core
        .compose_change_project(
            &session,
            &ChangeProject {
                request_id: "p-ev-rename".into(),
                project_id: p.id.clone(),
                expected_revision: p.revision,
                intent: "rename".into(),
                name: Some("改名后".into()),
            },
        )
        .unwrap();
    assert_eq!(changed.revision, p.revision + 1);
    let out2 = core
        .compose_ingest_events(&session, now_s(), vec![ev.clone()])
        .unwrap();
    assert_eq!(out2[0], IngestOutcome::Replayed);
    assert_eq!(
        sql_count(&core.db, "SELECT count(*) FROM events_quarantine"),
        0
    );

    // Same eventId with different payload still quarantines.
    let mut forged = ev.clone();
    forged.payload["intent"] = json!("forged-intent");
    let out3 = core
        .compose_ingest_events(&session, now_s(), vec![forged])
        .unwrap();
    assert!(matches!(out3[0], IngestOutcome::Quarantined { .. }));
}

#[test]
fn events_row_permitted_default_false() {
    // Default row_permitted must be false.
    struct GrantOnly;
    impl ViewAccessPort for GrantOnly {
        fn grant(
            &self,
            _: &crate::events::Reader,
            _: i64,
            _: Option<&ViewQuery>,
        ) -> crate::events::AccessGrant {
            crate::events::AccessGrant::allowed(1, 4_000_000_000)
        }
    }
    let go = GrantOnly;
    let dummy_row = RowFact::new("r", "Task", "s", 1, "t", "sum");
    assert!(!go.row_permitted(
        &crate::events::Reader::new("archive-1", "u", "a", "s", "p"),
        "archive-1",
        &dummy_row
    ));
}

#[test]
fn m7_context_and_revoked_read_grant_closes_subscriptions_and_nonerror_mapping() {
    let core = open_core();
    let session = full_session();
    // Live read grant for the subject.
    core.execution_register_read_grant("rg-ev-m7", "srcA", "acctA", "profA", &exp_iso())
        .unwrap();
    let chat_id = core.with_chat(&session, now_s(), None, None, |c| {
        c.create_chat(
            &session.chat_auth(),
            &CreateChat {
                request_id: "m7-chat".into(),
                title: "m7".into(),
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
    let ch_ev = IncomingEvent::new(
        "archive-1",
        "chat",
        "acctA",
        "ChatChanged",
        json!({"eventId": "ev-m7-ch", "chatId": chat_id, "revision": 1, "change": "create"}),
    );
    core.compose_ingest_events(&session, now_s(), vec![ch_ev])
        .unwrap();

    let q = view_query("q-m7", &chat_id, session.scope(), "progress", "Chat");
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
    let ch_cur = page
        .page
        .change_cursor_id
        .clone()
        .expect("change cursor issued");
    let sub = core
        .compose_subscribe_view(
            &session,
            now_s(),
            &SubscribeView {
                query_id: q.id.clone(),
                change_cursor_id: ch_cur.clone(),
                request_id: "sub-m7-1".into(),
            },
            &q,
        )
        .unwrap();

    // M7 context matching on ViewAccessPort.
    let acc = EventsAccessAdapter {
        db: &core.db,
        session: &session,
        now: now_s(),
    };
    let base_reader = session.reader();
    assert!(acc.grant(&base_reader, now_s(), None).allowed);
    let wrong_account = crate::events::Reader {
        account: "acct-OTHER".into(),
        ..base_reader.clone()
    };
    let g = acc.grant(&wrong_account, now_s(), None);
    assert!(!g.allowed && g.identity_verified);
    let wrong_scope = crate::events::Reader {
        scope: "scope-OTHER".into(),
        ..base_reader.clone()
    };
    assert!(!acc.grant(&wrong_scope, now_s(), None).allowed);
    let wrong_purpose = crate::events::Reader {
        purpose: "other-purpose".into(),
        ..base_reader.clone()
    };
    assert!(!acc.grant(&wrong_purpose, now_s(), None).allowed);
    let wrong_principal = crate::events::Reader {
        principal: "user-2".into(),
        ..base_reader.clone()
    };
    let gp = acc.grant(&wrong_principal, now_s(), None);
    assert!(!gp.allowed && !gp.identity_verified);

    // Revoke read grant -> ReadViewChanges closes subscription and returns Denied with zero external port calls.
    core.execution_revoke_read_grant("rg-ev-m7").unwrap();
    let next_cur = page.page.change_cursor_id.clone().unwrap_or(ch_cur);
    let err = core
        .compose_read_view_changes(
            &session,
            now_s(),
            &ReadViewChanges {
                subscription_id: sub.id.clone(),
                change_cursor_id: next_cur,
            },
        )
        .unwrap_err();
    assert!(matches!(err, crate::events::Failure::Denied));
    let state: String = core
        .db
        .query_row(
            "SELECT state FROM events_subscriptions WHERE id=?1",
            [&sub.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "closed");

    // Non-error candidates and canonical error matrix entries.
    let desc = handoff::api::descriptor();
    let ne = desc["errorMapping"]["nonErrorCandidates"]
        .as_array()
        .unwrap();
    assert!(ne
        .iter()
        .any(|c| c["domain"] == "events" && c["name"] == "paused"));
    assert_eq!(crate::events::Failure::Paused.candidate(), "paused");
    assert!(crate::events::Failure::Paused.canonical().is_none());
    assert_eq!(
        crate::events::Failure::ForeignArchive.canonical(),
        Some("invalid")
    );
    assert_eq!(
        crate::events::Failure::TargetMissing("t".into()).canonical(),
        Some(code::TARGET_MISSING)
    );
}
