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

mod conversation {
    use super::super::{
        now_s, read_chat_req, ready_chat, sql_count, view_query, MockExecPort, MockHarnessPort,
        MockRecPort, ReadyChat,
    };
    use super::*;
    use crate::chat::{ReadChatResult, RegisterInbound, SendRequest};
    use crate::compose::{chat_event_to_incoming, SessionPrincipal};
    use crate::harness::{self, HarnessPort};
    use handoff::api::chat::{ReadChat, SaveMessage, SelectChatTarget};
    use handoff::api::events::{QueryView, RebuildView, ViewQuery, ViewRow};
    use handoff::api::execution::{ReadRun, Run};
    use handoff::api::harness::{PreviewSessionRoute, RefreshHarnessCapabilities};

    struct TwoModels(MockHarnessPort);
    impl HarnessPort for TwoModels {
        fn read_catalog(&mut self, req: &harness::CatalogRequest) -> Option<harness::CatalogPage> {
            let mut page = self.0.read_catalog(req)?;
            page.revision = 2;
            page.model_ids.push("m8".into());
            Some(page)
        }
        fn inspect(&mut self, _: &harness::InspectRequest) -> Option<harness::NativeObservation> {
            panic!("unexpected lookup")
        }
        fn subscribe(&mut self, _: &harness::SubscribeRequest) -> Option<String> {
            panic!("unexpected subscribe")
        }
        fn unsubscribe(&mut self, _: &str) {
            panic!("unexpected unsubscribe")
        }
    }

    struct Sent {
        core: crate::Core,
        who: SessionPrincipal,
        a: ReadyChat,
        run: Run,
        exec: MockExecPort<'static>,
    }

    impl Sent {
        fn new() -> Self {
            let mut core = open_core();
            let who = full_session();
            let a = ready_chat(&mut core, &who, "v4-env", "v4-a");
            let mut exec = MockExecPort::default();
            core.with_chat(&who, now_s(), Some(&mut exec), None, |chat| {
                chat.send_message(
                    &who.chat_auth(),
                    &SendRequest {
                        request_id: "original".into(),
                        chat_id: a.chat_id.clone(),
                        message_id: a.message_id.clone(),
                        thread: a.thread.clone(),
                    },
                )
                .unwrap()
            });
            let mut runs = core
                .execution_read_run(
                    &who.dispatch_caller("srcA"),
                    &ReadRun {
                        request_id: None,
                        run_id: None,
                        message_id: Some(a.message_id.clone()),
                    },
                )
                .unwrap()
                .runs;
            assert_eq!((runs.len(), exec.send_calls), (1, 1));
            let run = runs.pop().unwrap();
            Self {
                core,
                who,
                a,
                run,
                exec,
            }
        }

        fn route_b(&mut self) -> String {
            let (scope_id, selection): (String, i64) = self
                .core
                .db
                .query_row(
                    "SELECT scope_id,selection FROM harness_route WHERE id=?",
                    [&self.a.route_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            let mut catalog = TwoModels(MockHarnessPort::default());
            self.core
                .harness_refresh_capabilities(
                    &mut catalog,
                    &now_iso(),
                    &RefreshHarnessCapabilities {
                        request_id: uniq("refresh"),
                        harness_id: self.a.harness_id.clone(),
                        scope_id: scope_id.clone(),
                        selection,
                    },
                )
                .unwrap();
            assert_eq!(catalog.0.catalog_calls, 1);
            self.core
                .harness_preview_route(
                    &now_iso(),
                    &PreviewSessionRoute {
                        chat_id: self.a.chat_id.clone(),
                        harness_id: self.a.harness_id.clone(),
                        selection,
                        mode: "new".into(),
                        scope_id,
                        model_id: Some("m8".into()),
                        session_id: None,
                        source_session_id: None,
                        cutoff_id: None,
                        material_ids: vec![],
                    },
                )
                .unwrap()
                .route
                .unwrap()
                .id
        }

        fn save_on(&self, route: &str, revision: i64) -> i64 {
            let auth = self.who.chat_auth();
            self.core.with_chat(&self.who, now_s(), None, None, |chat| {
                let ReadChatResult::Targets(targets) = chat
                    .read_chat(
                        &auth,
                        &ReadChat {
                            route_id: Some(route.into()),
                            ..read_chat_req("targets", &self.a.chat_id)
                        },
                    )
                    .unwrap()
                else {
                    panic!("missing target")
                };
                let selected = chat
                    .select_chat_target(
                        &auth,
                        &SelectChatTarget {
                            request_id: uniq("pick"),
                            chat_id: self.a.chat_id.clone(),
                            expected_revision: revision,
                            target_id: Some(targets.target.unwrap().id),
                            location_id: None,
                        },
                    )
                    .unwrap();
                let saved = chat
                    .save_message(
                        &auth,
                        &SaveMessage {
                            request_id: uniq("message"),
                            chat_id: self.a.chat_id.clone(),
                            expected_revision: selected.chat.revision,
                            text: "same input".into(),
                            reference_ids: vec![],
                            target_id: None,
                            draft_revision: None,
                        },
                    )
                    .unwrap();
                assert_eq!(saved.message.route_id.as_deref(), Some(route));
                saved.chat_revision
            })
        }

        fn reply(&self, run: &Run) -> Result<String, handoff::api::ApiError> {
            self.core.with_chat(&self.who, now_s(), None, None, |c| {
                c.register_inbound_with_origin(
                    &self.who.chat_auth(),
                    &RegisterInbound {
                        request_id: uniq("late"),
                        chat_id: self.a.chat_id.clone(),
                        source: "native".into(),
                        author_id: None,
                        source_run_id: Some(run.id.clone()),
                        source_ref: Some("vendor-1".into()),
                        text: Some("late".into()),
                        reference_ids: vec![],
                    },
                    Some(("original", run)),
                )
                .map(|s| s.message.id)
            })
        }

        fn query(&self, id: &str, chat: &str) -> ViewQuery {
            view_query(id, chat, self.who.scope(), "progress", "Chat")
        }

        fn rows(&self, q: &ViewQuery) -> Vec<ViewRow> {
            self.core
                .compose_query_view(
                    &self.who,
                    now_s(),
                    &QueryView {
                        query_id: q.id.clone(),
                        page_cursor_id: None,
                    },
                    q,
                )
                .unwrap()
                .rows
        }

        fn notifications(&self) -> Vec<IncomingEvent> {
            self.core
                .with_chat(&self.who, now_s(), None, None, |c| c.events(0).unwrap())
                .iter()
                .filter(|row| row.chat_id == self.a.chat_id && row.kind == "MessageSaved")
                .map(|row| chat_event_to_incoming(row, "archive-1", "acctA"))
                .collect()
        }
    }

    #[test]
    fn v4_j05_normal() {
        let mut sent = Sent::new();
        let b = sent.route_b();
        let revision = sent.save_on(&b, 3);
        sent.save_on(&sent.a.route_id, revision);
        let q = sent.query("a", &sent.a.chat_id);
        let events = sent.notifications();
        assert_eq!(events.len(), 3);
        sent.core
            .compose_ingest_events(&sent.who, now_s(), events)
            .unwrap();
        let before = sent.rows(&q);
        let late = sent.reply(&sent.run).unwrap();
        assert_eq!(sent.reply(&sent.run).unwrap(), late);
        let mut events = sent.notifications();
        assert_eq!(events.len(), 4);
        let mut stream = sent
            .core
            .compose_message_stream(&sent.who, now_s(), &q.id, 3)
            .unwrap();
        sent.core
            .compose_ingest_message(&sent.who, now_s(), &mut stream, 4, events.pop().unwrap())
            .unwrap();
        let rows = sent.rows(&q);
        assert_eq!(rows[..3], before);
        assert_eq!(rows[3].source_id, late);
        assert!(rows[3].provenance.contains(&format!("run:{}", sent.run.id)));
        for (row, route) in
            rows.iter()
                .zip([&sent.a.route_id, &b, &sent.a.route_id, &sent.a.route_id])
        {
            assert!(row.provenance.contains(&format!("route:{route}")));
        }
        let rebuilt = sent
            .core
            .compose_rebuild_view(&sent.who, now_s(), &RebuildView { query_id: q.id })
            .unwrap();
        assert_eq!(rebuilt.rows, rows);
        assert_eq!(sent.exec.send_calls, 1);
    }

    #[test]
    fn v4_j05_reject() {
        reject_other_source();
        let mut sent = Sent::new();
        let other = ready_chat(&mut sent.core, &sent.who, "other-env", "other");
        let mut wrong = sent.run.clone();
        wrong.message_id = Some(other.message_id);
        assert_eq!(
            sent.reply(&wrong).unwrap_err().code,
            handoff::api::code::TARGET_MISMATCH
        );
        assert_eq!(sent.notifications().len(), 1);
        let a = sent.query("a", &sent.a.chat_id);
        let b = sent.query("b", &other.chat_id);
        assert!(sent.rows(&b).is_empty());
        let mut stream = sent
            .core
            .compose_message_stream(&sent.who, now_s(), &b.id, 0)
            .unwrap();
        let late = sent.reply(&sent.run).unwrap();
        let events = sent.notifications();
        assert_eq!(
            sent.core
                .compose_ingest_message(&sent.who, now_s(), &mut stream, 1, events[1].clone()),
            Err(crate::events::Failure::Denied)
        );
        sent.core
            .compose_ingest_events(&sent.who, now_s(), events)
            .unwrap();
        assert_eq!(sent.rows(&a)[1].source_id, late);
        assert!(sent.rows(&b).is_empty());
        assert_eq!(
            sql_count(&sent.core.db, "SELECT count(*) FROM events_log"),
            2
        );

        sent.core
            .execution_revoke_read_grants_for_subject("srcA", "acctA", "profA")
            .unwrap();
        let mut rec = MockRecPort {
            supports: true,
            ..Default::default()
        };
        let result = sent.core.with_chat(
            &sent.who,
            now_s(),
            Some(&mut sent.exec),
            Some(&mut rec),
            |c| c.reconcile(&sent.who.chat_auth(), "original", "revoked"),
        );
        assert!(!result.unwrap().queried);
        assert_eq!(
            (
                rec.lookup_calls,
                rec.return_lookup_calls,
                sent.exec.send_calls
            ),
            (0, 0, 1)
        );
    }

    fn reject_other_source() {
        use handoff::api::events::{ReadViewChanges, SubscribeView};
        let sent = Sent::new();
        let core = &sent.core;
        let mut q = sent.query("original-source", &sent.a.chat_id);
        q.limit = 1;
        let page = |who, query: &ViewQuery, cursor| {
            core.compose_query_view(
                who,
                now_s(),
                &QueryView {
                    query_id: query.id.clone(),
                    page_cursor_id: cursor,
                },
                query,
            )
        };
        let start = page(&sent.who, &q, None)
            .unwrap()
            .page
            .change_cursor_id
            .unwrap();
        let mut old_stream = core
            .compose_message_stream(&sent.who, now_s(), &q.id, 0)
            .unwrap();
        let sub = core
            .compose_subscribe_view(
                &sent.who,
                now_s(),
                &SubscribeView {
                    query_id: q.id.clone(),
                    change_cursor_id: start.clone(),
                    request_id: uniq("src-a"),
                },
                &q,
            )
            .unwrap();
        let read = ReadViewChanges {
            subscription_id: sub.id,
            change_cursor_id: start,
        };
        sent.reply(&sent.run).unwrap();
        core.compose_ingest_events(&sent.who, now_s(), sent.notifications())
            .unwrap();
        let cached = core
            .compose_read_view_changes(&sent.who, now_s(), &read)
            .unwrap();
        assert_eq!(cached.rows.len(), 2);
        let cursor = page(&sent.who, &q, None)
            .unwrap()
            .page
            .page_cursor_id
            .unwrap();
        core.execution_revoke_read_grants_for_subject("srcA", "acctA", "profA")
            .unwrap();
        core.execution_register_read_grant(
            "only-b",
            "srcB",
            "acctA",
            "profA",
            &super::super::exp_iso(),
        )
        .unwrap();
        let mut b = sent.who.clone();
        b.source_id = "srcB".into();
        assert!(core.compose_read_view_changes(&b, now_s(), &read).is_err());
        assert!(page(&b, &q, Some(cursor)).is_err());
        assert!(page(&b, &q, None).unwrap().rows.is_empty());
        assert_eq!(
            core.compose_ingest_message(
                &b,
                now_s(),
                &mut old_stream,
                1,
                sent.notifications()[0].clone()
            ),
            Err(crate::events::Failure::Denied)
        );
        core.execution_register_read_grant(
            "new-a",
            "srcA",
            "acctA",
            "profA",
            &super::super::exp_iso(),
        )
        .unwrap();
        assert!(core
            .compose_read_view_changes(&sent.who, now_s(), &read)
            .is_err());
        assert_eq!(page(&sent.who, &q, None).unwrap().rows.len(), 1);
        q.id = "fresh-b".into();
        assert!(page(&b, &q, None).unwrap().rows.is_empty());
        assert!(core
            .compose_rebuild_view(&b, now_s(), &RebuildView { query_id: q.id })
            .is_err());
        assert_eq!(sent.exec.send_calls, 1);
    }
}
