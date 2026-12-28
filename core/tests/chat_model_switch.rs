//! #213 · 从真实 Core 选择和保存，到 Dispatch 的合成出站端口。
use handoff::api::chat::{
    Chat, CreateChat, Message, ReadChat, SaveCheckpoint, SaveMessage, SelectChatTarget,
};
use handoff::api::execution::{DecideExecutionGrant, ExecutionScope, RequestExecutionApproval};
use handoff::api::harness::{
    Harness, PreviewSessionRoute, RefreshHarnessCapabilities, SessionRoute,
};
use records::chat::{
    AttemptState, CatalogObservation, IncomingReceipt, ReadChatResult, ReceiptKind, ReceiptVerdict,
    SendRequest, SendVerdict,
};
use records::compose::SessionPrincipal;
use records::dispatch::{
    AcquireRequest, AnswerAck, ApprovalAnswerRequest, ExecutionPort, Lease, ReceiptObservation,
    ReturnAck, SendAck, SendRequest as Outbound, StartAck, StartRequest, StopAck, StopRequest,
    ToolReturnRequest,
};
use records::harness::{
    CatalogPage, CatalogRequest, HarnessPort, InspectRequest, NativeObservation, ReadGrantInput,
    ScopeFacts, ScopeSnapshot, SubscribeRequest,
};
use records::Core;
use std::path::PathBuf;

struct Database(PathBuf);
impl Database {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("work-v2-{name}-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn open(&self) -> Core {
        Core::open(&self.0.join("chat.sqlite")).unwrap()
    }
}
impl Drop for Database {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

const NOW: &str = "2026-12-25T00:00:00Z";
const EXP: &str = "2026-12-26T00:00:00Z";
fn session() -> SessionPrincipal {
    let r = handoff::sample().request;
    SessionPrincipal::for_user(
        "v2",
        &r.source,
        &r.account,
        &r.profile,
        "archive",
        "local",
        &[
            "read",
            "write",
            "execute",
            "approve",
            "external_read",
            "disclose",
        ],
    )
}

const CLOCK: i64 = 1_798_156_800;

fn models() -> Vec<String> {
    vec!["A".into(), "B".into()]
}
struct Catalog;
impl HarnessPort for Catalog {
    fn read_catalog(&mut self, request: &CatalogRequest) -> Option<CatalogPage> {
        Some(CatalogPage {
            scope_key: request.scope_key.clone(),
            generation: request.generation,
            revision: 1,
            complete: true,
            missing: None,
            model_ids: models(),
            actions: vec!["new".into()],
            evidence_id: "catalog".into(),
            observed_at: NOW.into(),
            expires_at: EXP.into(),
        })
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

fn setup(core: &mut Core) -> (Chat, ScopeSnapshot) {
    let s = session();
    let auth = s.chat_auth();
    let chat = core.with_chat(&s, CLOCK, None, None, |c| {
        c.create_chat(
            &auth,
            &CreateChat {
                request_id: "new".into(),
                title: "local".into(),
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
    let harness = Harness {
        id: "fixture".into(),
        revision: 1,
        display_name: "fixture".into(),
        source_id: s.source_id().into(),
        account_id: s.account_id().into(),
        profile_id: s.profile_id().into(),
        client_version: "1".into(),
        protocol_version: "1".into(),
    };
    core.harness_register(&harness, None).unwrap();
    let scope = core
        .harness_select_scope(
            &chat.id,
            &harness.id,
            None,
            ScopeFacts {
                online: true,
                compatible: true,
                bounded: true,
                can_create_independent: true,
                inspect_side_effect_free: true,
                subscribe_side_effect_free: true,
                disclose_ok: true,
                source_read_ok: true,
                fork_independent_ok: true,
                host_id: "host".into(),
                root_id: "root".into(),
                directory_id: "dir".into(),
            },
        )
        .unwrap();
    core.harness_register_read_grant(&ReadGrantInput {
        id: "read".into(),
        source_id: harness.source_id,
        account_id: harness.account_id,
        profile_id: harness.profile_id,
        expires_at: EXP.into(),
    })
    .unwrap();
    core.harness_refresh_capabilities(
        &mut Catalog,
        NOW,
        &RefreshHarnessCapabilities {
            request_id: "catalog".into(),
            harness_id: harness.id.clone(),
            scope_id: scope.scope_id.clone(),
            selection: scope.selection,
        },
    )
    .unwrap();
    (chat, scope)
}

fn read(chat: &str, view: &str) -> ReadChat {
    ReadChat {
        view: view.into(),
        chat_id: Some(chat.into()),
        message_id: None,
        checkpoint_id: None,
        cursor_id: None,
        limit: None,
        route_id: None,
        options_id: None,
        bot_id: None,
        bot_config_version: None,
        location_id: None,
    }
}

struct Turn {
    route: SessionRoute,
    message: Message,
    revision: i64,
    selection: i64,
}

fn choose(core: &mut Core, scope: &ScopeSnapshot, rev: i64, model: &str) -> Turn {
    let s = session();
    let auth = s.chat_auth();
    let route = core
        .harness_preview_route(
            NOW,
            &PreviewSessionRoute {
                chat_id: scope.chat_id.clone(),
                harness_id: scope.harness_id.clone(),
                selection: scope.selection,
                mode: "new".into(),
                scope_id: scope.scope_id.clone(),
                model_id: Some(model.into()),
                session_id: None,
                source_session_id: None,
                cutoff_id: None,
                material_ids: vec![],
            },
        )
        .unwrap()
        .route
        .unwrap();
    core.with_chat(&s, CLOCK, None, None, |c| {
        let ReadChatResult::Targets(page) = c
            .read_chat(
                &auth,
                &ReadChat {
                    route_id: Some(route.id.clone()),
                    ..read(&route.chat_id, "targets")
                },
            )
            .unwrap()
        else {
            panic!("target")
        };
        let req = SelectChatTarget {
            request_id: format!("choose-{rev}"),
            chat_id: route.chat_id.clone(),
            expected_revision: rev,
            target_id: Some(page.target.unwrap().id),
            location_id: None,
        };
        let chosen = if rev == 1 {
            c.select_chat_target(&auth, &req).unwrap()
        } else {
            let result = c.switch_model(&auth, &req).unwrap();
            assert_eq!(c.switch_model(&auth, &req).unwrap(), result);
            result
        };
        assert_eq!(chosen.missing, ["catalog"]);
        let obs = CatalogObservation {
            chat_id: route.chat_id.clone(),
            route_id: route.id.clone(),
            selection: chosen.selection,
            generation: 1,
            revision: 1,
            expires_at: CLOCK + 60,
            complete: true,
            model_ids: models(),
        };
        assert!(c.observe_catalog(&auth, &obs).unwrap());
        let saved = c
            .save_message(
                &auth,
                &SaveMessage {
                    request_id: format!("save-{rev}"),
                    chat_id: route.chat_id.clone(),
                    expected_revision: chosen.chat.revision,
                    text: format!("turn-{rev}"),
                    target_id: None,
                    draft_revision: None,
                    reference_ids: vec![],
                },
            )
            .unwrap();
        assert_eq!(saved.message.route_id.as_ref(), Some(&route.id));
        Turn {
            route,
            message: saved.message,
            revision: saved.chat_revision,
            selection: chosen.selection,
        }
    })
}

fn approve(core: &Core, turn: &Turn) {
    let s = session();
    let caller = s.dispatch_caller(s.source_id());
    let msg = &turn.message;
    let scope = format!("scope-{}", msg.id);
    let version = msg.revision.to_string();
    core.execution_set_target_version(&msg.id, &version)
        .unwrap();
    core.execution_freeze_scope(
        &caller,
        &ExecutionScope {
            id: scope.clone(),
            revision: 1,
            actor_id: caller.actor_id.clone(),
            origin_id: msg.chat_id.clone(),
            action: "chat.send".into(),
            account_id: caller.account_id.clone(),
            profile_id: s.profile_id().into(),
            target_id: msg.id.clone(),
            target_version: version,
            content_ref: format!("{}@{}", msg.id, msg.revision),
            route_ref: turn.route.id.clone(),
            capability_revision: 1,
            limits_ref: "limit".into(),
            expires_at: EXP.into(),
        },
        1,
    )
    .unwrap();
    core.execution_request_approval(
        &caller,
        NOW,
        &RequestExecutionApproval {
            request_id: format!("{scope}-approve"),
            expected_revision: 1,
            scope_id: scope.clone(),
        },
    )
    .unwrap();
    let grant = core
        .execution_decide_grant(
            &caller,
            NOW,
            &DecideExecutionGrant {
                request_id: format!("{scope}-decide"),
                expected_revision: 1,
                scope_id: scope.clone(),
                decision: "allow".into(),
            },
        )
        .unwrap()
        .grant
        .unwrap()
        .id;
    core.compose_bind_chat_grant(
        &s,
        &grant,
        &turn.route.harness_id,
        turn.route.model_id.as_deref(),
        1,
    )
    .unwrap();
}

#[derive(Default)]
struct Wire {
    acquired: Vec<AcquireRequest>,
    starts: usize,
    outbound: Vec<Outbound>,
    releases: usize,
}
impl ExecutionPort for Wire {
    fn acquire(&mut self, r: &AcquireRequest) -> Option<Lease> {
        self.acquired.push(r.clone());
        Some(Lease {
            id: format!("lease-{}", r.run_id),
            source_id: r.source_id.clone(),
            account_id: r.account_id.clone(),
            profile_id: r.profile_id.clone(),
            route_id: r.route_ref.clone(),
            generation: r.generation,
        })
    }
    fn start(&mut self, _: &Lease, _: &StartRequest) -> StartAck {
        self.starts += 1;
        StartAck::Started
    }
    fn send(&mut self, lease: &Lease, req: &Outbound) -> SendAck {
        assert_eq!(lease.route_id, req.route_ref);
        self.outbound.push(req.clone());
        SendAck::Unknown
    }
    fn release(&mut self, _: &Lease) {
        self.releases += 1;
    }
    fn answer_approval(&mut self, _: &ApprovalAnswerRequest) -> AnswerAck {
        panic!("unexpected approval")
    }
    fn stop(&mut self, _: &StopRequest) -> StopAck {
        panic!("unexpected stop")
    }
    fn return_result(&mut self, _: &ToolReturnRequest) -> ReturnAck {
        panic!("unexpected return")
    }
}

fn submit(core: &Core, wire: &mut Wire, turn: &Turn, now: i64) -> SendVerdict {
    let s = session();
    let msg = &turn.message;
    core.with_chat(&s, now, Some(wire), None, |c| {
        c.send_message(
            &s.chat_auth(),
            &SendRequest {
                chat_id: msg.chat_id.clone(),
                message_id: msg.id.clone(),
                request_id: format!("send-{}", msg.id),
                thread: turn.route.id.clone(),
            },
        )
        .unwrap()
    })
}

impl Wire {
    fn counts(&self, n: usize) {
        assert_eq!(
            (
                self.acquired.len(),
                self.starts,
                self.outbound.len(),
                self.releases
            ),
            (n, n, n, n)
        );
    }
    fn check(&self, turn: &Turn, index: usize, model: &str) {
        let acquired = &self.acquired[index];
        let out = &self.outbound[index];
        let s = session();
        assert_eq!(acquired.source_id, s.source_id());
        assert_eq!(acquired.account_id, s.account_id());
        assert_eq!(acquired.profile_id, s.profile_id());
        assert_eq!(acquired.capability_revision, 1);
        assert_eq!(out.run_id, acquired.run_id);
        assert_eq!(out.route_ref, turn.route.id);
        assert_eq!(turn.route.model_id.as_deref(), Some(model));
        assert_eq!(out.generation, 1);
        assert_eq!(out.target_id, turn.message.id);
        assert_eq!(out.target_version, turn.message.revision.to_string());
        assert_eq!(
            out.content_ref,
            format!("{}@{}", turn.message.id, turn.message.revision)
        );
    }
}

#[test]
fn v2_j02_normal() {
    let db = Database::new("j02");
    let mut core = db.open();
    let (chat, scope) = setup(&mut core);
    let a = choose(&mut core, &scope, chat.revision, "A");
    approve(&core, &a);
    let b = choose(&mut core, &scope, a.revision, "B");
    approve(&core, &b);
    let mut wire = Wire::default();
    assert_eq!(
        submit(&core, &mut wire, &a, CLOCK),
        SendVerdict::Blocked("catalog".into())
    );
    wire.counts(0);
    fail_registration(&db, &core, &b, &mut wire);
    assert_eq!(
        submit(&core, &mut wire, &b, CLOCK),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    wire.counts(1);
    wire.check(&b, 0, "B");
}

#[test]
fn v2_j05_normal() {
    let db = Database::new("j05");
    let mut core = db.open();
    let (chat, scope) = setup(&mut core);
    let mut revision = chat.revision;
    let mut wire = Wire::default();
    let mut messages = Vec::new();
    for (index, model) in ["A", "B", "A"].into_iter().enumerate() {
        let turn = choose(&mut core, &scope, revision, model);
        assert_eq!(turn.selection, index as i64 + 1);
        approve(&core, &turn);
        let sent = submit(&core, &mut wire, &turn, CLOCK);
        assert_eq!(sent, SendVerdict::Attempt(AttemptState::Unknown));
        assert_eq!(submit(&core, &mut wire, &turn, CLOCK), sent);
        wire.counts(index + 1);
        wire.check(&turn, index, model);
        finish(&core, &wire.outbound[index], &turn);
        revision = turn.revision;
        messages.push(turn.message);
    }
    let s = session();
    core.with_chat(&s, CLOCK, None, None, |c| {
        let ReadChatResult::Messages(page) = c
            .read_chat(&s.chat_auth(), &read(&chat.id, "messages"))
            .unwrap()
        else {
            panic!("messages")
        };
        assert_eq!(page.messages, messages);
        for (index, m) in page.messages.iter().enumerate() {
            let attempt = c.attempt(&format!("send-{}", m.id)).unwrap().unwrap();
            assert_eq!(attempt.selection, index as i64 + 1);
            assert_eq!(attempt.route_id, wire.outbound[index].route_ref);
            assert_eq!(m.source, "user");
        }
    });
}

fn finish(core: &Core, out: &Outbound, turn: &Turn) {
    let s = session();
    let proof = core
        .execution_observe_receipt(
            NOW,
            &ReceiptObservation {
                run_id: out.run_id.clone(),
                source_id: s.source_id().into(),
                account_id: s.account_id().into(),
                profile_id: s.profile_id().into(),
                route_id: out.route_ref.clone(),
                generation: out.generation,
                native_object_id: format!("obj-{}", out.run_id),
                native_run_id: Some(format!("native-{}", out.run_id)),
                event_id: format!("event-{}", out.run_id),
                target_version: out.target_version.clone(),
                kind: "succeeded".into(),
                evidence_id: format!("proof-{}", out.run_id),
                observed_at: NOW.into(),
                run_revision: None,
            },
        )
        .unwrap()
        .receipt
        .unwrap();
    let receipt = IncomingReceipt {
        request_id: format!("send-{}", turn.message.id),
        chat_id: turn.message.chat_id.clone(),
        message_id: turn.message.id.clone(),
        route_id: turn.route.id.clone(),
        selection: turn.selection,
        generation: 1,
        thread: turn.route.id.clone(),
        revision: proof.run_revision,
        kind: ReceiptKind::Succeeded,
        harness_id: turn.route.harness_id.clone(),
        source_id: s.source_id().into(),
        account_id: s.account_id().into(),
        profile_id: s.profile_id().into(),
        evidence_id: proof.evidence_id,
    };
    core.with_chat(&s, CLOCK, None, None, |c| {
        assert_eq!(
            c.apply_receipt(&receipt).unwrap(),
            ReceiptVerdict::Applied(AttemptState::Succeeded)
        );
        assert_eq!(
            c.apply_receipt(&receipt).unwrap(),
            ReceiptVerdict::Duplicate
        );
    });
}

fn reopen(db: &Database) -> (Core, Turn) {
    let mut core = db.open();
    let (chat, scope) = setup(&mut core);
    let a = choose(&mut core, &scope, chat.revision, "A");
    let s = session();
    let auth = s.chat_auth();
    let draft = core.with_chat(&s, CLOCK, None, None, |c| {
        let draft = c.open_draft(&auth, &chat.id).unwrap();
        c.save_checkpoint(
            &auth,
            &SaveCheckpoint {
                request_id: "draft".into(),
                chat_id: chat.id.clone(),
                draft_id: draft.id,
                expected_revision: draft.revision,
                text: "保留草稿".into(),
                reference_ids: vec!["draft-only".into()],
                anchor: 4,
                focus: 1,
                scroll_top: 5.0,
                focus_area: "draft".into(),
                material_id: None,
                material_version_id: None,
                position_id: None,
            },
        )
        .unwrap()
        .draft
    });
    let b = choose(&mut core, &scope, a.revision, "B");
    approve(&core, &b);
    drop(core);
    let core = db.open();
    core.with_chat(&s, CLOCK, None, None, |c| {
        assert_eq!(c.open_draft(&auth, &chat.id).unwrap(), draft);
        let ReadChatResult::List(list) = c.read_chat(&auth, &read(&chat.id, "list")).unwrap()
        else {
            panic!("list")
        };
        assert_eq!(list.chats[0].target_id, b.message.target_id);
        let first = ReadChat {
            limit: Some(1),
            ..read(&chat.id, "messages")
        };
        let ReadChatResult::Messages(page) = c.read_chat(&auth, &first).unwrap() else {
            panic!("first")
        };
        assert_eq!(page.messages, [a.message]);
        let next = ReadChat {
            cursor_id: Some(page.cursor.unwrap().id),
            ..first
        };
        let ReadChatResult::Messages(page) = c.read_chat(&auth, &next).unwrap() else {
            panic!("next")
        };
        assert_eq!(page.messages.as_slice(), std::slice::from_ref(&b.message));
        assert!(page.cursor.is_none());
    });
    (core, b)
}

#[test]
fn v2_j09_normal() {
    let db = Database::new("reopen");
    let (core, b) = reopen(&db);
    let mut wire = Wire::default();
    assert_eq!(
        submit(&core, &mut wire, &b, CLOCK + 59),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    wire.counts(1);
    wire.check(&b, 0, "B");
}

#[test]
fn v2_j09_reject() {
    let db = Database::new("expired");
    let (core, b) = reopen(&db);
    let mut wire = Wire::default();
    assert_eq!(
        submit(&core, &mut wire, &b, CLOCK + 60),
        SendVerdict::Blocked("catalog".into())
    );
    let s = session();
    let chat_id = &b.message.chat_id;
    core.with_chat(&s, CLOCK + 60, None, None, |c| {
        let mut obs = CatalogObservation {
            chat_id: chat_id.clone(),
            route_id: b.route.id.clone(),
            selection: b.selection,
            generation: 1,
            revision: 2,
            complete: false,
            expires_at: CLOCK + 100,
            model_ids: models(),
        };
        assert!(!c.observe_catalog(&s.chat_auth(), &obs).unwrap());
        obs.complete = true;
        obs.model_ids = vec!["A".into()];
        assert!(c.observe_catalog(&s.chat_auth(), &obs).unwrap());
        obs.selection = 1;
        obs.revision = 99;
        obs.model_ids = models();
        assert!(!c.observe_catalog(&s.chat_auth(), &obs).unwrap());
    });
    assert_eq!(
        submit(&core, &mut wire, &b, CLOCK + 61),
        SendVerdict::Blocked("catalog".into())
    );
    wire.counts(0);
    core.with_chat(&s, CLOCK + 61, None, None, |c| {
        assert!(c
            .attempt(&format!("send-{}", b.message.id))
            .unwrap()
            .is_none());
        assert_eq!(
            c.open_draft(&s.chat_auth(), chat_id).unwrap().text,
            "保留草稿"
        );
    });
}

// 与 V3 共用的事务边界。预留时必须恰好能看到本次尝试，尚无请求去重结果。
fn fail_registration(db: &Database, core: &Core, b: &Turn, wire: &mut Wire) {
    let conn = rusqlite::Connection::open(db.0.join("chat.sqlite")).unwrap();
    conn.execute_batch(
        "
        CREATE TRIGGER check_order BEFORE INSERT ON compose_key_reservation
        WHEN NOT EXISTS (
            SELECT 1 FROM chat_attempts a WHERE a.rowid=last_insert_rowid()
            AND a.request_id='send-'||a.message_id AND a.state='unknown'
            AND NOT EXISTS (SELECT 1 FROM chat_requests r WHERE r.request_id=a.request_id)
        ) BEGIN SELECT RAISE(ABORT,'wrong order'); END;
        CREATE TRIGGER fail_registration AFTER INSERT ON compose_key_reservation
        BEGIN SELECT RAISE(FAIL,'injected failure'); END;
    ",
    )
    .unwrap();
    let s = session();
    core.with_chat(&s, CLOCK, Some(wire), None, |c| {
        let req = SendRequest {
            chat_id: b.message.chat_id.clone(),
            message_id: b.message.id.clone(),
            request_id: format!("send-{}", b.message.id),
            thread: b.route.id.clone(),
        };
        assert!(c.send_message(&s.chat_auth(), &req).is_err());
        assert!(c.attempt(&req.request_id).unwrap().is_none());
    });
    for sql in [
        "SELECT count(*) FROM chat_requests WHERE action='SendMessage'",
        "SELECT count(*) FROM compose_key_reservation",
        "SELECT count(*) FROM dispatch_run",
        "SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL",
    ] {
        assert_eq!(
            conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap(),
            0,
            "{sql}"
        );
    }
    wire.counts(0);
    conn.execute_batch("DROP TRIGGER fail_registration")
        .unwrap();
}
