use super::full_session;
use super::now_s;
use super::open_core;
use super::read_chat_req;
use super::ready_chat;
use super::sql_count;
use super::MockExecPort;
use super::MockRecPort;
use crate::chat::SendRequest;
use crate::compose::SessionPrincipal;
use handoff::api::chat::ChangeChat;
use handoff::api::chat::CreateChat;
use handoff::api::code;

// ===========================================================================
// 5. Non-blocking fixes from independent reviews (#66/#67/#69/#70/#72/#68).
// ===========================================================================

#[test]
fn chat_r1_dispose_before_replay_r2_cross_principal_reconcile_r3_conflict_dedup() {
    let mut core = open_core();
    let session = full_session();

    // R1: delete then replay with same requestId succeeds with dispose, fails after dispose revoked.
    let chat_id = core.with_chat(&session, now_s(), None, None, |c| {
        c.create_chat(
            &session.chat_auth(),
            &CreateChat {
                request_id: "r1-c1".into(),
                title: "待删".into(),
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
    let impact_id = core.with_chat(&session, now_s(), None, None, |c| {
        match c
            .read_chat(&session.chat_auth(), &read_chat_req("impact", &chat_id))
            .unwrap()
        {
            crate::chat::ReadChatResult::Impact(di) => di.impact_id,
            other => panic!("impact expected: {other:?}"),
        }
    });
    let cur_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM chat_chats WHERE id=?1",
            [&chat_id],
            |r| r.get(0),
        )
        .unwrap();
    let del_req = ChangeChat {
        request_id: "r1-del-req".into(),
        chat_id: chat_id.clone(),
        expected_revision: cur_rev,
        change: "delete".into(),
        impact_id: Some(impact_id),
    };
    let deleted = core.with_chat(&session, now_s(), None, None, |c| {
        c.change_chat(&session.chat_auth(), &del_req)
    });
    assert!(deleted.is_ok(), "delete should succeed: {deleted:?}");
    // Same requestId same req replay with full auth -> cached success.
    let replay_full = core.with_chat(&session, now_s(), None, None, |c| {
        c.change_chat(&session.chat_auth(), &del_req)
    });
    assert_eq!(
        replay_full.unwrap().delete_receipt,
        deleted.unwrap().delete_receipt
    );
    // Same requestId replay after revoke dispose -> not_permitted, not cached result.
    let no_dispose = session.clone().without_permission("dispose");
    let replay_revoked = core
        .with_chat(&no_dispose, now_s(), None, None, |c| {
            c.change_chat(&no_dispose.chat_auth(), &del_req)
        })
        .unwrap_err();
    assert_eq!(replay_revoked.code, code::NOT_PERMITTED);

    // R2: attempt by session A; session B reconcile must fail before Q registration and external lookup.
    let rc = ready_chat(&mut core, &session, "H-R2", "r2");
    let mut ep = MockExecPort::default();
    let _ = core.with_chat(&session, now_s(), Some(&mut ep), None, |c| {
        c.send_message(
            &session.chat_auth(),
            &SendRequest {
                request_id: "r2-attempt".into(),
                chat_id: rc.chat_id.clone(),
                message_id: rc.message_id.clone(),
                thread: rc.thread.clone(),
            },
        )
        .unwrap()
    });
    let other_session = SessionPrincipal::for_user(
        "user-2",
        "srcA",
        "acctB",
        "profA",
        "archive-1",
        "scope-other",
        &["read", "external_read"],
    );
    let mut recp = MockRecPort {
        supports: true,
        kind: "succeeded".into(),
        ..Default::default()
    };
    let qid = "foreign-query-Q";
    let r2_err = core.with_chat(&other_session, now_s(), None, Some(&mut recp), |c| {
        c.reconcile(&other_session.chat_auth(), "r2-attempt", qid)
            .unwrap_err()
    });
    assert_eq!(r2_err.code, code::REQUEST_MISMATCH);
    assert_eq!(recp.lookup_calls, 0);
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM chat_queries WHERE query_id='foreign-query-Q'"
        ),
        0
    );
    // Owner reconcile works normally (read grant from setup live).
    let mut recp2 = MockRecPort {
        supports: true,
        kind: "succeeded".into(),
        ..Default::default()
    };
    let owner_rec = core.with_chat(&session, now_s(), None, Some(&mut recp2), |c| {
        c.reconcile(&session.chat_auth(), "r2-attempt", "owner-query-Q1")
            .unwrap()
    });
    assert_eq!(owner_rec.state, crate::chat::AttemptState::Succeeded);
    assert_eq!(recp2.lookup_calls, 1);

    // R3: conflicting inbound same requestId retry leaves one trace row.
    let inbound_chat = core.with_chat(&session, now_s(), None, None, |c| {
        c.create_chat(
            &session.chat_auth(),
            &CreateChat {
                request_id: "r3-chat".into(),
                title: "入站".into(),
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
    let base_in = crate::chat::RegisterInbound {
        request_id: "rin-1".into(),
        chat_id: inbound_chat.clone(),
        source: "bot".into(),
        author_id: Some("b1".into()),
        source_run_id: None,
        source_ref: Some("src-ref-r3".into()),
        text: Some("原始".into()),
        reference_ids: vec![],
    };
    assert!(core
        .with_chat(&session, now_s(), None, None, |c| c
            .register_inbound(&session.chat_auth(), &base_in))
        .is_ok());
    let mut conf = base_in.clone();
    conf.request_id = "rin-conflict-req".into();
    conf.text = Some("不同内容".into());
    for _ in 0..3 {
        let e = core
            .with_chat(&session, now_s(), None, None, |c| {
                c.register_inbound(&session.chat_auth(), &conf)
            })
            .unwrap_err();
        assert_eq!(e.code, code::TARGET_MISMATCH);
    }
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM chat_inbound_conflicts WHERE request_id='rin-conflict-req'"
        ),
        1,
        "same requestId conflict retry must not duplicate trace rows"
    );
}

use super::chat_flow::{draft, ledger, submit, Capture};
use super::{now_iso, temp_db_path};
use crate::chat::{AttemptState, ReadChatResult, SendVerdict};
use crate::dispatch::RunContext;
use handoff::api::execution::{ReadRun, RevokeExecutionGrant};
use handoff::api::harness::ReadHarness;
use std::sync::{Arc, Barrier};

struct FileDb(std::path::PathBuf);
impl FileDb {
    fn new() -> Self {
        let dir = temp_db_path("v3");
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn open(&self) -> crate::Core {
        crate::Core::open(&self.0.join("chat.sqlite")).unwrap()
    }
}
impl Drop for FileDb {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn unknown() -> SendVerdict {
    SendVerdict::Attempt(AttemptState::Unknown)
}

#[test]
fn v3_j03_normal() {
    let file = FileDb::new();
    let mut core = file.open();
    let s = full_session();
    let mut initial = Capture::default();
    let turn = draft(&mut core, &s, "A", &mut initial);
    let grant = turn.approve(&core, &s);
    let req = &turn.request;
    assert_eq!(initial.counts(), [0; 4]);
    let start = Arc::new(Barrier::new(2));
    let clicks = std::thread::scope(|scope| {
        let handles = [file.open(), file.open()].map(|db| {
            let barrier = start.clone();
            scope.spawn(move || {
                let mut port = Capture::default();
                barrier.wait();
                let result = submit(&db, &full_session(), &mut port, req);
                (result, port.counts())
            })
        });
        handles.map(|h| h.join().unwrap())
    });
    let mut total = [0; 4];
    for (verdict, calls) in clicks {
        match verdict {
            Ok(v) => assert_eq!(v, unknown()),
            // An older Chat can lose the writer race before its dedup read.
            Err(e) => assert!(matches!(
                e.code.as_str(),
                code::WRITE_LOCK_HELD | code::AUTHORIZATION_SPENT
            )),
        }
        for (n, add) in total.iter_mut().zip(calls) {
            *n += add;
        }
    }
    assert_eq!(total, [1; 4]);
    assert_eq!(ledger(&core), [1; 4]);
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM chat_attempts WHERE writer=1"
        ),
        1
    );
    let read = ReadRun {
        request_id: Some(format!("{}:submit", req.request_id)),
        run_id: None,
        message_id: None,
    };
    let caller = s.dispatch_caller(s.source_id());
    let runs = core.execution_read_run(&caller, &read).unwrap().runs;
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(run.grant_id, grant);
    assert!(run.session_id.is_none());
    // A new route does not imply a native Session. Supply independent
    // synthetic evidence through the trusted binding endpoints.
    let intent = core
        .harness_register_intent(
            &req.chat_id,
            "A",
            "new",
            None,
            None,
            &turn.route.scope_id,
            Some(&run.id),
        )
        .unwrap();
    assert!(core
        .harness_bind_session(&intent, "thread", "wrong-run", true)
        .is_err());
    let session = core
        .harness_bind_session(&intent, "thread", &run.id, true)
        .unwrap();
    core.execution_bind_run_context(
        &run.id,
        &RunContext {
            session_id: Some(session.id.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    drop(core);
    let core = file.open();
    let mut replay = Capture::default();
    assert_eq!(submit(&core, &s, &mut replay, req).unwrap(), unknown());
    let reopened = core.execution_read_run(&caller, &read).unwrap().runs;
    assert_eq!(reopened.len(), 1);
    let old = &reopened[0];
    assert_eq!(old.id, run.id);
    assert_eq!(old.chat_id.as_ref(), Some(&req.chat_id));
    assert_eq!(old.message_id.as_ref(), Some(&req.message_id));
    assert_eq!(old.session_id.as_ref(), Some(&session.id));
    let view = core
        .harness_read(
            &now_iso(),
            &ReadHarness {
                chat_id: old.chat_id.clone().unwrap(),
                harness_id: old.harness_id.clone(),
                session_id: old.session_id.clone(),
            },
        )
        .unwrap();
    assert_eq!(view.sessions, [session]);
    core.with_chat(&s, now_s(), Some(&mut replay), None, |c| {
        let original = c.attempt(&req.request_id).unwrap().unwrap();
        assert_eq!(original.route_id, turn.route.id);
        assert!(original.writer);
        let ReadChatResult::Detail(detail) = c
            .read_chat(
                &s.chat_auth(),
                &handoff::api::chat::ReadChat {
                    message_id: old.message_id.clone(),
                    ..read_chat_req("detail", &req.chat_id)
                },
            )
            .unwrap()
        else {
            panic!("missing message")
        };
        assert_eq!(detail.attempts, [original]);
        assert_eq!(detail.message.text.as_deref(), Some("核对第一行"));
    });
    let mut other = req.clone();
    other.thread = "another".into();
    assert_eq!(
        submit(&core, &s, &mut replay, &other).unwrap_err().code,
        code::REQUEST_MISMATCH
    );
    assert_eq!(replay.counts(), [0; 4]);
    assert_eq!(ledger(&core), [1; 4]);
}

#[test]
fn v3_j03_reject() {
    for table in [
        "chat_requests",
        "dispatch_run",
        "compose_attempt_link",
        "dispatch_request",
    ] {
        let mut core = open_core();
        let s = full_session();
        let mut port = Capture::default();
        let t = draft(&mut core, &s, "A", &mut port);
        t.approve(&core, &s);
        core.execution_set_scope_limit(&t.scope.id, 1).unwrap();
        let before = core.execution_events().unwrap();
        core.db
            .execute_batch(&format!(
                "CREATE TEMP TRIGGER fault BEFORE INSERT ON {table}
            BEGIN SELECT RAISE(ABORT,'v3 registration fault'); END;"
            ))
            .unwrap();
        let result = submit(&core, &s, &mut port, &t.request);
        assert!(
            !matches!(result, Ok(SendVerdict::Attempt(AttemptState::Unknown))),
            "{table}"
        );
        assert_eq!(ledger(&core), [0; 4], "{table}");
        assert_eq!(port.counts(), [0; 4]);
        assert_eq!(core.execution_events().unwrap(), before);
        assert_eq!(
            sql_count(&core.db, "SELECT remaining FROM dispatch_scope_limit"),
            1
        );
        assert_eq!(
            sql_count(&core.db, "SELECT count(*) FROM compose_key_reservation"),
            0
        );
        assert_eq!(
            sql_count(
                &core.db,
                "SELECT count(*) FROM chat_attempts WHERE writer=1"
            ),
            0
        );
        // When Chat supplies the new attempt in its own transaction, an
        // aborted registration is an error and the original ID is reusable.
        // The pre-V2 adapter instead persists a local not_sent receipt.
        if result.is_err() {
            assert_eq!(sql_count(&core.db, "SELECT count(*) FROM chat_attempts"), 0);
            assert_eq!(
                sql_count(
                    &core.db,
                    "SELECT count(*) FROM chat_requests WHERE action='SendMessage'"
                ),
                0
            );
        } else {
            assert_ne!(table, "chat_requests");
            assert_eq!(result, Ok(SendVerdict::Attempt(AttemptState::NotSent)));
            assert_eq!(
                sql_count(
                    &core.db,
                    "SELECT count(*) FROM chat_attempts WHERE state='not_sent'"
                ),
                1
            );
        }
        core.db.execute_batch("DROP TRIGGER fault").unwrap();
        let retry = SendRequest {
            request_id: if result.is_err() {
                t.request.request_id.clone()
            } else {
                "explicit-retry".into()
            },
            ..t.request.clone()
        };
        assert_eq!(submit(&core, &s, &mut port, &retry).unwrap(), unknown());
        assert_eq!(ledger(&core), [1; 4]);
        assert_eq!(port.counts(), [1; 4]);
    }
}

#[test]
fn v3_j10_normal() {
    let mut core = open_core();
    let s = full_session();
    let mut port = Capture::default();
    let t = draft(&mut core, &s, "A", &mut port);
    t.approve(&core, &s);
    assert_eq!(submit(&core, &s, &mut port, &t.request).unwrap(), unknown());
    let query = ReadRun {
        request_id: Some(format!("{}:submit", t.request.request_id)),
        run_id: None,
        message_id: None,
    };
    let caller = s.dispatch_caller(s.source_id());
    assert_eq!(
        core.execution_read_run(&caller, &query).unwrap().runs.len(),
        1
    );
    let mut other = caller.clone();
    other.profile_id = "other".into();
    assert!(core
        .execution_read_run(&other, &query)
        .unwrap()
        .runs
        .is_empty());
    let mut rec = MockRecPort {
        supports: true,
        kind: "accepted".into(),
        ..Default::default()
    };
    core.with_chat(&s, now_s(), Some(&mut port), Some(&mut rec), |c| {
        let result = c
            .reconcile(&s.chat_auth(), &t.request.request_id, "query")
            .unwrap();
        assert!(result.queried);
        assert_eq!(result.state, AttemptState::Accepted);
        assert!(
            !c.reconcile(&s.chat_auth(), &t.request.request_id, "query")
                .unwrap()
                .queried
        );
    });
    assert_eq!(rec.lookup_calls, 1);
    assert_eq!(port.counts(), [1; 4]);
    assert_eq!(ledger(&core), [1; 4]);
}

#[test]
fn v3_j10_reject() {
    withdraw_during_lookup();
    let file = FileDb::new();
    let mut core = file.open();
    let s = full_session();
    let mut port = Capture::default();
    let t = draft(&mut core, &s, "A", &mut port);
    let grant = t.approve(&core, &s);
    for denied in [
        s.clone().without_permission("read"),
        s.clone().without_permission("execute"),
        s.clone().without_permission("disclose"),
        s.clone().with_grant_expiry(1, now_s()),
    ] {
        assert!(submit(&core, &denied, &mut port, &t.request).is_err());
    }
    assert_eq!(port.counts(), [0; 4]);
    assert_eq!(ledger(&core), [0; 4]);
    let second = file.open();
    port.on_start = Some(Box::new(move || {
        second
            .execution_revoke_read_grants_for_subject("srcA", "acctA", "profA")
            .unwrap();
    }));
    assert_eq!(submit(&core, &s, &mut port, &t.request).unwrap(), unknown());
    assert_eq!(port.counts(), [1, 1, 0, 1]);
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM dispatch_run WHERE state='unknown' AND writer_held=1"
        ),
        1
    );
    let mut rec = MockRecPort {
        supports: true,
        kind: "succeeded".into(),
        ..Default::default()
    };
    let mut retry = Capture::default();
    core.with_chat(&s, now_s(), Some(&mut retry), Some(&mut rec), |c| {
        let result = c
            .reconcile(&s.chat_auth(), &t.request.request_id, "withdrawn")
            .unwrap();
        assert!(!result.queried);
        assert_eq!(result.state, AttemptState::Unknown);
    });
    assert_eq!(rec.lookup_calls, 0);
    assert_eq!(
        submit(&core, &s, &mut retry, &t.request).unwrap(),
        unknown()
    );
    assert_eq!(retry.counts(), [0; 4]);
    assert_eq!(ledger(&core), [1; 4]);

    let mut fresh = open_core();
    let t = draft(&mut fresh, &s, "A", &mut retry);
    let other = t.approve(&fresh, &s);
    fresh
        .execution_revoke_grant(
            &s.dispatch_caller(s.source_id()),
            &now_iso(),
            &RevokeExecutionGrant {
                grant_id: other,
                request_id: "withdraw".into(),
                expected_revision: 1,
            },
        )
        .unwrap();
    assert_eq!(
        submit(&fresh, &s, &mut retry, &t.request).unwrap_err().code,
        code::AUTHORIZATION_WITHDRAWN
    );
    assert_eq!(retry.counts(), [0; 4]);
    assert_eq!(ledger(&fresh), [0; 4]);
    assert_eq!(grant, port.acquired[0].grant_id);
}

struct WithdrawDuringRead {
    peer: crate::Core,
    probe: MockRecPort,
}
impl crate::dispatch::ReconcilePort for WithdrawDuringRead {
    fn supports_reconcile(&self, _: &crate::dispatch::ReconcileRequest) -> bool {
        true
    }
    fn lookup(
        &mut self,
        q: &crate::dispatch::ReconcileRequest,
    ) -> Option<crate::dispatch::ReceiptObservation> {
        self.peer
            .execution_revoke_read_grants_for_subject(&q.source_id, &q.account_id, &q.profile_id)
            .unwrap();
        self.probe.lookup(q)
    }
    fn supports_return(&self, _: &crate::dispatch::ReturnReconcileRequest) -> bool {
        false
    }
    fn lookup_return(
        &mut self,
        _: &crate::dispatch::ReturnReconcileRequest,
    ) -> Option<crate::dispatch::ReturnProof> {
        panic!("unexpected tool")
    }
}

fn withdraw_during_lookup() {
    let db = FileDb::new();
    let mut core = db.open();
    let s = full_session();
    let mut port = Capture::default();
    let t = draft(&mut core, &s, "A", &mut port);
    t.approve(&core, &s);
    assert_eq!(submit(&core, &s, &mut port, &t.request).unwrap(), unknown());
    let mut read = WithdrawDuringRead {
        peer: db.open(),
        probe: MockRecPort::default(),
    };
    core.with_chat(&s, now_s(), Some(&mut port), Some(&mut read), |c| {
        let first = c
            .reconcile(&s.chat_auth(), &t.request.request_id, "in-flight")
            .unwrap();
        assert!(first.queried);
        assert_eq!(first.state, AttemptState::Unknown);
        let second = c
            .reconcile(&s.chat_auth(), &t.request.request_id, "after")
            .unwrap();
        assert!(!second.queried);
        assert_eq!(second.state, AttemptState::Unknown);
        assert!(c.attempt(&t.request.request_id).unwrap().unwrap().writer);
    });
    assert_eq!(read.probe.lookup_calls, 1);
    assert_eq!(port.counts(), [1; 4]);
    assert_eq!(sql_count(&core.db, "SELECT count(*) FROM chat_receipts"), 0);
    assert_eq!(ledger(&core), [1; 4]);
}

// A model-specific offline catalog for ordinary sends. The shared legacy
// MockHarnessPort only advertises browsing and opening new sessions.
use crate::harness::{
    CatalogPage, CatalogRequest, ClientObservation, HarnessPort, InspectRequest, ModelObservation,
    NativeObservation, ReadGrantInput, ScopeFacts, SubscribeRequest,
};
use handoff::api::harness::{
    Harness, PreviewSessionRoute, RefreshHarnessCapabilities, SessionRoute,
};
use std::path::Path;

struct ModelCatalog(super::MockHarnessPort);
impl HarnessPort for ModelCatalog {
    fn read_catalog(&mut self, req: &CatalogRequest) -> Option<CatalogPage> {
        let mut page = self.0.read_catalog(req)?;
        page.actions.push("send".into());
        Some(page)
    }
    fn inspect(&mut self, _: &InspectRequest) -> Option<NativeObservation> {
        panic!("inspect")
    }
    fn subscribe(&mut self, _: &SubscribeRequest) -> Option<String> {
        panic!("subscribe")
    }
    fn unsubscribe(&mut self, _: &str) {
        panic!("unsubscribe")
    }
}

fn register_environment(
    core: &mut crate::Core,
    s: &SessionPrincipal,
    chat: &str,
    env: &str,
) -> crate::harness::ScopeSnapshot {
    core.harness_register(
        &Harness {
            id: env.into(),
            revision: 1,
            display_name: env.into(),
            source_id: s.source_id().into(),
            account_id: s.account_id().into(),
            profile_id: s.profile_id().into(),
            client_version: "1".into(),
            protocol_version: "1".into(),
        },
        None,
    )
    .unwrap();
    let choice = core
        .harness_select_scope(
            chat,
            env,
            None,
            ScopeFacts {
                online: true,
                compatible: true,
                bounded: true,
                can_create_independent: true,
                disclose_ok: true,
                host_id: "host".into(),
                root_id: "root".into(),
                directory_id: "directory".into(),
                ..Default::default()
            },
        )
        .unwrap();
    core.harness_register_read_grant(&ReadGrantInput {
        id: format!("rg-{env}"),
        source_id: s.source_id().into(),
        account_id: s.account_id().into(),
        profile_id: s.profile_id().into(),
        expires_at: super::exp_iso(),
    })
    .unwrap();
    choice
}

pub(super) fn model_route(
    core: &mut crate::Core,
    s: &SessionPrincipal,
    chat: &str,
    env: &str,
) -> SessionRoute {
    let now = now_iso();
    let end = super::exp_iso();
    let choice = register_environment(core, s, chat, env);
    let caps = core
        .harness_refresh_capabilities(
            &mut ModelCatalog(Default::default()),
            &now,
            &RefreshHarnessCapabilities {
                request_id: format!("refresh-{env}"),
                harness_id: env.into(),
                scope_id: choice.scope_id.clone(),
                selection: choice.selection,
            },
        )
        .unwrap()
        .capabilities;
    let path = Path::new("/fixture/bin/client");
    let discover = |actions: &[&str]| {
        let client = ClientObservation {
            source_id: s.source_id(),
            executable: Some(path),
            account_id: Some(s.account_id()),
            profile_id: s.profile_id(),
            client_version: "1",
            protocol_version: "1",
            generation: 1,
            online: true,
            verified_at: &now,
            expires_at: &end,
            model: Some(ModelObservation {
                capabilities_id: &caps.id,
                revision: caps.revision,
                model_id: "m7",
                actions,
            }),
        };
        core.harness_discover(&now, &choice, &[(s.source_id(), path)], &client, None)
            .unwrap()
    };
    // A catalog that mentions send does not grant it to every model.
    assert_eq!(discover(&["new"]).actions, ["new"]);
    let verified = discover(&["new", "send"]);
    assert!(verified.actions.iter().any(|a| a == "new"));
    assert!(verified.actions.iter().any(|a| a == "send"));
    let route = core
        .harness_preview_route(
            &now,
            &PreviewSessionRoute {
                chat_id: chat.into(),
                harness_id: env.into(),
                selection: choice.selection,
                mode: "new".into(),
                scope_id: choice.scope_id,
                model_id: verified.model_id,
                session_id: None,
                source_session_id: None,
                cutoff_id: None,
                material_ids: vec![],
            },
        )
        .unwrap()
        .route
        .unwrap();
    assert_eq!(
        Some(&route.capabilities_id),
        verified.capabilities_id.as_ref()
    );
    route
}
