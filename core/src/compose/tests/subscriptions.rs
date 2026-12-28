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

mod conversation {
    use super::super::{temp_db_path, uniq};
    use super::*;
    use crate::compose::{chat_event_to_incoming, SessionPrincipal};
    use crate::events::{Failure, ViewPageResult};
    use handoff::api::events::{CancelView, RebuildView, ViewRow};

    struct History {
        core: crate::Core,
        who: SessionPrincipal,
        query: ViewQuery,
    }

    impl History {
        fn new(core: crate::Core, limit: i64) -> Self {
            let who = full_session();
            let chat = core.with_chat(&who, now_s(), None, None, |c| {
                c.create_chat(
                    &who.chat_auth(),
                    &CreateChat {
                        request_id: uniq("create"),
                        title: "offline".into(),
                        source_chat_id: None,
                        expected_revision: None,
                        cutoff_message_id: None,
                        cutoff_revision: None,
                        reference_ids: vec![],
                    },
                )
                .unwrap()
                .chat
            });
            let mut query = view_query("history", &chat.id, who.scope(), "progress", "Chat");
            query.limit = limit;
            Self { core, who, query }
        }

        fn save(&self, n: u64) -> IncomingEvent {
            self.core
                .with_chat(&self.who, now_s() + n as i64, None, None, |c| {
                    let reply = crate::chat::RegisterInbound {
                        request_id: uniq("reply"),
                        chat_id: self.query.anchor_id.clone(),
                        source: "native".into(),
                        author_id: None,
                        source_run_id: None,
                        source_ref: Some(format!("ref-{n}")),
                        text: Some("private body".into()),
                        reference_ids: vec![],
                    };
                    let saved = c.register_inbound(&self.who.chat_auth(), &reply).unwrap();
                    assert_eq!(saved.message.sequence, n as i64);
                    let row = c.events(0).unwrap().pop().unwrap();
                    assert_eq!(row.message_id.as_ref(), Some(&saved.message.id));
                    chat_event_to_incoming(&row, "archive-1", self.who.account_id())
                })
        }

        fn publish(&self, n: u64) {
            let result = self
                .core
                .compose_ingest_events(&self.who, now_s(), vec![self.save(n)])
                .unwrap();
            assert!(matches!(result.as_slice(), [IngestOutcome::Applied { .. }]));
        }

        fn page(&self, page_cursor_id: Option<String>) -> Result<ViewPageResult, Failure> {
            self.core.compose_query_view(
                &self.who,
                now_s(),
                &QueryView {
                    query_id: self.query.id.clone(),
                    page_cursor_id,
                },
                &self.query,
            )
        }

        fn rebuild(&self) -> Result<ViewPageResult, Failure> {
            self.core.compose_rebuild_view(
                &self.who,
                now_s(),
                &RebuildView {
                    query_id: self.query.id.clone(),
                },
            )
        }

        fn pages(&self, mut page: ViewPageResult) -> (Vec<ViewRow>, String) {
            let mut rows = page.rows;
            while let Some(cursor) = page.page.page_cursor_id {
                page = self.page(Some(cursor)).unwrap();
                rows.extend(page.rows);
            }
            (rows, page.page.change_cursor_id.unwrap())
        }

        fn subscribe(&self, cursor: &str) -> ReadViewChanges {
            let sub = self
                .core
                .compose_subscribe_view(
                    &self.who,
                    now_s(),
                    &SubscribeView {
                        query_id: self.query.id.clone(),
                        change_cursor_id: cursor.into(),
                        request_id: uniq("open"),
                    },
                    &self.query,
                )
                .unwrap();
            ReadViewChanges {
                subscription_id: sub.id,
                change_cursor_id: cursor.into(),
            }
        }

        fn read(&self, sub: &ReadViewChanges) -> Result<crate::events::ChangeBatchResult, Failure> {
            self.core.compose_read_view_changes(&self.who, now_s(), sub)
        }

        fn cancel(&self, sub: &ReadViewChanges) {
            self.core
                .compose_cancel_view(
                    &self.who,
                    now_s(),
                    &CancelView {
                        subscription_id: sub.subscription_id.clone(),
                    },
                )
                .unwrap();
        }

        fn stream(&self, after: u64) -> crate::events::MessageStream {
            self.core
                .compose_message_stream(&self.who, now_s(), &self.query.id, after)
                .unwrap()
        }

        fn push(
            &self,
            stream: &mut crate::events::MessageStream,
            n: u64,
            event: &IncomingEvent,
        ) -> Result<Vec<IngestOutcome>, Failure> {
            self.core
                .compose_ingest_message(&self.who, now_s(), stream, n, event.clone())
        }

        fn grant(&self, id: &str) {
            self.core
                .execution_register_read_grant(id, "srcA", "acctA", "profA", &exp_iso())
                .unwrap();
        }
    }

    #[test]
    fn v4_j09_normal() {
        let path = temp_db_path("v4-pages");
        let mut h = History::new(crate::Core::open(&path).unwrap(), 2);
        for n in 1..=12 {
            h.publish(n);
        }
        let (before, cursor) = h.pages(h.page(None).unwrap());
        assert_eq!(before.len(), 12);
        let old = h.subscribe(&cursor);
        drop(h.core);
        h.core = crate::Core::open(&path).unwrap();

        let (rebuilt, next) = h.pages(h.rebuild().unwrap());
        assert_eq!(rebuilt, before);
        let ids: Vec<_> = (1..=12).map(|n| format!("msg-{n}")).collect();
        assert_eq!(
            rebuilt
                .iter()
                .map(|r| r.source_id.clone())
                .collect::<Vec<_>>(),
            ids
        );
        assert!(rebuilt
            .iter()
            .all(|r| r.provenance.contains(&"source:native".into())
                && !r.summary.contains("private body")));
        assert_eq!(h.read(&old), Err(Failure::Closed));
        let new = h.subscribe(&next);
        assert!(h.read(&new).unwrap().rows.is_empty());
        h.publish(13);
        assert_eq!(h.read(&new).unwrap().rows[0].source_id, "msg-13");
        assert_eq!(h.pages(h.page(None).unwrap()).0.len(), 13);
        drop(h);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn v4_j10_normal() {
        let h = History::new(open_core(), 2);
        h.grant("initial");
        let cursor = h.page(None).unwrap().page.change_cursor_id.unwrap();
        let old = h.subscribe(&cursor);
        h.publish(1);
        assert_eq!(h.read(&old).unwrap().rows.len(), 1);
        let mut stale = h.stream(1);
        let second = h.save(2);
        // 两次补读之间完成撤权、重授。两张许可的初始修订都是 1。
        h.core.execution_revoke_read_grant("initial").unwrap();
        h.grant("fresh");
        assert_eq!(h.read(&old), Err(Failure::Closed));
        let fresh = h.subscribe(&h.page(None).unwrap().page.change_cursor_id.unwrap());
        assert_eq!(h.push(&mut stale, 2, &second), Err(Failure::Denied));
        h.push(&mut h.stream(1), 2, &second).unwrap();
        assert_eq!(h.read(&fresh).unwrap().rows[0].source_id, "msg-2");
    }

    #[test]
    fn v4_j04_normal() {
        parallel_rebuild();
        let h = History::new(open_core(), 2);
        let mut sub = h.subscribe(&h.page(None).unwrap().page.change_cursor_id.unwrap());
        let mut stream = h.stream(0);
        let events = [h.save(1), h.save(2), h.save(3)];
        let mut rows = vec![];
        for (n, ids, gap) in [
            (1, vec!["msg-1"], None),
            (3, vec![], Some(2)),
            (2, vec!["msg-2", "msg-3"], None),
            (2, vec![], None),
        ] {
            let outcomes = h.push(&mut stream, n, &events[n as usize - 1]).unwrap();
            if n == 2 && ids.is_empty() {
                assert_eq!(outcomes, [IngestOutcome::Replayed]);
            }
            assert_eq!(stream.gap(), gap);
            let batch = h.read(&sub).unwrap();
            assert_eq!(h.read(&sub).unwrap(), batch);
            assert_eq!(batch.changes.len(), ids.len());
            assert_eq!(
                batch
                    .rows
                    .iter()
                    .map(|r| r.source_id.as_str())
                    .collect::<Vec<_>>(),
                ids
            );
            rows.extend(batch.rows);
            sub.change_cursor_id = batch.batch.next_cursor_id;
        }
        assert_eq!(sql_count(&h.core.db, "SELECT count(*) FROM events_log"), 3);
        assert_eq!(sql_count(&h.core.db, "SELECT count(*) FROM events_seen"), 3);
        let (snapshot, cursor) = h.pages(h.page(None).unwrap());
        assert_eq!(rows, snapshot);
        h.cancel(&sub);
        let new = h.subscribe(&cursor);
        h.cancel(&sub);
        assert_eq!(h.read(&sub), Err(Failure::Closed));
        assert!(h.read(&new).unwrap().rows.is_empty());
        h.push(&mut stream, 4, &h.save(4)).unwrap();
        assert_eq!(h.read(&new).unwrap().rows[0].source_id, "msg-4");
        rows.extend(h.read(&new).unwrap().rows);
        assert_eq!(rows, h.pages(h.rebuild().unwrap()).0);
    }

    // 另一个查询先看到已保存的 2、3，不能抢走原订阅尚未收到的增量。
    fn parallel_rebuild() {
        let mut h = History::new(open_core(), 2);
        let mut a = h.subscribe(&h.page(None).unwrap().page.change_cursor_id.unwrap());
        let mut stream = h.stream(0);
        let (one, two, three) = (h.save(1), h.save(2), h.save(3));
        h.push(&mut stream, 1, &one).unwrap();
        h.push(&mut stream, 3, &three).unwrap();
        assert_eq!(stream.gap(), Some(2));
        let initial = h.read(&a).unwrap();
        assert_eq!(initial.rows.len(), 1);
        a.change_cursor_id = initial.batch.next_cursor_id;

        h.query.id = "parallel".into();
        h.page(None).unwrap();
        let (snapshot, cursor) = h.pages(h.rebuild().unwrap());
        assert_eq!(snapshot.len(), 3);
        let b = h.subscribe(&cursor);
        assert!(h.read(&a).unwrap().changes.is_empty());
        h.push(&mut stream, 2, &two).unwrap();
        assert_eq!(stream.gap(), None);
        let repaired = h.read(&a).unwrap();
        assert_eq!(repaired.rows, snapshot[1..]);
        assert_eq!(h.read(&a).unwrap(), repaired);
        a.change_cursor_id = repaired.batch.next_cursor_id;
        assert!(h.read(&b).unwrap().changes.is_empty());
        assert_eq!(
            h.push(&mut stream, 2, &two).unwrap(),
            [IngestOutcome::Replayed]
        );
        assert!(h.read(&a).unwrap().changes.is_empty());
        h.push(&mut stream, 4, &h.save(4)).unwrap();
        let later = h.read(&b).unwrap();
        assert_eq!(later.rows.len(), 1);
        assert_eq!(later.rows[0].source_id, "msg-4");
        assert_eq!(h.read(&b).unwrap(), later);
        assert_eq!(h.read(&a).unwrap().rows, later.rows);
        assert_eq!(sql_count(&h.core.db, "SELECT count(*) FROM events_log"), 4);
        assert_eq!(sql_count(&h.core.db, "SELECT count(*) FROM events_seen"), 4);
    }

    #[test]
    fn v4_j04_reject() {
        let batch = History::new(open_core(), 5);
        let events = [batch.save(1), batch.save(2), batch.save(3)];
        batch
            .core
            .compose_ingest_events(
                &batch.who,
                now_s(),
                vec![events[0].clone(), events[2].clone()],
            )
            .unwrap();
        assert_eq!(batch.page(None).unwrap().rows[1].gaps, ["消息缺口：2"]);
        batch
            .core
            .compose_ingest_events(&batch.who, now_s(), vec![events[1].clone()])
            .unwrap();
        assert!(batch
            .page(None)
            .unwrap()
            .rows
            .iter()
            .all(|row| row.gaps.is_empty()));

        let h = History::new(open_core(), 5);
        let sub = h.subscribe(&h.page(None).unwrap().page.change_cursor_id.unwrap());
        let mut stream = h.stream(0);
        let first = h.save(1);
        let second = h.save(2);
        let third = h.save(3);
        h.push(&mut stream, 1, &first).unwrap();
        h.push(&mut stream, 3, &third).unwrap();
        assert_eq!(stream.gap(), Some(2));
        h.core
            .db
            .execute("DELETE FROM chat_messages WHERE sequence=2", [])
            .unwrap();
        assert!(matches!(h.rebuild(),Err(Failure::Unavailable(detail)) if detail.contains("缺口")));
        assert!(matches!(
            h.push(&mut stream, 2, &second),
            Err(Failure::Unavailable(detail)) if detail.contains("缺口")
        ));
        assert_eq!(h.read(&sub).unwrap().rows.len(), 1);
        assert_eq!(h.page(None).unwrap().page.row_ids, ["Message:msg-1"]);
        assert_eq!(sql_count(&h.core.db, "SELECT count(*) FROM events_seen"), 1);
        let mut stream = h.stream(1);
        assert!(
            matches!(h.push(&mut stream,67,&third),Err(Failure::Reset(detail)) if detail.contains("缺口") && detail.contains('2'))
        );
        assert_eq!(h.push(&mut stream, 2, &second), Err(Failure::Closed));
    }

    #[test]
    fn v4_j09_reject() {
        let h = History::new(open_core(), 1);
        h.publish(1);
        h.publish(2);
        let stale = h.page(None).unwrap().page.page_cursor_id.unwrap();
        let third = h.save(3);
        h.core
            .compose_ingest_events(&h.who, now_s(), vec![third.clone()])
            .unwrap();
        assert_eq!(
            h.core
                .compose_ingest_events(&h.who, now_s(), vec![third.clone()])
                .unwrap(),
            [IngestOutcome::Replayed]
        );
        let (current, _) = h.pages(h.rebuild().unwrap());
        assert_eq!(current.len(), 3);
        assert!(matches!(h.page(Some(stale)), Err(Failure::Reset(_))));
        let mut foreign = h.who.clone();
        foreign.account_id = "other".into();
        let mut q = h.query.clone();
        q.id = "other-query".into();
        assert!(matches!(
            h.core.compose_query_view(
                &foreign,
                now_s(),
                &QueryView {
                    query_id: q.id.clone(),
                    page_cursor_id: None
                },
                &q
            ),
            Err(Failure::Denied)
        ));
        let mut wrong = third;
        wrong.account = foreign.account_id.clone();
        assert!(h
            .core
            .compose_ingest_events(&foreign, now_s(), vec![wrong])
            .is_err());
        assert_eq!(sql_count(&h.core.db, "SELECT count(*) FROM events_log"), 3);
        assert_eq!(h.pages(h.page(None).unwrap()).0, current);
    }

    #[test]
    fn v4_j10_reject() {
        let h = History::new(open_core(), 1);
        h.grant("first");
        let start = h.page(None).unwrap().page.change_cursor_id.unwrap();
        let sub = h.subscribe(&start);
        let mut stream = h.stream(0);
        h.push(&mut stream, 1, &h.save(1)).unwrap();
        h.push(&mut stream, 2, &h.save(2)).unwrap();
        let late = h.save(3);
        h.push(&mut stream, 4, &h.save(4)).unwrap();
        assert_eq!(stream.gap(), Some(3));
        let page = h.page(None).unwrap().page.page_cursor_id.unwrap();
        let first = h.read(&sub).unwrap();
        assert_eq!(first.rows.len(), 1);
        assert_eq!(
            sql_count(&h.core.db, "SELECT count(*) FROM events_batches"),
            1
        );
        h.core.execution_revoke_read_grant("first").unwrap();
        assert_eq!(h.push(&mut stream, 3, &late), Err(Failure::Denied));
        assert_eq!(stream.gap(), None);
        assert_eq!(h.read(&sub), Err(Failure::Denied));
        let next = ReadViewChanges {
            change_cursor_id: first.batch.next_cursor_id,
            ..sub.clone()
        };
        assert_eq!(h.read(&next), Err(Failure::Denied));
        assert!(matches!(h.page(Some(page.clone())), Err(Failure::Denied)));
        assert!(matches!(h.rebuild(), Err(Failure::Denied)));
        use crate::events::{ProjectionReadRequest, RowsRead, SnapshotReadPort};
        let snapshots = crate::compose::EventsSnapshotsAdapter::for_core(&h.core, &h.who);
        assert!(matches!(
            snapshots.read_projection(&ProjectionReadRequest {
                reader: h.who.reader(),
                archive: "archive-1".into(),
                query: h.query.clone(),
                now: now_s()
            }),
            RowsRead::Unavailable(_)
        ));
        assert_eq!(
            h.core
                .compose_ingest_events(&h.who, now_s(), vec![late.clone()]),
            Err(Failure::Denied)
        );
        assert_eq!(sql_count(&h.core.db, "SELECT count(*) FROM events_log"), 2);
        assert_eq!(
            sql_count(&h.core.db, "SELECT count(*) FROM events_query_snapshots"),
            0
        );
        assert_eq!(
            sql_count(&h.core.db, "SELECT count(*) FROM dispatch_request"),
            0
        );
        h.grant("second");
        assert_eq!(h.read(&sub), Err(Failure::Closed));
        assert_eq!(h.push(&mut stream, 3, &late), Err(Failure::Closed));
        assert!(matches!(h.page(Some(page)), Err(Failure::Reset(_))));
        assert_eq!(h.pages(h.rebuild().unwrap()).0.len(), 4);
    }
}
