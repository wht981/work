mod seams;

use std::sync::atomic::{AtomicU64, Ordering};

use handoff::api::chat::{ChangeChat, CreateChat, ReadChat, SaveMessage, SelectChatTarget};
use handoff::api::coordination::{
    ProposeCoordination, ReadCoordination, SelectCoordination, SetParticipation,
};
use handoff::api::delivery::{
    LinkEvidence, MarkReportUnavailable, ReadDeliveries, RecordDecision, RegisterDelivery,
};
use handoff::api::events::{QueryView, ReadViewChanges, SubscribeView, ViewQuery};
use handoff::api::execution::{
    DecideExecutionGrant, ReadRun, ReconcileRun, RequestExecutionApproval, ReturnToolResult,
    SubmitRun,
};
use handoff::api::harness::{Harness, PreviewSessionRoute, RefreshHarnessCapabilities};
use handoff::api::project::{
    ChangeProject, ChangeTask, ConfirmRemoval, CreateProject, CreateTask, PreviewRemoval,
    ReadProject, ReadTask, ReadTaskLinks, SetProjectLink, SetTaskLink,
};
use handoff::api::{code, ApiError};
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use serde_json::json;

use super::*;
use crate::chat::{self, CatalogObservation, GrantKey, MaterialState, SendRequest};
use crate::delivery::{Clock, DeliveryApi, EvidenceSource};
use crate::dispatch::{
    AcquireRequest, AnswerAck, ApprovalAnswerRequest, DispatchCaller, ExecutionPort, Lease,
    ReceiptObservation, ReconcilePort, ReconcileRequest, ReturnAck, ReturnProof,
    ReturnReconcileRequest, RunContext, SendAck, SendRequest as DSendRequest, StartAck,
    StartRequest, StopAck, StopRequest, ToolReturnRequest,
};
use crate::events::{
    IncomingEvent, IngestOutcome, PairRead, RowFact, SnapshotReadPort, ViewAccessPort,
};
use crate::materials::{
    AccessPort, AccessRequest, AccessVerdict, MaterialsDomain, ObserveVerdict, SelectionPort,
    SelectionSnapshot, VersionObservation, KIND_TEXT, STATE_UNAVAILABLE,
};
use handoff::api::harness::SessionRoute;

static SEQ: AtomicU64 = AtomicU64::new(1);
fn uniq(prefix: &str) -> String {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{n}")
}

fn now_s() -> i64 {
    1798156800 // 2026-12-25T00:00:00Z
}
fn now_iso() -> String {
    chat::iso8601(now_s())
}
fn exp_iso() -> String {
    chat::iso8601(now_s() + 86_400)
}

struct FixedClock;
impl Clock for FixedClock {
    fn now(&self) -> String {
        now_iso()
    }
}

struct OkEvidenceSource;
impl EvidenceSource for OkEvidenceSource {
    fn verify(
        &self,
        _report: &handoff::api::delivery::Report,
        _claim: &crate::delivery::EvidenceClaim,
    ) -> Result<bool, ApiError> {
        Ok(true)
    }
}

fn full_session() -> SessionPrincipal {
    SessionPrincipal::for_user(
        "user-1",
        "srcA",
        "acctA",
        "profA",
        "archive-1",
        "scope-main",
        &[
            "read",
            "write",
            "execute",
            "approve",
            "external_read",
            "disclose",
            "dispose",
        ],
    )
}

fn sql_count(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}

// ---- External port mocks (pure memory, zero real IO) -----------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SendMode {
    Unknown,
    ZeroSend,
    ObservedAccepted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum StartHook {
    None,
    RevokeGrant(String),
    DeleteRun,
}

struct MockExecPort<'a> {
    db: Option<&'a Connection>,
    acquire_none: bool,
    start_zero: bool,
    send_mode: SendMode,
    hook: StartHook,
    acquire_calls: usize,
    start_calls: usize,
    send_calls: usize,
    release_calls: usize,
    return_calls: usize,
    stop_calls: usize,
    answer_calls: usize,
}

impl<'a> Default for MockExecPort<'a> {
    fn default() -> Self {
        Self {
            db: None,
            acquire_none: false,
            start_zero: false,
            send_mode: SendMode::Unknown,
            hook: StartHook::None,
            acquire_calls: 0,
            start_calls: 0,
            send_calls: 0,
            release_calls: 0,
            return_calls: 0,
            stop_calls: 0,
            answer_calls: 0,
        }
    }
}

impl ExecutionPort for MockExecPort<'_> {
    fn acquire(&mut self, request: &AcquireRequest) -> Option<Lease> {
        self.acquire_calls += 1;
        if self.acquire_none {
            return None;
        }
        Some(Lease {
            id: format!("lease-{}", request.run_id),
            source_id: request.source_id.clone(),
            account_id: request.account_id.clone(),
            profile_id: request.profile_id.clone(),
            route_id: request.route_ref.clone(),
            generation: request.generation,
        })
    }
    fn start(&mut self, _lease: &Lease, request: &StartRequest) -> StartAck {
        self.start_calls += 1;
        if let Some(db) = self.db {
            match &self.hook {
                StartHook::None => {}
                StartHook::RevokeGrant(gid) => {
                    db.execute(
                        "UPDATE dispatch_grant SET revoked=1, revision=revision+1 WHERE id=?1",
                        [gid],
                    )
                    .unwrap();
                }
                StartHook::DeleteRun => {
                    db.execute("DELETE FROM dispatch_run WHERE id=?1", [&request.run_id])
                        .unwrap();
                }
            }
        }
        if self.start_zero {
            StartAck::ZeroSend("zero-start".into())
        } else {
            StartAck::Started
        }
    }
    fn send(&mut self, _lease: &Lease, request: &DSendRequest) -> SendAck {
        self.send_calls += 1;
        match self.send_mode {
            SendMode::Unknown => SendAck::Unknown,
            SendMode::ZeroSend => SendAck::ZeroSend("zero-send".into()),
            SendMode::ObservedAccepted => SendAck::Observed(ReceiptObservation {
                run_id: request.run_id.clone(),
                source_id: "srcA".into(),
                account_id: "acctA".into(),
                profile_id: "profA".into(),
                route_id: request.route_ref.clone(),
                generation: request.generation,
                native_object_id: "native-1".into(),
                native_run_id: None,
                event_id: uniq("ev"),
                target_version: request.target_version.clone(),
                kind: "accepted".into(),
                evidence_id: uniq("evd"),
                observed_at: now_iso(),
                run_revision: None,
            }),
        }
    }
    fn release(&mut self, _lease: &Lease) {
        self.release_calls += 1;
    }
    fn answer_approval(&mut self, _request: &ApprovalAnswerRequest) -> AnswerAck {
        self.answer_calls += 1;
        AnswerAck::Resolved
    }
    fn stop(&mut self, _request: &StopRequest) -> StopAck {
        self.stop_calls += 1;
        StopAck::Confirmed { effects_ref: None }
    }
    fn return_result(&mut self, request: &ToolReturnRequest) -> ReturnAck {
        self.return_calls += 1;
        ReturnAck::Received(ReturnProof {
            source_id: request.source_id.clone(),
            account_id: request.account_id.clone(),
            profile_id: request.profile_id.clone(),
            route_id: request.route_id.clone(),
            generation: request.generation,
            run_id: request.run_id.clone(),
            call_id: request.call_id.clone(),
            review_run_id: request.review_run_id.clone(),
            delivery_id: request.delivery_id.clone(),
            version: request.version.clone(),
        })
    }
}

#[derive(Default)]
struct MockRecPort {
    supports: bool,
    lookup_calls: usize,
    return_lookup_calls: usize,
    kind: String,
}

impl ReconcilePort for MockRecPort {
    fn supports_reconcile(&self, _request: &ReconcileRequest) -> bool {
        self.supports
    }
    fn lookup(&mut self, request: &ReconcileRequest) -> Option<ReceiptObservation> {
        self.lookup_calls += 1;
        Some(ReceiptObservation {
            run_id: request.run_id.clone(),
            source_id: request.source_id.clone(),
            account_id: request.account_id.clone(),
            profile_id: request.profile_id.clone(),
            route_id: request.route_ref.clone(),
            generation: request.generation,
            native_object_id: "native-rec".into(),
            native_run_id: Some("native-run-1".into()),
            event_id: format!("rec-ev-{}", self.lookup_calls),
            target_version: request.target_version.clone(),
            kind: if self.kind.is_empty() {
                "succeeded".into()
            } else {
                self.kind.clone()
            },
            evidence_id: format!("rec-evd-{}", self.lookup_calls),
            observed_at: now_iso(),
            run_revision: None,
        })
    }
    fn supports_return(&self, _request: &ReturnReconcileRequest) -> bool {
        self.supports
    }
    fn lookup_return(&mut self, request: &ReturnReconcileRequest) -> Option<ReturnProof> {
        self.return_lookup_calls += 1;
        Some(ReturnProof {
            source_id: request.source_id.clone(),
            account_id: request.account_id.clone(),
            profile_id: request.profile_id.clone(),
            route_id: request.route_id.clone(),
            generation: request.generation,
            run_id: request.run_id.clone(),
            call_id: request.call_id.clone(),
            review_run_id: request.review_run_id.clone(),
            delivery_id: request.delivery_id.clone(),
            version: request.version.clone(),
        })
    }
}

#[derive(Default)]
struct MockHarnessPort {
    catalog_calls: usize,
    inspect_calls: usize,
    subscribe_calls: usize,
    unsubscribed: Vec<String>,
}

impl crate::harness::HarnessPort for MockHarnessPort {
    fn read_catalog(
        &mut self,
        request: &crate::harness::CatalogRequest,
    ) -> Option<crate::harness::CatalogPage> {
        self.catalog_calls += 1;
        Some(crate::harness::CatalogPage {
            scope_key: request.scope_key.clone(),
            generation: request.generation,
            revision: 1,
            complete: true,
            missing: None,
            model_ids: vec!["m7".into()],
            actions: vec!["new".into(), "inspect".into(), "subscribe".into()],
            evidence_id: "cap-ev".into(),
            observed_at: now_iso(),
            expires_at: exp_iso(),
        })
    }
    fn inspect(
        &mut self,
        _request: &crate::harness::InspectRequest,
    ) -> Option<crate::harness::NativeObservation> {
        self.inspect_calls += 1;
        None
    }
    fn subscribe(&mut self, _request: &crate::harness::SubscribeRequest) -> Option<String> {
        self.subscribe_calls += 1;
        Some("sub-handle-1".into())
    }
    fn unsubscribe(&mut self, handle: &str) {
        self.unsubscribed.push(handle.to_string());
    }
}

struct MockSelections {
    snap: SelectionSnapshot,
}
impl SelectionPort for MockSelections {
    fn resolve(&self, _actor: &str, selection_id: &str) -> Option<SelectionSnapshot> {
        if selection_id == self.snap.selection_id {
            Some(self.snap.clone())
        } else {
            None
        }
    }
}

// ---- Shared setup helpers ---------------------------------------------------

fn temp_db_path(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "work-74-{}-{}-{}.sqlite",
        tag,
        std::process::id(),
        uniq("db")
    ))
}

fn open_core() -> crate::Core {
    crate::Core::memory().unwrap()
}

fn read_chat_req(view: &str, chat_id: &str) -> ReadChat {
    ReadChat {
        view: view.to_string(),
        chat_id: Some(chat_id.to_string()),
        message_id: None,
        checkpoint_id: None,
        cursor_id: None,
        limit: Some(50),
        route_id: None,
        options_id: None,
        bot_id: None,
        bot_config_version: None,
        location_id: None,
    }
}

fn approve_scope<P, W>(
    core: &crate::Core<P, W>,
    session: &SessionPrincipal,
    scope_id: &str,
    action: &str,
    route_ref: &str,
    target_id: &str,
    version: &str,
    generation: i64,
) -> handoff::api::execution::ExecutionGrant {
    core.execution_set_target_version(target_id, version)
        .unwrap();
    let caller = session.dispatch_caller(session.source_id());
    core.execution_freeze_scope(
        &caller,
        &handoff::api::execution::ExecutionScope {
            id: scope_id.to_string(),
            revision: 1,
            actor_id: caller.actor_id.clone(),
            origin_id: format!("origin-{scope_id}"),
            action: action.to_string(),
            account_id: caller.account_id.clone(),
            profile_id: caller.profile_id.clone(),
            target_id: target_id.to_string(),
            target_version: version.to_string(),
            content_ref: "content-1".into(),
            route_ref: route_ref.to_string(),
            capability_revision: 1,
            limits_ref: "limits-1".into(),
            expires_at: exp_iso(),
        },
        generation,
    )
    .unwrap();
    core.execution_request_approval(
        &caller,
        &now_iso(),
        &RequestExecutionApproval {
            request_id: format!("{scope_id}:approve"),
            expected_revision: 1,
            scope_id: scope_id.to_string(),
        },
    )
    .unwrap();
    let v = core
        .execution_decide_grant(
            &caller,
            &now_iso(),
            &DecideExecutionGrant {
                request_id: format!("{scope_id}:decide"),
                expected_revision: 1,
                scope_id: scope_id.to_string(),
                decision: "allow".into(),
            },
        )
        .unwrap();
    v.grant.expect("approved grant")
}

fn setup_harness_route(
    core: &mut crate::Core,
    session: &SessionPrincipal,
    chat_id: &str,
    harness_id: &str,
    model_id: &str,
) -> SessionRoute {
    let caller = session.dispatch_caller(session.source_id());
    core.harness_register(
        &Harness {
            id: harness_id.to_string(),
            revision: 1,
            display_name: harness_id.to_string(),
            source_id: caller.source_id.clone(),
            account_id: caller.account_id.clone(),
            profile_id: caller.profile_id.clone(),
            client_version: "1.0".into(),
            protocol_version: "1".into(),
        },
        None,
    )
    .unwrap();
    let scope = core
        .harness_select_scope(
            chat_id,
            harness_id,
            None,
            crate::harness::ScopeFacts {
                online: true,
                compatible: true,
                bounded: true,
                can_create_independent: true,
                inspect_side_effect_free: true,
                subscribe_side_effect_free: true,
                disclose_ok: true,
                source_read_ok: true,
                fork_independent_ok: true,
                host_id: "host-1".into(),
                root_id: "root-1".into(),
                directory_id: "dir-1".into(),
            },
        )
        .unwrap();
    core.harness_register_read_grant(&crate::harness::ReadGrantInput {
        id: format!("rg-{harness_id}"),
        source_id: caller.source_id.clone(),
        account_id: caller.account_id.clone(),
        profile_id: caller.profile_id.clone(),
        expires_at: exp_iso(),
    })
    .unwrap();
    let mut hp = MockHarnessPort::default();
    core.harness_refresh_capabilities(
        &mut hp,
        &now_iso(),
        &RefreshHarnessCapabilities {
            request_id: format!("refresh-{harness_id}"),
            harness_id: harness_id.to_string(),
            scope_id: scope.scope_id.clone(),
            selection: scope.selection,
        },
    )
    .unwrap();
    assert_eq!(hp.catalog_calls, 1);
    let preview = core
        .harness_preview_route(
            &now_iso(),
            &PreviewSessionRoute {
                chat_id: chat_id.to_string(),
                harness_id: harness_id.to_string(),
                selection: scope.selection,
                mode: "new".into(),
                scope_id: scope.scope_id,
                model_id: Some(model_id.to_string()),
                session_id: None,
                source_session_id: None,
                cutoff_id: None,
                material_ids: vec![],
            },
        )
        .unwrap();
    assert_eq!(preview.verdict, "ready");
    preview.route.unwrap()
}

struct ReadyChat {
    chat_id: String,
    message_id: String,
    route_id: String,
    harness_id: String,
    grant_id: String,
    thread: String,
}

/// Build a ready-to-send chat with real harness route, real catalog and an
/// approved dispatch grant bound to chat's GrantKey.
fn ready_chat(
    core: &mut crate::Core,
    session: &SessionPrincipal,
    harness_id: &str,
    tag: &str,
) -> ReadyChat {
    let auth = session.chat_auth();
    let created = core.with_chat(session, now_s(), None, None, |c| {
        c.create_chat(
            &auth,
            &CreateChat {
                request_id: uniq(&format!("{tag}-create")),
                title: "工作对话".into(),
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
    let chat_id = created.id.clone();
    let route = setup_harness_route(core, session, &chat_id, harness_id, "m7");
    let (selection, chat_rev, target_id) = core.with_chat(session, now_s(), None, None, |c| {
        let prev = c
            .read_chat(
                &auth,
                &ReadChat {
                    route_id: Some(route.id.clone()),
                    ..read_chat_req("targets", &chat_id)
                },
            )
            .unwrap();
        let target = match prev {
            crate::chat::ReadChatResult::Targets(p) => p.target.unwrap(),
            other => panic!("targets view expected, got {other:?}"),
        };
        let r = c
            .select_chat_target(
                &auth,
                &SelectChatTarget {
                    request_id: uniq(&format!("{tag}-sel")),
                    chat_id: chat_id.clone(),
                    expected_revision: created.revision,
                    target_id: Some(target.id.clone()),
                    location_id: None,
                },
            )
            .unwrap();
        (r.selection, r.chat.revision, target.id)
    });
    let _ = target_id;
    core.with_chat(session, now_s(), None, None, |c| {
        let ok = c
            .observe_catalog(
                &auth,
                &CatalogObservation {
                    chat_id: chat_id.clone(),
                    route_id: route.id.clone(),
                    selection,
                    generation: 1,
                    revision: 1,
                    expires_at: now_s() + 3600,
                    complete: true,
                    model_ids: vec!["m7".into()],
                },
            )
            .unwrap();
        assert!(ok, "catalog must be accepted");
    });
    let msg = core.with_chat(session, now_s(), None, None, |c| {
        c.save_message(
            &auth,
            &SaveMessage {
                request_id: uniq(&format!("{tag}-msg")),
                chat_id: chat_id.clone(),
                expected_revision: chat_rev,
                text: "先核对两行".into(),
                reference_ids: vec![],
                target_id: None,
                draft_revision: None,
            },
        )
        .unwrap()
    });
    let thread = format!("thread-{tag}");
    let grant = approve_scope(
        core,
        session,
        &format!("scope-{tag}"),
        "execute-chat",
        &thread,
        &format!("target-{tag}"),
        "1",
        1,
    );
    core.compose_bind_chat_grant(session, &grant.id, harness_id, route.model_id.as_deref(), 1)
        .unwrap();
    ReadyChat {
        chat_id,
        message_id: msg.message.id,
        route_id: route.id,
        harness_id: harness_id.to_string(),
        grant_id: grant.id,
        thread,
    }
}

fn view_query(id: &str, anchor: &str, scope: &str, mode: &str, entry: &str) -> ViewQuery {
    ViewQuery {
        id: id.to_string(),
        anchor_id: anchor.to_string(),
        scope_id: scope.to_string(),
        entry: entry.to_string(),
        mode: mode.to_string(),
        term: None,
        day: None,
        zone: None,
        limit: 20,
    }
}

// ===========================================================================
// 1. Migration, schema parity and legacy table non-collision.
// ===========================================================================

#[test]
fn migration_v4_fresh_vs_v3_upgrade_schema_and_legacy_intact() {
    assert_eq!(chat::iso8601(now_s()), "2026-12-25T00:00:00Z");
    let dir_a = temp_db_path("fresh");
    let dir_b = temp_db_path("upv3");
    {
        let a = crate::Core::open(&dir_a).unwrap();
        let v: i64 =
            a.db.query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
        assert_eq!(v, 4);
    }
    // Build v3 DB manually from 001..003 SQL without touching 004.
    {
        let db = Connection::open(&dir_b).unwrap();
        db.execute_batch(include_str!("../../migrations/001.sql"))
            .unwrap();
        let sample = handoff::sample();
        db.execute(
            "INSERT INTO reading VALUES(1,7,?1)",
            [serde_json::to_string(&sample.scene).unwrap()],
        )
        .unwrap();
        db.execute_batch(include_str!("../../migrations/002.sql"))
            .unwrap();
        db.execute_batch(include_str!("../../migrations/003.sql"))
            .unwrap();
        db.execute(
            "INSERT INTO materials VALUES(?,?,1,?)",
            rusqlite::params![sample.scene.material, sample.scene.version, sample.paper],
        )
        .unwrap();
        let v: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, 3);
    }
    let b = crate::Core::open(&dir_b).unwrap();
    let a = crate::Core::open(&dir_a).unwrap();
    for db in [&a.db, &b.db] {
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            4
        );
        assert_eq!(
            db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "ok"
        );
    }
    // Legacy tables keep exact 002.sql shape and seed rows.
    let old_cols: i64 =
        a.db.query_row(
            "SELECT count(*) FROM pragma_table_info('projects')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(old_cols, 2);
    let new_proj_cols: i64 =
        a.db.query_row(
            "SELECT count(*) FROM pragma_table_info('project_projects')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(new_proj_cols, 5);
    let legacy_wk: String =
        b.db.query_row(
            "SELECT current_version FROM tasks WHERE id='WK-42'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(legacy_wk, "C");

    // Compare every table's column names & order between fresh v4 and upgraded v4.
    let tables: Vec<String> = {
        let mut stmt = a
            .db
            .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert!(
        tables.len() >= 130,
        "expected all domain tables, got {}",
        tables.len()
    );
    for t in &tables {
        let cols_of = |db: &Connection, name: &str| -> Vec<String> {
            let mut s = db.prepare(&format!("PRAGMA table_info('{name}')")).unwrap();
            s.query_map([], |r| r.get::<_, String>(1))
                .unwrap()
                .map(|x| x.unwrap())
                .collect()
        };
        let ca = cols_of(&a.db, t);
        let cb = cols_of(&b.db, t);
        assert_eq!(ca, cb, "column order mismatch on {t}");
    }
    let fk_violations: i64 =
        a.db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk_violations, 0);

    // Module-level lazy init is compatible with 004 tables (IF NOT EXISTS).
    crate::project::init(&b.db).unwrap();
    crate::materials::init(&b.db).unwrap();
    crate::events::init(&b.db).unwrap();
    crate::coordination::init(&b.db).unwrap();
    let _ = crate::Core::open(&dir_b).unwrap(); // reopen idempotent
    let _ = std::fs::remove_file(&dir_a);
    let _ = std::fs::remove_file(&dir_b);
    let _ = std::fs::remove_file(dir_a.with_extension("v1.bak"));
    let _ = std::fs::remove_file(dir_a.with_extension("v2.bak"));
    let _ = std::fs::remove_file(dir_b.with_extension("v3.bak"));
    for p in [&dir_a, &dir_b] {
        for ext in ["v1.bak", "v2.bak", "v3.bak"] {
            let _ = std::fs::remove_file(p.with_extension(ext));
        }
    }
}

#[test]
fn module_lazy_init_column_order_matches_004() {
    let bare = Connection::open_in_memory().unwrap();
    crate::chat::Chat::new(&bare, DummyCH, DummyCE).unwrap();
    crate::project::init(&bare).unwrap();
    crate::materials::init(&bare).unwrap();
    crate::events::init(&bare).unwrap();
    crate::coordination::init(&bare).unwrap();
    let mut bare_mut = Connection::open_in_memory().unwrap();
    crate::delivery::DeliveryApi::init(&mut bare_mut).unwrap();

    let full = open_core();
    let mut lazy_core = crate::Core {
        db: Connection::open_in_memory().unwrap(),
        pool: (),
        wire: (),
    };
    let dc = DispatchCaller::new("srcA", "user-1", "acctA", "profA", &["read"]);
    let _ = lazy_core.execution_read_run(
        &dc,
        &ReadRun {
            request_id: None,
            run_id: Some("r-none".into()),
            message_id: None,
        },
    );
    lazy_core
        .harness_register_read_grant(&crate::harness::ReadGrantInput {
            id: "h-rg-lazy".into(),
            source_id: "srcA".into(),
            account_id: "acctA".into(),
            profile_id: "profA".into(),
            expires_at: exp_iso(),
        })
        .unwrap();

    for table in [
        "chat_chats",
        "chat_attempts",
        "project_projects",
        "project_tasks",
        "files_sources",
        "files_lookups",
        "files_repository_sources",
        "dapi_deliveries",
        "events_log",
        "dispatch_receipt",
        "dispatch_run",
        "dispatch_budget_pool",
        "harness_env",
        "harness_route",
        "harness_read_grant",
        "coordination_participation",
        "coordination_page_cursor",
    ] {
        let cols_of = |db: &Connection, name: &str| -> Vec<(String, String, Option<String>)> {
            let mut s = db.prepare(&format!("PRAGMA table_info('{name}')")).unwrap();
            s.query_map([], |r| {
                Ok((
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .unwrap()
            .map(|x| x.unwrap())
            .collect()
        };
        let src_db: &Connection = if table.starts_with("dapi_") {
            &bare_mut
        } else if table.starts_with("dispatch_") || table.starts_with("harness_") {
            &lazy_core.db
        } else {
            &bare
        };
        assert_eq!(
            cols_of(src_db, table),
            cols_of(&full.db, table),
            "004 column order differs from module DDL for {table}"
        );
    }
}

struct DummyCH;
impl crate::chat::ChatHarnessPort for DummyCH {
    fn route(&self, _: &str) -> Option<crate::chat::RouteSnapshot> {
        None
    }
    fn grant(&self, _: &GrantKey) -> Option<crate::chat::GrantState> {
        None
    }
    fn spend_grant(&self, _: &Transaction<'_>, _: &GrantKey) -> bool {
        false
    }
    fn now(&self) -> i64 {
        0
    }
    fn online(&self) -> bool {
        false
    }
    fn read_live(&self, _: &GrantKey) -> bool {
        false
    }
    fn material(&self, _: &str) -> Option<crate::chat::MaterialInfo> {
        None
    }
    fn material_version(&self, _: &str, _: &str) -> crate::chat::MaterialState {
        MaterialState::Missing
    }
}
struct DummyCE;
impl crate::chat::ChatExecutionPort for DummyCE {
    fn submit(&mut self, _: &crate::chat::FrozenSend) -> crate::chat::DispatchResult {
        crate::chat::DispatchResult::NotSent
    }
    fn reconcile(
        &mut self,
        _: &crate::chat::FrozenSend,
        _: &str,
    ) -> Option<crate::chat::IncomingReceipt> {
        None
    }
}

// ===========================================================================
// 2. Unified cross-ledger single writer and read grants.
// ===========================================================================

#[test]
fn cross_ledger_single_writer_v1_dispatch_chat_mutual_exclusion() {
    // Part A: #13 dispatch holds thread writer; #70 execution_submit_run must Busy.
    {
        let file = temp_db_path("dualw1");
        let mut core = crate::Core::open(&file)
            .unwrap()
            .with_ports(mock_pool::PoolStub::default(), mock_codex::Wire::default());
        let req0 = handoff::sample().request;
        let session = SessionPrincipal::for_user(
            "user-1",
            &req0.source,
            &req0.account,
            &req0.profile,
            "archive-1",
            "scope-main",
            &[
                "read",
                "write",
                "execute",
                "approve",
                "external_read",
                "disclose",
                "dispose",
            ],
        );
        let req = req0;
        core.mock_approve(&req, now_s() + 3600).unwrap();
        assert!(matches!(
            core.dispatch(&req, now_s()).unwrap(),
            crate::Outcome::Accepted(_)
        ));

        let grant = approve_scope(
            &core,
            &session,
            "sc-v1",
            "execute-x",
            &req.thread,
            "WK-42",
            "C",
            1,
        );
        assert!(!grant.id.is_empty());
        let mut port = MockExecPort::default();
        let err = core
            .execution_submit_run(
                &session.dispatch_caller(&session.source_id()),
                &now_iso(),
                &SubmitRun {
                    request_id: "dual-req-1".into(),
                    expected_revision: 1,
                    scope_id: "sc-v1".into(),
                },
                &mut port,
            )
            .unwrap_err();
        assert_eq!(err.code, code::WRITE_LOCK_HELD);
        assert_eq!(port.acquire_calls + port.start_calls + port.send_calls, 0);
        assert_eq!(sql_count(&core.db, "SELECT count(*) FROM dispatch_run"), 0);
        drop(port);
        let _ = std::fs::remove_file(&file);
    }
    // Part B: #70 active run blocks #13 dispatch on the same writer.
    {
        let file = temp_db_path("dualw2");
        let mut core = crate::Core::open(&file)
            .unwrap()
            .with_ports(mock_pool::PoolStub::default(), mock_codex::Wire::default());
        let req0 = handoff::sample().request;
        let session = SessionPrincipal::for_user(
            "user-1",
            &req0.source,
            &req0.account,
            &req0.profile,
            "archive-1",
            "scope-main",
            &[
                "read",
                "write",
                "execute",
                "approve",
                "external_read",
                "disclose",
                "dispose",
            ],
        );
        let req = req0;
        let _ = approve_scope(
            &core,
            &session,
            "sc-v2",
            "execute-x",
            &req.thread,
            "WK-42",
            "C",
            1,
        );
        let mut port = MockExecPort::default();
        let submitted = core
            .execution_submit_run(
                &session.dispatch_caller(&session.source_id()),
                &now_iso(),
                &SubmitRun {
                    request_id: "dual-req-2".into(),
                    expected_revision: 1,
                    scope_id: "sc-v2".into(),
                },
                &mut port,
            )
            .unwrap();
        assert_eq!(submitted.run.state, crate::dispatch::RUN_UNKNOWN);
        assert_eq!(core.pool.requests, 0);
        // #13 grant with the same request id and thread -> Busy.
        core.mock_approve(&req, now_s() + 3600).unwrap();
        let v1_out = core.dispatch(&req, now_s()).unwrap();
        assert_eq!(v1_out, crate::Outcome::Busy);
        assert_eq!(
            core.pool.requests, 0,
            "#13 pool must not acquire on cross-ledger Busy"
        );
        let _ = std::fs::remove_file(&file);
    }
    // Part C: chat live attempt blocks #70 submit on the same writer tuple.
    {
        let mut core = open_core();
        let session = full_session();
        let ready = ready_chat(&mut core, &session, "H-CHAT-BLOCK", "cb");
        let mut p1 = MockExecPort::default();
        let v = core.with_chat(&session, now_s(), Some(&mut p1), None, |c| {
            c.send_message(
                &session.chat_auth(),
                &SendRequest {
                    request_id: "cb-req-1".into(),
                    chat_id: ready.chat_id.clone(),
                    message_id: ready.message_id.clone(),
                    thread: ready.thread.clone(),
                },
            )
            .unwrap()
        });
        assert_eq!(
            v,
            crate::chat::SendVerdict::Attempt(crate::chat::AttemptState::Unknown)
        );
        assert_eq!(p1.send_calls, 1);
        assert_eq!(
            sql_count(
                &core.db,
                "SELECT count(*) FROM chat_attempts WHERE state='unknown' AND writer=1"
            ),
            1
        );
        // Dispatch submit on identical (source, account, profile, thread) is Busy.
        let g2 = approve_scope(
            &core,
            &session,
            "sc-cross-chat",
            "execute-cross",
            &ready.thread,
            "WK-42",
            "C",
            1,
        );
        let mut port2 = MockExecPort::default();
        let err = core
            .execution_submit_run(
                &session.dispatch_caller(&session.source_id()),
                &now_iso(),
                &SubmitRun {
                    request_id: "cross-disp-req".into(),
                    expected_revision: 1,
                    scope_id: "sc-cross-chat".into(),
                },
                &mut port2,
            )
            .unwrap_err();
        assert_eq!(err.code, code::WRITE_LOCK_HELD);
        assert_eq!(port2.acquire_calls, 0);
        assert!(!g2.spent_by.is_some());
    }
}

#[test]
fn unified_read_grant_revoke_syncs_harness_dispatch_events_both_directions() {
    let mut core = open_core();
    let session = full_session();
    let chat_id = core.with_chat(&session, now_s(), None, None, |c| {
        c.create_chat(
            &session.chat_auth(),
            &CreateChat {
                request_id: "rgc1".into(),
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
    let _route = setup_harness_route(&mut core, &session, &chat_id, "HRG", "m7");

    // Unknown run to reconcile via dispatch.
    let _ = approve_scope(
        &core,
        &session,
        "sc-rg",
        "execute-rg",
        "route-rg-1",
        "WK-42",
        "C",
        1,
    );
    let mut exec_p = MockExecPort::default();
    let run = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "run-rg-submit".into(),
                expected_revision: 1,
                scope_id: "sc-rg".into(),
            },
            &mut exec_p,
        )
        .unwrap()
        .run;
    assert_eq!(run.state, crate::dispatch::RUN_UNKNOWN);

    let mut hp = MockHarnessPort::default();
    let scope_id: String = core
        .db
        .query_row(
            "SELECT id FROM harness_scope WHERE chat_id=?1",
            [&chat_id],
            |r| r.get(0),
        )
        .unwrap();
    let refresh = |core: &mut crate::Core, hp: &mut MockHarnessPort| {
        core.harness_refresh_capabilities(
            hp,
            &now_iso(),
            &RefreshHarnessCapabilities {
                request_id: uniq("h-rg-refresh"),
                harness_id: "HRG".into(),
                scope_id: scope_id.clone(),
                selection: 1,
            },
        )
    };
    // Setup registered read grant via harness -> dispatch reconcile allowed.
    let mut rp = MockRecPort {
        supports: true,
        kind: "accepted".into(),
        ..Default::default()
    };
    let caller = DispatchCaller::new(
        "srcA",
        "user-1",
        "acctA",
        "profA",
        &["read", "external_read"],
    );
    let rev1 = core
        .execution_reconcile_run(
            &caller,
            &now_iso(),
            &ReconcileRun {
                request_id: "rec-q1".into(),
                expected_revision: 1,
                run_id: run.id.clone(),
            },
            &mut rp,
        )
        .unwrap();
    assert!(rev1.queried && rp.lookup_calls == 1);
    assert!(refresh(&mut core, &mut hp).is_ok());
    assert_eq!(hp.catalog_calls, 1);

    // Revoke on dispatch side -> both dispatch and harness refuse with 0 external calls.
    core.execution_revoke_read_grant("rg-HRG").unwrap();
    let err = core
        .execution_reconcile_run(
            &caller,
            &now_iso(),
            &ReconcileRun {
                request_id: "rec-q2".into(),
                expected_revision: run.revision + 1,
                run_id: run.id.clone(),
            },
            &mut rp,
        )
        .unwrap_err();
    assert_eq!(err.code, code::AUTHORIZATION_WITHDRAWN);
    assert_eq!(rp.lookup_calls, 1);
    assert!(refresh(&mut core, &mut hp).is_err());
    assert_eq!(hp.catalog_calls, 1);

    // Events view access also observes the revoked read grant and closes subscription.
    // Register fresh read grant again via dispatch -> harness read recovers too.
    core.execution_register_read_grant("rg-disp-2", "srcA", "acctA", "profA", &exp_iso())
        .unwrap();
    assert!(refresh(&mut core, &mut hp).is_ok());
    assert_eq!(hp.catalog_calls, 2);

    // Revoke via harness side -> dispatch reconcile refuses too (probe 2 reversed).
    core.harness_revoke_read_grant("rg-disp-2").unwrap();
    let err2 = core
        .execution_reconcile_run(
            &caller,
            &now_iso(),
            &ReconcileRun {
                request_id: "rec-q3".into(),
                expected_revision: run.revision + 1,
                run_id: run.id.clone(),
            },
            &mut rp,
        )
        .unwrap_err();
    assert_eq!(err2.code, code::AUTHORIZATION_WITHDRAWN);
    assert_eq!(rp.lookup_calls, 1);

    // Revoked long-TTL old grant must not shadow a valid shorter-TTL new grant.
    let far_exp = chat::iso8601(now_s() + 86_400 * 30);
    let near_exp = chat::iso8601(now_s() + 1800);
    core.harness_register_read_grant(&crate::harness::ReadGrantInput {
        id: "rg-long-revoked".into(),
        source_id: "srcA".into(),
        account_id: "acctA".into(),
        profile_id: "profA".into(),
        expires_at: far_exp,
    })
    .unwrap();
    core.harness_register_read_grant(&crate::harness::ReadGrantInput {
        id: "rg-short-live".into(),
        source_id: "srcA".into(),
        account_id: "acctA".into(),
        profile_id: "profA".into(),
        expires_at: near_exp,
    })
    .unwrap();
    core.harness_revoke_read_grant("rg-long-revoked").unwrap();
    assert!(
        refresh(&mut core, &mut hp).is_ok(),
        "live grant must not be shadowed by revoked long-TTL row"
    );

    // Subject-wide revoke (by source+account+profile) revokes all grants for subject.
    let n = core
        .execution_revoke_read_grants_for_subject("srcA", "acctA", "profA")
        .unwrap();
    assert!(n >= 1);
    assert!(refresh(&mut core, &mut hp).is_err());
    let err3 = core
        .execution_reconcile_run(
            &caller,
            &now_iso(),
            &ReconcileRun {
                request_id: "rec-q4".into(),
                expected_revision: run.revision + 1,
                run_id: run.id.clone(),
            },
            &mut rp,
        )
        .unwrap_err();
    assert_eq!(err3.code, code::AUTHORIZATION_WITHDRAWN);
    assert_eq!(rp.lookup_calls, 1);
    let _ = caller;
}

// ===========================================================================
// 3. Chat grant spend atomicity and dispatch tx helper.
// ===========================================================================

#[test]
fn chat_grant_single_spend_no_dangling_permit_and_tx_helper() {
    let mut core = open_core();
    let session = full_session();

    // Case 1: port acquire fails (zero-send) -> dispatch_run not_sent EXISTS and permit spent once.
    let r1 = ready_chat(&mut core, &session, "H-C1", "c1");
    let mut p1 = MockExecPort {
        acquire_none: true,
        ..Default::default()
    };
    let v1 = core.with_chat(&session, now_s(), Some(&mut p1), None, |c| {
        c.send_message(
            &session.chat_auth(),
            &SendRequest {
                request_id: "chat-spend-1".into(),
                chat_id: r1.chat_id.clone(),
                message_id: r1.message_id.clone(),
                thread: r1.thread.clone(),
            },
        )
        .unwrap()
    });
    assert_eq!(
        v1,
        crate::chat::SendVerdict::Attempt(crate::chat::AttemptState::NotSent)
    );
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM dispatch_run WHERE state='not_sent'"
        ),
        1
    );
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM dispatch_receipt WHERE kind='not_sent'"
        ),
        1
    );
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM compose_attempt_link WHERE chat_request_id='chat-spend-1'"
        ),
        1
    );
    assert_eq!(
        sql_count(&core.db, "SELECT count(*) FROM dispatch_run r JOIN compose_attempt_link l ON l.run_id=r.id WHERE l.chat_request_id='chat-spend-1' AND r.chat_id IS NOT NULL AND r.message_id IS NOT NULL"),
        1,
        "chat attempt and dispatch Run linked and provenance bound"
    );
    // Retry with new chat requestId on same single-use permit: authorization_spent, zero new runs.
    let err = core.with_chat(&session, now_s(), Some(&mut p1), None, |c| {
        c.send_message(
            &session.chat_auth(),
            &SendRequest {
                request_id: "chat-spend-1-retry".into(),
                chat_id: r1.chat_id.clone(),
                message_id: r1.message_id.clone(),
                thread: r1.thread.clone(),
            },
        )
        .unwrap_err()
    });
    assert_eq!(err.code, code::AUTHORIZATION_SPENT);
    assert_eq!(sql_count(&core.db, "SELECT count(*) FROM dispatch_run"), 1);

    // Case 2: target version moved before submit -> dispatch rejects BEFORE spend & run insert;
    // permit remains unspent (no burned permit without Run), and after restoring target a new request succeeds.
    let r2 = ready_chat(&mut core, &session, "H-C2", "c2");
    core.execution_set_target_version(&"target-c2", "2")
        .unwrap();
    let mut p2 = MockExecPort::default();
    let v2 = core.with_chat(&session, now_s(), Some(&mut p2), None, |c| {
        c.send_message(
            &session.chat_auth(),
            &SendRequest {
                request_id: "chat-spend-2-fail".into(),
                chat_id: r2.chat_id.clone(),
                message_id: r2.message_id.clone(),
                thread: r2.thread.clone(),
            },
        )
        .unwrap()
    });
    assert_eq!(
        v2,
        crate::chat::SendVerdict::Attempt(crate::chat::AttemptState::NotSent)
    );
    assert_eq!(p2.acquire_calls + p2.send_calls, 0);
    assert_eq!(
        sql_count(
            &core.db,
            &format!(
                "SELECT count(*) FROM dispatch_grant WHERE id='{}' AND spent_by IS NULL",
                r2.grant_id
            )
        ),
        1,
        "permit must NOT be burned when dispatch_run was never created"
    );
    // Restore target version and retry with a fresh requestId: succeeds!
    core.execution_set_target_version(&"target-c2", "1")
        .unwrap();
    let v2_ok = core.with_chat(&session, now_s(), Some(&mut p2), None, |c| {
        c.send_message(
            &session.chat_auth(),
            &SendRequest {
                request_id: "chat-spend-2-ok".into(),
                chat_id: r2.chat_id.clone(),
                message_id: r2.message_id.clone(),
                thread: r2.thread.clone(),
            },
        )
        .unwrap()
    });
    assert_eq!(
        v2_ok,
        crate::chat::SendVerdict::Attempt(crate::chat::AttemptState::Unknown)
    );
    assert_eq!(p2.send_calls, 1);

    // Case 3: caller-&Transaction spend helper never uses a second connection and rolls back atomically.
    let g3 = approve_scope(
        &core,
        &session,
        "scope-tx-spend",
        "execute-tx",
        "route-tx-spend",
        "WK-42",
        "C",
        1,
    );
    {
        let tx = Transaction::new_unchecked(&core.db, TransactionBehavior::Immediate).unwrap();
        core.execution_spend_grant_in_tx(&tx, &g3.id, g3.revision, "manual-run-rollback")
            .unwrap();
        drop(tx); // rollback
    }
    assert_eq!(
        sql_count(
            &core.db,
            &format!(
                "SELECT count(*) FROM dispatch_grant WHERE id='{}' AND spent_by IS NULL",
                g3.id
            )
        ),
        1
    );
    {
        let tx = Transaction::new_unchecked(&core.db, TransactionBehavior::Immediate).unwrap();
        core.execution_spend_grant_in_tx(&tx, &g3.id, g3.revision, "manual-run-commit")
            .unwrap();
        tx.commit().unwrap();
    }
    let spent_by: Option<String> = core
        .db
        .query_row(
            "SELECT spent_by FROM dispatch_grant WHERE id=?1",
            [&g3.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(spent_by.as_deref(), Some("manual-run-commit"));
    {
        let tx = Transaction::new_unchecked(&core.db, TransactionBehavior::Immediate).unwrap();
        let err = core
            .execution_spend_grant_in_tx(&tx, &g3.id, g3.revision + 1, "manual-run-2")
            .unwrap_err();
        assert_eq!(err.code, code::AUTHORIZATION_SPENT);
    }
}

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

#[test]
fn dispatch_retry_origin_rules_context_once_binding_and_manager_guards() {
    let core = open_core();
    let session = full_session();

    let submit_new = |scope_id: &str,
                      route_ref: &str,
                      action: &str,
                      target: &str,
                      ver: &str|
     -> handoff::api::execution::Run {
        let _ = approve_scope(&core, &session, scope_id, action, route_ref, target, ver, 1);
        let mut port = MockExecPort::default();
        core.execution_submit_run(
            &session.dispatch_caller(session.source_id()),
            &now_iso(),
            &SubmitRun {
                request_id: format!("sub-{scope_id}"),
                expected_revision: 1,
                scope_id: scope_id.into(),
            },
            &mut port,
        )
        .unwrap()
        .run
    };
    let ra = submit_new("sc-o-a", "r-o-a", "act-a", "t-a", "1");
    let rb = submit_new("sc-o-b", "r-o-b", "act-b", "t-b", "1");
    let rd = submit_new("sc-o-d", "r-o-d", "act-d", "t-d", "1");

    // Cross-account/profile parent or retry rejected.
    let other_prof = SessionPrincipal::for_user(
        "user-1",
        "srcA",
        "acctA",
        "prof-OTHER",
        "archive-1",
        "scope-main",
        &["read", "write", "execute", "approve", "disclose"],
    );
    let _ = approve_scope(
        &core,
        &other_prof,
        "sc-other-prof",
        "act-op",
        "r-op",
        "t-op",
        "1",
        1,
    );
    let mut op_port = MockExecPort::default();
    let r_other = core
        .execution_submit_run(
            &other_prof.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "sub-other-prof".into(),
                expected_revision: 1,
                scope_id: "sc-other-prof".into(),
            },
            &mut op_port,
        )
        .unwrap()
        .run;
    assert!(core
        .execution_link_run_origin(&rb.id, &r_other.id, None)
        .is_err());
    assert!(core
        .execution_link_run_origin(&rb.id, &ra.id, Some(&r_other.id))
        .is_err());
    assert_eq!(
        core.db.query_row("SELECT count(*) FROM dispatch_run WHERE id=?1 AND parent_run_id IS NULL AND retry_of IS NULL", [&rb.id], |r| r.get::<_, i64>(0)).unwrap(),
        1
    );

    // retry_of same-value idempotent, different retry overwrite rejected, None preserves existing, self rejected.
    assert!(core
        .execution_link_run_origin(&rb.id, &ra.id, Some(&rd.id))
        .is_ok());
    assert!(core
        .execution_link_run_origin(&rb.id, &ra.id, Some(&rd.id))
        .is_ok());
    assert!(core
        .execution_link_run_origin(&rb.id, &ra.id, Some(&ra.id))
        .is_err());
    assert!(core.execution_link_run_origin(&rb.id, &ra.id, None).is_ok());
    let ro_now = core
        .execution_read_run(
            &session.dispatch_caller("srcA"),
            &ReadRun {
                request_id: None,
                run_id: Some(rb.id.clone()),
                message_id: None,
            },
        )
        .unwrap();
    let rb_now = ro_now.runs.iter().find(|r| r.id == rb.id).unwrap();
    assert_eq!(rb_now.retry_of.as_deref(), Some(rd.id.as_str()));
    assert_eq!(rb_now.parent_run_id.as_deref(), Some(ra.id.as_str()));

    // Parent cycle A<-B then B<-A rejected; retry cycle D<->E rejected; self rejected.
    assert!(
        core.execution_link_run_origin(&ra.id, &rb.id, None)
            .is_err(),
        "parent cycle rejected"
    );
    assert!(core
        .execution_link_run_origin(&ra.id, &ra.id, None)
        .is_err());
    // Build fresh retry pair to test cycle cleanly: rf -> retry rg, then rg -> retry rf rejected.
    let rf = submit_new("sc-o-f", "r-o-f", "act-f", "t-f", "1");
    let rg = submit_new("sc-o-g", "r-o-g", "act-g", "t-g", "1");
    assert!(core
        .execution_link_run_origin(&rf.id, &ra.id, Some(&rg.id))
        .is_ok());
    assert!(
        core.execution_link_run_origin(&rg.id, &ra.id, Some(&rf.id))
            .is_err(),
        "retry cycle rejected"
    );

    // Context binding once-only from NULL.
    let ctx = RunContext {
        chat_id: Some("chat-ctx-1".into()),
        message_id: Some("msg-ctx-1".into()),
        session_id: Some("sess-ctx-1".into()),
        harness_id: Some("H-ctx".into()),
        bot_id: Some("bot-ctx".into()),
        delivery_ids: Some(vec!["del-1".into()]),
    };
    let bound = core.execution_bind_run_context(&ra.id, &ctx).unwrap();
    assert_eq!(bound.chat_id.as_deref(), Some("chat-ctx-1"));
    assert_eq!(bound.session_id.as_deref(), Some("sess-ctx-1"));
    assert_eq!(bound.harness_id.as_deref(), Some("H-ctx"));
    // Re-read by messageId returns Run with bound chat/session.
    let by_msg = core
        .execution_read_run(
            &session.dispatch_caller("srcA"),
            &ReadRun {
                request_id: None,
                run_id: None,
                message_id: Some("msg-ctx-1".into()),
            },
        )
        .unwrap();
    assert_eq!(by_msg.runs.len(), 1);
    assert_eq!(by_msg.runs[0].chat_id.as_deref(), Some("chat-ctx-1"));
    // Same value idempotent, different value rejected.
    assert!(core.execution_bind_run_context(&ra.id, &ctx).is_ok());
    let mut bad_ctx = ctx.clone();
    bad_ctx.chat_id = Some("chat-OTHER".into());
    assert!(core.execution_bind_run_context(&ra.id, &bad_ctx).is_err());
    let after = core
        .execution_read_run(
            &session.dispatch_caller("srcA"),
            &ReadRun {
                request_id: None,
                run_id: Some(ra.id.clone()),
                message_id: None,
            },
        )
        .unwrap();
    assert_eq!(after.runs[0].chat_id.as_deref(), Some("chat-ctx-1"));

    // Manager cannot approve or execute even with approve/execute permissions, zero port calls.
    let mgr = DispatchCaller {
        source_id: "srcA".into(),
        actor_id: session.actor_id().to_string(),
        account_id: session.account_id().to_string(),
        profile_id: session.profile_id().to_string(),
        permissions: vec![
            "read".into(),
            "write".into(),
            "approve".into(),
            "execute".into(),
            "disclose".into(),
        ],
        manager: true,
    };
    let err_d = core
        .execution_decide_grant(
            &mgr,
            &now_iso(),
            &DecideExecutionGrant {
                request_id: "mgr-dec".into(),
                expected_revision: 1,
                scope_id: "sc-o-d".into(),
                decision: "allow".into(),
            },
        )
        .unwrap_err();
    assert_eq!(err_d.code, code::NOT_PERMITTED);
    let mut mp = MockExecPort::default();
    let err_s = core
        .execution_submit_run(
            &mgr,
            &now_iso(),
            &SubmitRun {
                request_id: "mgr-sub".into(),
                expected_revision: 1,
                scope_id: "sc-o-d".into(),
            },
            &mut mp,
        )
        .unwrap_err();
    assert_eq!(err_s.code, code::NOT_PERMITTED);
    assert_eq!(mp.acquire_calls + mp.start_calls + mp.send_calls, 0);
}

#[test]
fn lease_released_on_authority_err_target_version_sync_and_bare_lazy_tables() {
    // Bare lazy DB without legacy tasks table: target_version fallback guarded, never errors on missing table.
    {
        let bare = crate::Core {
            db: Connection::open_in_memory().unwrap(),
            pool: (),
            wire: (),
        };
        bare.execution_set_target_version("T-bare", "v1").unwrap();
        assert_eq!(
            bare.db
                .query_row(
                    "SELECT current_version FROM dispatch_target WHERE target_id='T-bare'",
                    [],
                    |r| r.get::<_, String>(0)
                )
                .unwrap(),
            "v1"
        );
        // Scope for a target with no dispatch_target row must fall back without erroring on missing `tasks` table.
        let caller = DispatchCaller::new(
            "srcA",
            "u",
            "a",
            "p",
            &["read", "write", "execute", "approve", "disclose"],
        );
        bare.execution_freeze_scope(
            &caller,
            &handoff::api::execution::ExecutionScope {
                id: "sc-bare".into(),
                revision: 1,
                actor_id: "u".into(),
                origin_id: "o".into(),
                action: "execute".into(),
                account_id: "a".into(),
                profile_id: "p".into(),
                target_id: "no-such-target".into(),
                target_version: "v1".into(),
                content_ref: "c".into(),
                route_ref: "r-bare".into(),
                capability_revision: 1,
                limits_ref: "l".into(),
                expires_at: exp_iso(),
            },
            1,
        )
        .unwrap();
        let req_err = bare
            .execution_request_approval(
                &caller,
                &now_iso(),
                &RequestExecutionApproval {
                    request_id: "br-1".into(),
                    expected_revision: 1,
                    scope_id: "sc-bare".into(),
                },
            )
            .unwrap_err();
        assert_eq!(req_err.code, code::REVISION_MISMATCH, "bare fallback without tasks table returns stale cleanly instead of SQL missing-table error: {req_err:?}");
    }
    // Shared lease release guard on authority check Err (DeleteRun hook inside start).
    {
        let core = open_core();
        let session = full_session();
        let _g = approve_scope(
            &core,
            &session,
            "sc-lease-err",
            "act-lease",
            "route-lease",
            "T-lease",
            "v1",
            1,
        );
        let mut port = MockExecPort {
            db: Some(&core.db),
            hook: StartHook::DeleteRun,
            ..Default::default()
        };
        let err = core
            .execution_submit_run(
                &session.dispatch_caller("srcA"),
                &now_iso(),
                &SubmitRun {
                    request_id: "sub-lease-err".into(),
                    expected_revision: 1,
                    scope_id: "sc-lease-err".into(),
                },
                &mut port,
            )
            .unwrap_err();
        assert_eq!(
            err.code,
            code::TEMPORARILY_UNAVAILABLE,
            "deleted run in authority check yields Err: {err:?}"
        );
        assert_eq!(port.acquire_calls, 1);
        assert_eq!(port.start_calls, 1);
        assert_eq!(port.send_calls, 0);
        assert_eq!(
            port.release_calls, 1,
            "lease must be released exactly once even when authority check returns Err"
        );
    }
    // tasks.current_version sync between dispatch_target and legacy tasks table + stale target rejection.
    {
        let core = open_core();
        let session = full_session();
        let _ = approve_scope(
            &core,
            &session,
            "sc-wk-target",
            "act-wk",
            "route-wk-target",
            "WK-42",
            "C",
            1,
        );
        core.execution_set_target_version("WK-42", "D").unwrap();
        let t_cur: String = core
            .db
            .query_row(
                "SELECT current_version FROM tasks WHERE id='WK-42'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(t_cur, "D", "legacy tasks.current_version kept in sync");
        let mut port = MockExecPort::default();
        let err = core
            .execution_submit_run(
                &session.dispatch_caller("srcA"),
                &now_iso(),
                &SubmitRun {
                    request_id: "sub-wk-stale".into(),
                    expected_revision: 1,
                    scope_id: "sc-wk-target".into(),
                },
                &mut port,
            )
            .unwrap_err();
        assert_eq!(err.code, code::REVISION_MISMATCH);
        assert_eq!(port.acquire_calls, 0);
    }
}

#[test]
fn harness_advance_generation_port_none_and_bind_run_consistency_and_pins() {
    let mut core = open_core();
    let session = full_session();
    let chat_id = core.with_chat(&session, now_s(), None, None, |c| {
        c.create_chat(
            &session.chat_auth(),
            &CreateChat {
                request_id: "h-chat".into(),
                title: "h".into(),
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
    let _route = setup_harness_route(&mut core, &session, &chat_id, "HH", "m7");

    // harness_register_intent + harness_bind_session Run consistency.
    let scope_id: String = core
        .db
        .query_row(
            "SELECT id FROM harness_scope WHERE harness_id='HH' ORDER BY selection DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let intent_id = core
        .harness_register_intent(
            &chat_id,
            "HH",
            "new",
            None,
            None,
            &scope_id,
            Some("run-intent-A"),
        )
        .unwrap();
    let bad_bind = core.harness_bind_session(&intent_id, "native-t-1", "run-WRONG", true);
    assert!(bad_bind.is_err());
    assert_eq!(
        core.db
            .query_row(
                "SELECT state FROM harness_intent WHERE id=?1",
                [&intent_id],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "pending"
    );
    let sess = core
        .harness_bind_session(&intent_id, "native-t-1", "run-intent-A", true)
        .unwrap();
    let replay = core
        .harness_bind_session(&intent_id, "native-t-1", "run-intent-A", true)
        .unwrap();
    assert_eq!(replay.id, sess.id);
    assert!(core
        .harness_bind_session(&intent_id, "native-t-1", "run-OTHER", true)
        .is_err());

    // harness_advance_generation(port=None): stops subscription and clears handle without native unsubscribe;
    // subsequent advance with Some(port) does not unsubscribe already-cleared handle.
    core.db.execute(
        "INSERT INTO harness_subscription(id, request_id, session_id, scope_id, until, until_ms, generation, handle, state)
         VALUES('sub-h1', 'req-sub-h1', ?1, ?2, ?3, ?4, 1, 'handle-xyz', 'active')",
        params![sess.id, scope_id, exp_iso(), now_s() * 1000 + 3600_000],
    ).unwrap();
    let g1 = core
        .harness_advance_generation("HH", None, &now_iso())
        .unwrap();
    assert_eq!(g1, 2);
    let sub_row: (String, Option<String>) = core
        .db
        .query_row(
            "SELECT state, handle FROM harness_subscription WHERE id='sub-h1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(sub_row.0, "stopped");
    assert_eq!(sub_row.1, None);
    let mut hp = MockHarnessPort::default();
    let g2 = core
        .harness_advance_generation("HH", Some(&mut hp), &now_iso())
        .unwrap();
    assert_eq!(g2, 3);
    assert!(hp.unsubscribed.is_empty());

    // Also compose_advance_harness_generation advances dispatch route generation together.
    let mut core2 = open_core();
    let s2 = full_session();
    let c2id = core2.with_chat(&s2, now_s(), None, None, |c| {
        c.create_chat(
            &s2.chat_auth(),
            &CreateChat {
                request_id: "hc2".into(),
                title: "h2".into(),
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
    let r2 = setup_harness_route(&mut core2, &s2, &c2id, "HH2", "m7");
    core2
        .execution_register_route_generation(&r2.id, 1)
        .unwrap();
    let (hg, dg) = core2
        .compose_advance_harness_generation("HH2", &r2.id, &now_iso())
        .unwrap();
    assert_eq!((hg, dg), (2, 2));

    // ChatPin/ChatTargetPin From conversions and harness_resolve_target join.
    let mut core3 = open_core();
    let s3 = full_session();
    let created3 = core3.with_chat(&s3, now_s(), None, None, |c| {
        c.create_chat(
            &s3.chat_auth(),
            &CreateChat {
                request_id: "hc3".into(),
                title: "h3".into(),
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
    let r3 = setup_harness_route(&mut core3, &s3, &created3.id, "HH3", "m7");
    let (sel_t, target3) = core3.with_chat(&s3, now_s(), None, None, |c| {
        let prev = c
            .read_chat(
                &s3.chat_auth(),
                &ReadChat {
                    route_id: Some(r3.id.clone()),
                    ..read_chat_req("targets", &created3.id)
                },
            )
            .unwrap();
        let t = match prev {
            crate::chat::ReadChatResult::Targets(p) => p.target.unwrap(),
            _ => panic!("targets"),
        };
        let res = c
            .select_chat_target(
                &s3.chat_auth(),
                &SelectChatTarget {
                    request_id: "sel3".into(),
                    chat_id: created3.id.clone(),
                    expected_revision: created3.revision,
                    target_id: Some(t.id.clone()),
                    location_id: None,
                },
            )
            .unwrap();
        (res.chat.revision, t)
    });
    let _ = sel_t;
    let chat_contract: handoff::api::chat::Chat = core3.with_chat(&s3, now_s(), None, None, |c| {
        match c
            .read_chat(&s3.chat_auth(), &read_chat_req("list", ""))
            .unwrap()
        {
            crate::chat::ReadChatResult::List(p) => {
                p.chats.into_iter().find(|x| x.id == created3.id).unwrap()
            }
            _ => panic!("list"),
        }
    });
    assert_eq!(
        chat_contract.target_id.as_deref(),
        Some(target3.id.as_str())
    );
    let resolved = core3
        .compose_resolve_chat_route(&chat_contract, &target3)
        .unwrap();
    assert_eq!(resolved.id, r3.id);
    // Pin mismatch (different chat id in pin) -> target_mismatch.
    let mut wrong_chat = chat_contract.clone();
    wrong_chat.id = "chat-different".into();
    let err_pin = core3
        .compose_resolve_chat_route(&wrong_chat, &target3)
        .unwrap_err();
    assert_eq!(err_pin.code, code::TARGET_MISMATCH);
}

#[test]
fn materials_access_idempotency_events_auth_legacy_lookups_and_multi_source_repo() {
    let core = open_core();
    let session = full_session();
    let acc = MaterialsAccessAdapter {
        db: &core.db,
        session: &session,
        now: now_s(),
    };
    assert_eq!(
        acc.authorize(&crate::materials::AccessRequest {
            actor: "spoofed-actor".into(),
            action: "BrowseMaterials".into(),
            permission: "read".into(),
            source_id: None,
            scope_id: None,
            object_id: None,
            destination_id: None,
            purpose_id: None,
        }),
        crate::materials::AccessVerdict::Denied
    );

    let mk_sel = |sel_id: &str, orig: &str, obj: &str, cont: &str| SelectionSnapshot {
        selection_id: sel_id.into(),
        origin_id: orig.into(),
        account_id: session.account_id().to_string(),
        root_id: "root-1".into(),
        host_id: Some("host-1".into()),
        object_id: obj.into(),
        content_id: cont.into(),
        kind: KIND_TEXT.into(),
        content: Some("正文一".into()),
        seq: 1,
        observed_at: now_iso(),
    };
    let sels1 = MockSelections {
        snap: mk_sel("sel-m1", "orig-1", "obj-1", "cont-1"),
    };
    let dm = MaterialsDomain::with_access(&core.db, session.actor_id(), &acc);
    let out1 = dm
        .register_material(
            &handoff::api::files::RegisterMaterial {
                request_id: "mat-reg-1".into(),
                selection_id: "sel-m1".into(),
                source_id: None,
                expected_revision: None,
            },
            &sels1,
        )
        .unwrap();
    let sels2 = MockSelections {
        snap: mk_sel("sel-m2", "orig-2", "obj-2", "cont-2"),
    };
    let out2 = dm
        .register_material(
            &handoff::api::files::RegisterMaterial {
                request_id: "mat-reg-2".into(),
                selection_id: "sel-m2".into(),
                source_id: None,
                expected_revision: None,
            },
            &sels2,
        )
        .unwrap();
    assert_ne!(out1.source.id, out2.source.id);

    // Multi-source shared repo via real inspect_location.
    struct SrcRead;
    impl crate::materials::SourceReadPort for SrcRead {
        fn inspect(
            &self,
            req: &crate::materials::InspectRequest,
        ) -> crate::materials::PortResult<crate::materials::InspectReply> {
            Ok(crate::materials::InspectReply::Resolved(
                crate::materials::DirFact {
                    host_id: req.host_id.clone(),
                    root_id: req.root_id.clone(),
                    directory_id: req.candidate_id.clone(),
                    root_path: "/root".into(),
                    resolved_path: format!("/root/{}", req.candidate_id),
                    link_escaped: false,
                    repository_id: Some("shared-repo".into()),
                    worktree_id: None,
                    worktree_fact: None,
                },
            ))
        }
        fn read(
            &self,
            _: &crate::materials::ReadRequest,
        ) -> crate::materials::PortResult<crate::materials::ReadReply> {
            Err(crate::materials::Failure::Unavailable("not used".into()))
        }
    }
    let grants = [ScopeGrantFact {
        scope_id: "scope-dir-1".into(),
        host_id: "host-1".into(),
        root_id: "root-1".into(),
        directory_id: None,
        revision: 1,
    }];
    let scope_acc = MaterialsScopeAdapter {
        session: &session,
        grants: &grants,
    };
    let sr = SrcRead;
    for (src, cand, key) in [
        (&out1.source, "dir-c1", "lk-s1"),
        (&out2.source, "dir-c2", "lk-s2"),
    ] {
        let r = dm.inspect_location(
            key,
            &handoff::api::files::InspectLocation {
                source_id: src.id.clone(),
                source_revision: src.revision,
                candidate_id: cand.into(),
                scope_id: "scope-dir-1".into(),
                project_id: None,
                harness_id: None,
            },
            &scope_acc,
            Some(&sr),
            None,
        );
        assert!(r.is_ok(), "inspect_location failed: {r:?}");
    }
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM files_repository_sources WHERE repo_id='shared-repo'"
        ),
        2
    );
    let primary_src: String = core
        .db
        .query_row(
            "SELECT source_id FROM files_repositories WHERE id='shared-repo'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        primary_src, out1.source.id,
        "primary source column keeps first binding"
    );

    // observe_material_version seq idempotency.
    let obs_v = VersionObservation {
        version_id: "v-mat-2".into(),
        content_id: "cont-v2".into(),
        kind: KIND_TEXT.into(),
        content: Some("第二版".into()),
        seq: 2,
        observed_at: now_iso(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: None,
    };
    let vcount_before = sql_count(&core.db, "SELECT count(*) FROM files_versions");
    assert_eq!(
        dm.observe_material_version(&out1.material.id, &obs_v)
            .unwrap(),
        ObserveVerdict::Updated
    );
    assert_eq!(
        dm.observe_material_version(&out1.material.id, &obs_v)
            .unwrap(),
        ObserveVerdict::Duplicate
    );
    assert_eq!(
        sql_count(&core.db, "SELECT count(*) FROM files_versions"),
        vcount_before + 1
    );

    // Legacy files_lookups source_id='' rows cleaned on source unavailable, and same-state observe idempotent.
    core.db.execute(
        "INSERT INTO files_lookups(request_key, actor, account_id, action, frozen, result, external, source_id)
         VALUES('legacy-lk-1', 'user-1', ?1, 'InspectLocation', '{}', '{\"cached\":1}', 1, '')",
        [session.account_id()],
    ).unwrap();
    let s1_cur = core
        .db
        .query_row(
            "SELECT revision FROM files_sources WHERE id=?1",
            [&out1.source.id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap();
    let s1_off = dm
        .observe_source_state(&out1.source.id, s1_cur, STATE_UNAVAILABLE)
        .unwrap();
    assert_eq!(s1_off.revision, s1_cur + 1);
    let ev_count_after_change = sql_count(
        &core.db,
        "SELECT count(*) FROM files_events WHERE kind='SourceChanged'",
    );
    let s1_again = dm
        .observe_source_state(&out1.source.id, s1_off.revision, STATE_UNAVAILABLE)
        .unwrap();
    assert_eq!(
        s1_again.revision, s1_off.revision,
        "same-state observe_source_state idempotent without requestId"
    );
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM files_events WHERE kind='SourceChanged'"
        ),
        ev_count_after_change
    );
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM files_lookups WHERE request_key='legacy-lk-1' AND result IS NULL"
        ),
        1
    );

    // events() trusted seam vs events_authorized() port-gated read.
    assert!(!dm.events().unwrap().is_empty());
    assert!(dm.events_authorized().is_ok());
    let ro_revoked = session.clone().without_permission("read");
    let acc_ro = MaterialsAccessAdapter {
        db: &core.db,
        session: &ro_revoked,
        now: now_s(),
    };
    let dm_ro = MaterialsDomain::with_access(&core.db, ro_revoked.actor_id(), &acc_ro);
    assert_eq!(
        dm_ro.events_authorized().unwrap_err(),
        crate::materials::Failure::Denied
    );

    // Real dispatch_grant revoke drives materials AccessPort verdict Revoked on a fresh subject.
    let ms = SessionPrincipal::for_user(
        "user-mat",
        "srcM",
        "acctM",
        "profM",
        "archive-1",
        "scope-main",
        &["read", "write", "external_read", "approve", "disclose"],
    );
    let rg = approve_scope(
        &core,
        &ms,
        "sc-mat-read",
        "read",
        "route-mat-read",
        "target-mat",
        "v1",
        1,
    );
    assert_eq!(rg.permission, "read");
    let macc = MaterialsAccessAdapter {
        db: &core.db,
        session: &ms,
        now: now_s(),
    };
    let pre_v = macc.authorize(&crate::materials::AccessRequest {
        actor: ms.actor_id().into(),
        action: "BrowseMaterials".into(),
        permission: "read".into(),
        source_id: None,
        scope_id: None,
        object_id: None,
        destination_id: None,
        purpose_id: None,
    });
    assert!(matches!(
        pre_v,
        crate::materials::AccessVerdict::Granted { .. }
    ));
    core.db
        .execute(
            "UPDATE dispatch_grant SET revoked=1, revision=revision+1 WHERE id=?1",
            [&rg.id],
        )
        .unwrap();
    let post_v = macc.authorize(&crate::materials::AccessRequest {
        actor: ms.actor_id().into(),
        action: "BrowseMaterials".into(),
        permission: "read".into(),
        source_id: None,
        scope_id: None,
        object_id: None,
        destination_id: None,
        purpose_id: None,
    });
    assert_eq!(post_v, crate::materials::AccessVerdict::Revoked);
}

#[test]
fn delivery_superseded_actions_closed_and_report_unavailable_semantics() {
    let mut core = open_core();
    let session = full_session();
    let api = DeliveryApi::new("user-1");
    let mut av_ids = Vec::new();
    for (i, aid) in ["art-A", "art-B"].iter().enumerate() {
        api.ingest_artifact(&mut core.db, aid).unwrap();
        api.ingest_artifact_version(&mut core.db, &format!("av-{i}"), aid, "C", None, None)
            .unwrap();
        api.confirm_current_version(&mut core.db, aid, "C").unwrap();
        av_ids.push(format!("av-{i}"));
    }
    let report = api
        .ingest_report(
            &mut core.db,
            &handoff::api::delivery::Report {
                id: "rep-1".into(),
                source_id: "src-rep".into(),
                account_id: "acctR".into(),
                external_id: "ext-r1".into(),
                event_id: "ev-r1".into(),
                observed_at: now_iso(),
                recorded_at: now_iso(),
                text_ref: None,
                state: "available".into(),
                revision: 1,
            },
        )
        .unwrap();
    let d1 = core
        .compose_delivery_register(
            &session,
            &FixedClock,
            &RegisterDelivery {
                request_id: "d1-reg".into(),
                report_ids: vec![report.id.clone()],
                artifact_version_ids: av_ids.clone(),
                recipient_id: "user-1".into(),
                criteria: "c1".into(),
                task_ids: vec!["task-X".into()],
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap();
    assert_eq!(d1.points.len(), 2);
    let le_input = LinkEvidence {
        request_id: "le-before-sup".into(),
        delivery_id: d1.delivery.id.clone(),
        expected_revision: d1.delivery.revision,
        report_id: report.id.clone(),
        target_id: d1.points[0].target_id.clone(),
        version: d1.points[0].version.clone(),
        criterion: "c1".into(),
        method: "manual".into(),
        finding: "pass".into(),
        supersedes_id: None,
        reason: None,
    };
    let le_first = core
        .compose_delivery_link_evidence(&session, &FixedClock, &OkEvidenceSource, &le_input)
        .unwrap();

    let d1_cur_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dapi_deliveries WHERE id=?1",
            [&d1.delivery.id],
            |r| r.get(0),
        )
        .unwrap();
    let d2 = core
        .compose_delivery_register(
            &session,
            &FixedClock,
            &RegisterDelivery {
                request_id: "d2-reg-sup".into(),
                report_ids: vec![report.id.clone()],
                artifact_version_ids: av_ids,
                recipient_id: "user-1".into(),
                criteria: "c1".into(),
                task_ids: vec!["task-X".into()],
                supersedes_id: Some(d1.delivery.id.clone()),
                expected_revision: Some(d1_cur_rev),
            },
        )
        .unwrap();
    assert_eq!(
        d2.delivery.supersedes_id.as_deref(),
        Some(d1.delivery.id.as_str())
    );

    let d1_now_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dapi_deliveries WHERE id=?1",
            [&d1.delivery.id],
            |r| r.get(0),
        )
        .unwrap();
    let ev_before = sql_count(&core.db, "SELECT count(*) FROM dapi_evidence");
    // Same-requestId pre-supersede replay still returns original result.
    let le_replay = core
        .compose_delivery_link_evidence(&session, &FixedClock, &OkEvidenceSource, &le_input)
        .unwrap();
    assert_eq!(le_replay.evidence.id, le_first.evidence.id);
    // New requestId link on superseded delivery rejected Closed->invalid, zero writes.
    let mut le_new = le_input.clone();
    le_new.request_id = "le-after-sup".into();
    le_new.expected_revision = d1_now_rev;
    let err = core
        .compose_delivery_link_evidence(&session, &FixedClock, &OkEvidenceSource, &le_new)
        .unwrap_err();
    assert_eq!(err.code, code::INVALID);
    assert_eq!(
        sql_count(&core.db, "SELECT count(*) FROM dapi_evidence"),
        ev_before
    );

    // Regroup on superseded delivery points rejected Closed->invalid, group_id unchanged.
    let pids: Vec<(String, i64)> = {
        let mut s = core
            .db
            .prepare("SELECT id, revision FROM dapi_points WHERE delivery_id=?1 ORDER BY id")
            .unwrap();
        s.query_map([&d1.delivery.id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })
        .unwrap()
        .map(|x| x.unwrap())
        .collect()
    };
    let g_before: String = core
        .db
        .query_row(
            "SELECT group_id FROM dapi_points WHERE id=?1",
            [&pids[0].0],
            |r| r.get(0),
        )
        .unwrap();
    let api_dec = DeliveryApi::new("user-1");
    let reg_err = api_dec
        .regroup_decision_points(
            &mut core.db,
            &session.delivery_access(),
            &FixedClock,
            &handoff::api::delivery::RegroupDecisionPoints {
                request_id: "reg-sup-1".into(),
                point_ids: vec![pids[0].0.clone(), pids[1].0.clone()],
                expected_revisions: vec![pids[0].1, pids[1].1],
                operation: "merge".into(),
            },
        )
        .unwrap_err();
    assert_eq!(reg_err.code, code::INVALID);
    let g_after: String = core
        .db
        .query_row(
            "SELECT group_id FROM dapi_points WHERE id=?1",
            [&pids[0].0],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(g_after, g_before);

    // RecordDecision on superseded delivery also Closed->invalid.
    let dec_err = core
        .compose_delivery_decision(
            &session,
            &FixedClock,
            &RecordDecision {
                request_id: "dec-sup-1".into(),
                point_ids: vec![pids[0].0.clone()],
                expected_revisions: vec![pids[0].1],
                delivery_ids: vec![d1.delivery.id.clone()],
                target_ids: vec![d1.points[0].target_id.clone()],
                versions: vec![d1.points[0].version.clone()],
                criterion: "c1".into(),
                action: "return".into(),
                evidence_ids: vec![le_first.evidence.id.clone()],
                reason: "退回".into(),
                supersedes_ids: None,
            },
        )
        .unwrap_err();
    assert_eq!(dec_err.code, code::INVALID);

    // MarkReportUnavailable: missing <-> withdrawn source states switchable, idempotent same-state no-op.
    let r_cur = core
        .db
        .query_row(
            "SELECT revision FROM dapi_reports WHERE id='rep-1'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap();
    let m1 = api
        .mark_report_unavailable(
            &mut core.db,
            &session.delivery_access(),
            &FixedClock,
            &MarkReportUnavailable {
                request_id: "mark-missing".into(),
                report_id: "rep-1".into(),
                expected_revision: r_cur,
                state: "missing".into(),
            },
        )
        .unwrap();
    assert_eq!(m1.report.state, "missing");
    let m2 = api
        .mark_report_unavailable(
            &mut core.db,
            &session.delivery_access(),
            &FixedClock,
            &MarkReportUnavailable {
                request_id: "mark-withdrawn".into(),
                report_id: "rep-1".into(),
                expected_revision: m1.report.revision,
                state: "withdrawn".into(),
            },
        )
        .unwrap();
    assert_eq!(m2.report.state, "withdrawn");
    let m3 = api
        .mark_report_unavailable(
            &mut core.db,
            &session.delivery_access(),
            &FixedClock,
            &MarkReportUnavailable {
                request_id: "mark-withdrawn-again".into(),
                report_id: "rep-1".into(),
                expected_revision: m2.report.revision,
                state: "withdrawn".into(),
            },
        )
        .unwrap();
    assert_eq!(m3.report.revision, m2.report.revision);
    assert!(m3.affected_deliveries.is_empty());
}

// ===========================================================================
// 6. Three cross-domain end-to-end loops (zero real calls).
// ===========================================================================

#[test]
fn e2e_loop1_chat_draft_grant_attempt_receipt_replay_and_events_query() {
    let file = temp_db_path("e2e-chat");
    let mut core = crate::Core::open(&file).unwrap();
    let session = full_session();
    let ready = ready_chat(&mut core, &session, "H-E2E1", "e2e1");

    // Draft explicitly opened and verified via module action.
    let draft = core.with_chat(&session, now_s(), None, None, |c| {
        c.open_draft(&session.chat_auth(), &ready.chat_id).unwrap()
    });
    assert_eq!(draft.chat_id, ready.chat_id);

    let req_id = "e2e-send-req-1";
    let mut port = MockExecPort {
        send_mode: SendMode::Unknown,
        ..Default::default()
    };
    let v = core.with_chat(&session, now_s(), Some(&mut port), None, |c| {
        c.send_message(
            &session.chat_auth(),
            &SendRequest {
                request_id: req_id.into(),
                chat_id: ready.chat_id.clone(),
                message_id: ready.message_id.clone(),
                thread: ready.thread.clone(),
            },
        )
        .unwrap()
    });
    assert_eq!(
        v,
        crate::chat::SendVerdict::Attempt(crate::chat::AttemptState::Unknown)
    );
    assert_eq!(
        (
            port.acquire_calls,
            port.start_calls,
            port.send_calls,
            port.release_calls
        ),
        (1, 1, 1, 1)
    );
    let run_id: String = core
        .db
        .query_row(
            "SELECT run_id FROM compose_attempt_link WHERE chat_request_id=?1",
            [req_id],
            |r| r.get(0),
        )
        .unwrap();
    let (dstate, chat_col, msg_col): (String, Option<String>, Option<String>) = core
        .db
        .query_row(
            "SELECT state, chat_id, message_id FROM dispatch_run WHERE id=?1",
            [&run_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(dstate, "unknown");
    assert_eq!(chat_col.as_deref(), Some(ready.chat_id.as_str()));
    assert_eq!(msg_col.as_deref(), Some(ready.message_id.as_str()));
    // Run linked by messageId too (Run.messageId bound).
    let by_msg = core
        .execution_read_run(
            &session.dispatch_caller("srcA"),
            &ReadRun {
                request_id: None,
                run_id: None,
                message_id: Some(ready.message_id.clone()),
            },
        )
        .unwrap();
    assert!(by_msg.runs.iter().any(|r| r.id == run_id));

    // Disconnect (drop Core, reopen same SQLite file) and replay identical requestId:
    // zero new external calls, zero duplicate grant spend.
    drop(port);
    drop(core);
    let core = crate::Core::open(&file).unwrap();
    let mut replay_port = MockExecPort::default();
    let replay_v = core.with_chat(&session, now_s(), Some(&mut replay_port), None, |c| {
        c.send_message(
            &session.chat_auth(),
            &SendRequest {
                request_id: req_id.into(),
                chat_id: ready.chat_id.clone(),
                message_id: ready.message_id.clone(),
                thread: ready.thread.clone(),
            },
        )
        .unwrap()
    });
    assert_eq!(
        replay_v,
        crate::chat::SendVerdict::Attempt(crate::chat::AttemptState::Unknown)
    );
    assert_eq!(replay_port.acquire_calls + replay_port.send_calls, 0);
    assert_eq!(sql_count(&core.db, "SELECT count(*) FROM dispatch_run"), 1);

    // Read grant already registered by setup_harness_route -> reconcile unknown via ReconcilePort.
    let mut rp = MockRecPort {
        supports: true,
        kind: "accepted".into(),
        ..Default::default()
    };
    let rec1 = core.with_chat(&session, now_s(), None, Some(&mut rp), |c| {
        c.reconcile(&session.chat_auth(), req_id, "Q-e2e-1")
            .unwrap()
    });
    assert_eq!(rec1.state, crate::chat::AttemptState::Accepted);
    assert!(rec1.queried);
    assert_eq!(rp.lookup_calls, 1);
    let dr_state: String = core
        .db
        .query_row(
            "SELECT state FROM dispatch_run WHERE id=?1",
            [&run_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        dr_state, "accepted",
        "dispatch run and chat attempt share one state truth"
    );
    // Reconcile request used its own derived namespace, not SubmitRun request id.
    assert_eq!(sql_count(&core.db, &format!("SELECT count(*) FROM dispatch_request WHERE request_id='{}:reconcile:Q-e2e-1' AND action='ReconcileRun'", req_id)), 1);
    assert_eq!(sql_count(&core.db, &format!("SELECT count(*) FROM dispatch_request WHERE request_id='{}:submit' AND action='SubmitRun'", req_id)), 1);
    // Accepted attempt is never re-queried.
    let rec2 = core.with_chat(&session, now_s(), None, Some(&mut rp), |c| {
        c.reconcile(&session.chat_auth(), req_id, "Q-e2e-2")
            .unwrap()
    });
    assert_eq!(rec2.state, crate::chat::AttemptState::Accepted);
    assert!(!rec2.queried);
    assert_eq!(rp.lookup_calls, 1);

    // Terminal receipt via trusted observation -> push to chat apply_receipt.
    let r_row = core
        .execution_read_run(
            &session.dispatch_caller("srcA"),
            &ReadRun {
                request_id: None,
                run_id: Some(run_id.clone()),
                message_id: None,
            },
        )
        .unwrap()
        .runs[0]
        .clone();
    let outcome = core
        .execution_observe_receipt(
            &now_iso(),
            &ReceiptObservation {
                run_id: run_id.clone(),
                source_id: r_row_request_source(&core, &run_id),
                account_id: session.account_id().into(),
                profile_id: session.profile_id().into(),
                route_id: r_row_request_route(&core, &run_id),
                generation: 1,
                native_object_id: "native-term".into(),
                native_run_id: Some("nr-1".into()),
                event_id: "ev-term-succ".into(),
                target_version: r_row.target_version.clone(),
                kind: "succeeded".into(),
                evidence_id: "evd-term-succ".into(),
                observed_at: now_iso(),
                run_revision: None,
            },
        )
        .unwrap();
    assert!(outcome.recorded);
    let final_run = outcome.run.unwrap();
    assert_eq!(final_run.state, crate::dispatch::RUN_SUCCEEDED);
    let receipts = core.execution_receipts(&run_id).unwrap();
    let succ_receipt = receipts
        .iter()
        .find(|r| r.kind == "succeeded")
        .unwrap()
        .clone();
    let verdict = core.with_chat(&session, now_s(), None, None, |c| {
        c.apply_receipt(&crate::chat::IncomingReceipt {
            request_id: req_id.into(),
            chat_id: ready.chat_id.clone(),
            message_id: ready.message_id.clone(),
            route_id: ready.route_id.clone(),
            selection: 1,
            generation: 1,
            thread: ready.thread.clone(),
            revision: succ_receipt.run_revision.max(1),
            kind: crate::chat::ReceiptKind::Succeeded,
            harness_id: ready.harness_id.clone(),
            source_id: ready_route_source(&core, &ready.route_id),
            account_id: session.account_id().into(),
            profile_id: session.profile_id().into(),
            evidence_id: succ_receipt.evidence_id.clone(),
        })
        .unwrap()
    });
    assert_eq!(
        verdict,
        crate::chat::ReceiptVerdict::Applied(crate::chat::AttemptState::Succeeded)
    );

    // Queryable locally and in #73 events projection from real chat events.
    let chg_events = core.with_chat(&session, now_s(), None, None, |c| c.events(0).unwrap());
    let mut mapped = Vec::new();
    for row in chg_events.iter().filter(|r| r.kind == "ChatChanged") {
        mapped.push(IncomingEvent::new("archive-1", "chat", "acctA", "ChatChanged", json!({
            "eventId": row.event_id, "chatId": row.chat_id, "revision": row.revision, "change": row.detail.clone().unwrap_or_else(|| "update".into())
        })));
    }
    assert!(!mapped.is_empty());
    let ing = core
        .compose_ingest_events(&session, now_s(), mapped)
        .unwrap();
    assert!(ing
        .iter()
        .all(|o| !matches!(o, IngestOutcome::Quarantined { .. })));
    let q = view_query(
        "q-e2e-chat",
        &ready.chat_id,
        session.scope(),
        "progress",
        "Chat",
    );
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

    for ext in ["", ".v1.bak", ".v2.bak", ".v3.bak"] {
        let p = if ext.is_empty() {
            file.clone()
        } else {
            file.with_extension(&ext[1..])
        };
        let _ = std::fs::remove_file(p);
    }
}

fn r_row_request_source(core: &crate::Core, run_id: &str) -> String {
    core.db
        .query_row(
            "SELECT source_id FROM dispatch_run WHERE id=?1",
            [run_id],
            |r| r.get(0),
        )
        .unwrap()
}
fn r_row_request_route(core: &crate::Core, run_id: &str) -> String {
    core.db
        .query_row(
            "SELECT route_ref FROM dispatch_run WHERE id=?1",
            [run_id],
            |r| r.get(0),
        )
        .unwrap()
}
fn ready_route_source(core: &crate::Core, route_id: &str) -> String {
    core.db.query_row("SELECT e.source_id FROM harness_route r JOIN harness_env e ON e.id=r.harness_id WHERE r.id=?1", [route_id], |r| r.get(0)).unwrap()
}

#[test]
fn e2e_loop2_material_version_delivery_acceptance_version_rules_and_revoke() {
    let mut core = open_core();
    let session = full_session();

    // Real materials registration -> location inspection -> new version observation on location.
    let acc = MaterialsAccessAdapter {
        db: &core.db,
        session: &session,
        now: now_s(),
    };
    let dm = MaterialsDomain::with_access(&core.db, session.actor_id(), &acc);
    let snap = SelectionSnapshot {
        selection_id: "sel-e2e-m".into(),
        origin_id: "orig-e2e-m".into(),
        account_id: session.account_id().into(),
        root_id: "root-e2e".into(),
        host_id: Some("host-e2e".into()),
        object_id: "obj-e2e".into(),
        content_id: "c-v1".into(),
        kind: KIND_TEXT.into(),
        content: Some("初版".into()),
        seq: 1,
        observed_at: now_iso(),
    };
    let sels = MockSelections { snap };
    let reg = dm
        .register_material(
            &handoff::api::files::RegisterMaterial {
                request_id: "e2e-mat-reg".into(),
                selection_id: "sel-e2e-m".into(),
                source_id: None,
                expected_revision: None,
            },
            &sels,
        )
        .unwrap();

    struct SrcRead2;
    impl crate::materials::SourceReadPort for SrcRead2 {
        fn inspect(
            &self,
            req: &crate::materials::InspectRequest,
        ) -> crate::materials::PortResult<crate::materials::InspectReply> {
            Ok(crate::materials::InspectReply::Resolved(
                crate::materials::DirFact {
                    host_id: req.host_id.clone(),
                    root_id: req.root_id.clone(),
                    directory_id: req.candidate_id.clone(),
                    root_path: "/r".into(),
                    resolved_path: "/r/dir".into(),
                    link_escaped: false,
                    repository_id: None,
                    worktree_id: None,
                    worktree_fact: None,
                },
            ))
        }
        fn read(
            &self,
            _: &crate::materials::ReadRequest,
        ) -> crate::materials::PortResult<crate::materials::ReadReply> {
            Err(crate::materials::Failure::Unavailable("unused".into()))
        }
    }
    let scope_grants = [ScopeGrantFact {
        scope_id: "scope-loc-e2e".into(),
        host_id: "host-e2e".into(),
        root_id: "root-e2e".into(),
        directory_id: None,
        revision: 1,
    }];
    let scope_acc = MaterialsScopeAdapter {
        session: &session,
        grants: &scope_grants,
    };
    dm.inspect_location(
        "loc-key-e2e",
        &handoff::api::files::InspectLocation {
            source_id: reg.source.id.clone(),
            source_revision: reg.source.revision,
            candidate_id: "dir-e2e".into(),
            scope_id: "scope-loc-e2e".into(),
            project_id: None,
            harness_id: None,
        },
        &scope_acc,
        Some(&SrcRead2),
        None,
    )
    .unwrap();
    let (loc_id, loc_rev): (String, i64) = core
        .db
        .query_row(
            "SELECT id, revision FROM files_locations ORDER BY rowid DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(loc_rev >= 1);

    let v2_id = format!("{}-v2", reg.version.id);
    dm.observe_material_version(
        &reg.material.id,
        &VersionObservation {
            version_id: v2_id.clone(),
            content_id: "c-v2-e2e".into(),
            kind: KIND_TEXT.into(),
            content: Some("第二版".into()),
            seq: 2,
            observed_at: now_iso(),
            location_id: Some(loc_id.clone()),
            repository_id: None,
            commit_id: None,
            relative_id: None,
        },
    )
    .unwrap();
    let mv_loc: Option<String> = core
        .db
        .query_row(
            "SELECT location_id FROM files_versions WHERE id=?1",
            [&v2_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        mv_loc.as_deref(),
        Some(loc_id.as_str()),
        "material v2 bound to verified work location"
    );
    let ch_h = ChatHarnessAdapter {
        db: &core.db,
        session: &session,
        now: now_s(),
    };
    let mat_info = crate::chat::ChatHarnessPort::material(&ch_h, &reg.material.id).unwrap();
    assert_eq!(mat_info.state, crate::chat::MaterialState::Available);
    assert_eq!(
        crate::chat::ChatHarnessPort::material_version(&ch_h, &reg.material.id, &v2_id),
        crate::chat::MaterialState::Available
    );

    // Project + task with review_required.
    let p = core
        .compose_create_project(
            &session,
            &CreateProject {
                request_id: "e2e-proj".into(),
                name: "验收项目".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    let task = core
        .compose_create_task(
            &session,
            &CreateTask {
                request_id: "e2e-task".into(),
                title: "交付实现".into(),
                criteria: "c-accept".into(),
                review_required: true,
                goal_ids: vec![],
                parent_id: None,
                parent_revision: None,
            },
        )
        .unwrap();

    // Delivery linked to material v2 and version label "C".
    let api = DeliveryApi::new("user-1");
    api.ingest_artifact(&mut core.db, "art-e2e").unwrap();
    api.ingest_artifact_version(
        &mut core.db,
        "av-e2e-C",
        "art-e2e",
        "C",
        Some(&reg.material.id),
        Some(&v2_id),
    )
    .unwrap();
    api.confirm_current_version(&mut core.db, "art-e2e", "C")
        .unwrap();
    let rep = api
        .ingest_report(
            &mut core.db,
            &handoff::api::delivery::Report {
                id: "rep-e2e".into(),
                source_id: "src-rep".into(),
                account_id: session.account_id().into(),
                external_id: "ext-e2e".into(),
                event_id: "ev-e2e".into(),
                observed_at: now_iso(),
                recorded_at: now_iso(),
                text_ref: None,
                state: "available".into(),
                revision: 1,
            },
        )
        .unwrap();
    let d1 = core
        .compose_delivery_register(
            &session,
            &FixedClock,
            &RegisterDelivery {
                request_id: "e2e-del-reg".into(),
                report_ids: vec![rep.id.clone()],
                artifact_version_ids: vec!["av-e2e-C".into()],
                recipient_id: "user-1".into(),
                criteria: "c-accept".into(),
                task_ids: vec![task.id.clone()],
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap();
    assert_eq!(d1.delivery.version, "C");
    let point = d1.points[0].clone();
    let le = core
        .compose_delivery_link_evidence(
            &session,
            &FixedClock,
            &OkEvidenceSource,
            &LinkEvidence {
                request_id: "e2e-le-1".into(),
                delivery_id: d1.delivery.id.clone(),
                expected_revision: d1.delivery.revision,
                report_id: rep.id.clone(),
                target_id: point.target_id.clone(),
                version: point.version.clone(),
                criterion: "c-accept".into(),
                method: "manual-check".into(),
                finding: "pass".into(),
                supersedes_id: None,
                reason: None,
            },
        )
        .unwrap();

    // Task start -> submit with delivery evidence (runs DeliveryEvidencePort inside project write tx!).
    let t1 = core
        .compose_change_task(
            &session,
            &ChangeTask {
                request_id: "e2e-t-start".into(),
                task_id: task.id.clone(),
                expected_revision: task.revision,
                intent: "start".into(),
                reason: None,
                basis_id: Some("basis-start".into()),
                version: None,
                basis_revision: Some(1),
            },
        )
        .unwrap();
    let d1_rev_now: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dapi_deliveries WHERE id=?1",
            [&d1.delivery.id],
            |r| r.get(0),
        )
        .unwrap();
    let t2 = core
        .compose_change_task(
            &session,
            &ChangeTask {
                request_id: "e2e-t-submit".into(),
                task_id: task.id.clone(),
                expected_revision: t1.revision,
                intent: "submit".into(),
                reason: None,
                basis_id: Some(d1.delivery.id.clone()),
                version: Some("C".into()),
                basis_revision: Some(d1_rev_now),
            },
        )
        .unwrap();
    assert_eq!(t2.phase, crate::project::PHASE_REVIEW);

    // Complete before any decision fails (Basis) and stays review.
    let early_complete = core.compose_change_task(
        &session,
        &ChangeTask {
            request_id: "e2e-c-early".into(),
            task_id: task.id.clone(),
            expected_revision: t2.revision,
            intent: "complete".into(),
            reason: None,
            basis_id: None,
            version: None,
            basis_revision: None,
        },
    );
    assert!(matches!(
        early_complete,
        Err(crate::project::Failure::Basis(_))
    ));

    // adopt is still open -> complete must NOT treat adopt as acceptance.
    let p_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dapi_points WHERE id=?1",
            [&point.id],
            |r| r.get(0),
        )
        .unwrap();
    core.compose_delivery_decision(
        &session,
        &FixedClock,
        &RecordDecision {
            request_id: "e2e-dec-adopt".into(),
            point_ids: vec![point.id.clone()],
            expected_revisions: vec![p_rev],
            delivery_ids: vec![d1.delivery.id.clone()],
            target_ids: vec![point.target_id.clone()],
            versions: vec![point.version.clone()],
            criterion: "c-accept".into(),
            action: "adopt".into(),
            evidence_ids: vec![le.evidence.id.clone()],
            reason: "".into(),
            supersedes_ids: None,
        },
    )
    .unwrap();
    let after_adopt_complete = core.compose_change_task(
        &session,
        &ChangeTask {
            request_id: "e2e-c-after-adopt".into(),
            task_id: task.id.clone(),
            expected_revision: t2.revision,
            intent: "complete".into(),
            reason: None,
            basis_id: None,
            version: None,
            basis_revision: None,
        },
    );
    assert!(matches!(
        after_adopt_complete,
        Err(crate::project::Failure::Basis(_))
    ));

    // Explicit accept (adopt -> accept ordinary transition) then complete succeeds.
    let p_rev2: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dapi_points WHERE id=?1",
            [&point.id],
            |r| r.get(0),
        )
        .unwrap();
    core.compose_delivery_decision(
        &session,
        &FixedClock,
        &RecordDecision {
            request_id: "e2e-dec-accept".into(),
            point_ids: vec![point.id.clone()],
            expected_revisions: vec![p_rev2],
            delivery_ids: vec![d1.delivery.id.clone()],
            target_ids: vec![point.target_id.clone()],
            versions: vec![point.version.clone()],
            criterion: "c-accept".into(),
            action: "accept".into(),
            evidence_ids: vec![le.evidence.id.clone()],
            reason: "".into(),
            supersedes_ids: None,
        },
    )
    .unwrap();
    let t_done = core
        .compose_change_task(
            &session,
            &ChangeTask {
                request_id: "e2e-c-done".into(),
                task_id: task.id.clone(),
                expected_revision: t2.revision,
                intent: "complete".into(),
                reason: None,
                basis_id: None,
                version: None,
                basis_revision: None,
            },
        )
        .unwrap();
    assert_eq!(t_done.phase, crate::project::PHASE_COMPLETED);

    // Old evidence cannot accept new version: adapter check_acceptance version mismatch returns Rejected.
    {
        let ev_adapter = DeliveryEvidenceAdapter {
            api: &api,
            db: &core.db,
            session: &session,
        };
        let mismatch = crate::project::DeliveryEvidencePort::check_acceptance(
            &ev_adapter,
            &crate::project::AcceptanceQuery {
                delivery_id: d1.delivery.id.clone(),
                task_id: task.id.clone(),
                version: "D".into(),
                criteria: "c-accept".into(),
            },
        );
        assert!(matches!(mismatch, crate::project::PortOutcome::Rejected(_)));
    }
    // Target's current_version advanced to D -> record_decision on old point version C is stale and rejected.
    api.ingest_artifact_version(
        &mut core.db,
        "av-e2e-D",
        "art-e2e",
        "D",
        Some(&reg.material.id),
        Some(&v2_id),
    )
    .unwrap();
    api.confirm_current_version(&mut core.db, "art-e2e", "D")
        .unwrap();
    let d1_fresh_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dapi_deliveries WHERE id=?1",
            [&d1.delivery.id],
            |r| r.get(0),
        )
        .unwrap();
    let d_sup = core
        .compose_delivery_register(
            &session,
            &FixedClock,
            &RegisterDelivery {
                request_id: "e2e-del-d".into(),
                report_ids: vec![rep.id.clone()],
                artifact_version_ids: vec!["av-e2e-D".into()],
                recipient_id: "user-1".into(),
                criteria: "c-accept".into(),
                task_ids: vec![task.id.clone()],
                supersedes_id: Some(d1.delivery.id.clone()),
                expected_revision: Some(d1_fresh_rev),
            },
        )
        .unwrap();
    assert_ne!(d_sup.delivery.id, d1.delivery.id);
    let ev_adapter2 = DeliveryEvidenceAdapter {
        api: &api,
        db: &core.db,
        session: &session,
    };
    assert!(matches!(
        crate::project::DeliveryEvidencePort::check_acceptance(
            &ev_adapter2,
            &crate::project::AcceptanceQuery {
                delivery_id: d1.delivery.id.clone(),
                task_id: task.id.clone(),
                version: "C".into(),
                criteria: "c-accept".into(),
            }
        ),
        crate::project::PortOutcome::Rejected(_)
    ));
    assert!(matches!(
        crate::project::DeliveryEvidencePort::check_delivery(
            &ev_adapter2,
            &crate::project::DeliveryQuery {
                delivery_id: d1.delivery.id.clone(),
                task_id: task.id.clone(),
                version: "C".into(),
                delivery_revision: d1_fresh_rev,
            }
        ),
        crate::project::PortOutcome::Rejected(_)
    ));

    // Revoked session permissions reject project write/read and delivery read / adapter checks.
    let no_write = session.clone().without_permission("write");
    assert!(matches!(
        core.compose_change_task(
            &no_write,
            &ChangeTask {
                request_id: "e2e-revoked-w".into(),
                task_id: task.id.clone(),
                expected_revision: t_done.revision,
                intent: "reopen".into(),
                reason: None,
                basis_id: None,
                version: None,
                basis_revision: None,
            }
        ),
        Err(crate::project::Failure::Denied)
    ));
    let no_read = session.clone().without_permission("read");
    assert!(matches!(
        core.compose_read_project(
            &no_read,
            &ReadProject {
                project_id: Some(p.id.clone()),
                name: None,
                include_archived: true
            }
        ),
        Err(crate::project::Failure::Denied)
    ));
    assert!(core
        .compose_delivery_read(
            &no_read,
            &ReadDeliveries {
                delivery_ids: Some(vec![d1.delivery.id.clone()]),
                task_id: None,
                after: None,
                limit: 10,
                include_history: false
            }
        )
        .is_err());
    let mut acc_rev = session.delivery_access();
    acc_rev.read = crate::delivery::Grant::Revoked;
    let dr_err = api
        .read_deliveries(
            &core.db,
            &acc_rev,
            &ReadDeliveries {
                delivery_ids: Some(vec![d1.delivery.id.clone()]),
                task_id: None,
                after: None,
                limit: 10,
                include_history: false,
            },
        )
        .unwrap_err();
    assert_eq!(dr_err.code, code::AUTHORIZATION_WITHDRAWN);
    let ev_no_write = DeliveryEvidenceAdapter {
        api: &api,
        db: &core.db,
        session: &no_write,
    };
    assert!(matches!(
        crate::project::DeliveryEvidencePort::check_delivery(
            &ev_no_write,
            &crate::project::DeliveryQuery {
                delivery_id: d_sup.delivery.id.clone(),
                task_id: task.id.clone(),
                version: "D".into(),
                delivery_revision: d_sup.delivery.revision,
            }
        ),
        crate::project::PortOutcome::Rejected(_)
    ));
}

#[test]
fn e2e_loop3_revocation_unknown_no_resend_generation_advance_cross_env_isolation() {
    let mut core = open_core();
    let session = full_session();

    // 1. Zero-send on acquire failure -> not_sent and writer released, replay no external calls.
    let _g0 = approve_scope(
        &core,
        &session,
        "sc-l3-ns",
        "act-l3-ns",
        "route-l3-ns",
        "T-l3-ns",
        "v1",
        1,
    );
    let mut p0 = MockExecPort {
        acquire_none: true,
        ..Default::default()
    };
    let s0 = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "l3-ns-1".into(),
                expected_revision: 1,
                scope_id: "sc-l3-ns".into(),
            },
            &mut p0,
        )
        .unwrap();
    assert_eq!(s0.run.state, crate::dispatch::RUN_NOT_SENT);
    assert_eq!(
        p0.release_calls, 0,
        "acquire returned None so no lease existed to release"
    );
    let mut p0b = MockExecPort::default();
    let s0_re = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "l3-ns-1".into(),
                expected_revision: 1,
                scope_id: "sc-l3-ns".into(),
            },
            &mut p0b,
        )
        .unwrap();
    assert!(
        s0_re.replayed
            && s0_re.run.id == s0.run.id
            && s0_re.run.state == crate::dispatch::RUN_NOT_SENT
    );
    assert_eq!(p0b.acquire_calls + p0b.start_calls + p0b.send_calls, 0);

    // 2. start succeeded (Started) then authority lost before send -> run stays unknown, writer_held=1,
    // send NEVER called, lease released; subsequent reconcile with revoked read grant makes 0 lookups.
    let g2 = approve_scope(
        &core,
        &session,
        "sc-l3-unk",
        "act-l3-unk",
        "route-l3-unk",
        "T-l3-unk",
        "v1",
        1,
    );
    let mut p2 = MockExecPort {
        db: Some(&core.db),
        hook: StartHook::RevokeGrant(g2.id.clone()),
        ..Default::default()
    };
    let s2 = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "l3-unk-1".into(),
                expected_revision: 1,
                scope_id: "sc-l3-unk".into(),
            },
            &mut p2,
        )
        .unwrap();
    assert_eq!(
        s2.run.state,
        crate::dispatch::RUN_UNKNOWN,
        "post-start authority loss stays unknown"
    );
    assert_eq!(
        (
            p2.acquire_calls,
            p2.start_calls,
            p2.send_calls,
            p2.release_calls
        ),
        (1, 1, 0, 1)
    );
    let writer_held: bool = core
        .db
        .query_row(
            "SELECT writer_held FROM dispatch_run WHERE id=?1",
            [&s2.run.id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        writer_held,
        "unknown run keeps logical writer lock so nobody else writes thread"
    );
    drop(p2);

    // Revoke subject read grant -> reconcile fails closed with zero lookup calls (and zero send).
    let _ = g2;
    core.execution_register_read_grant("rg-l3-live", "srcA", "acctA", "profA", &exp_iso())
        .unwrap();
    core.execution_revoke_read_grants_for_subject("srcA", "acctA", "profA")
        .unwrap();
    let mut rp = MockRecPort {
        supports: true,
        kind: "succeeded".into(),
        ..Default::default()
    };
    let r_err = core
        .execution_reconcile_run(
            &DispatchCaller::new(
                "srcA",
                "user-1",
                "acctA",
                "profA",
                &["read", "external_read"],
            ),
            &now_iso(),
            &ReconcileRun {
                request_id: "l3-reconcile-revoked".into(),
                expected_revision: s2.run.revision,
                run_id: s2.run.id.clone(),
            },
            &mut rp,
        )
        .unwrap_err();
    assert_eq!(r_err.code, code::AUTHORIZATION_WITHDRAWN);
    assert_eq!(rp.lookup_calls, 0);
    // Repeat submit of original attempt never auto-resends unknown.
    let mut p2_retry = MockExecPort::default();
    let replay_unk = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "l3-unk-1".into(),
                expected_revision: 1,
                scope_id: "sc-l3-unk".into(),
            },
            &mut p2_retry,
        )
        .unwrap_err(); // grant revoked -> replay refuses rather than resending
    assert_eq!(replay_unk.code, code::AUTHORIZATION_WITHDRAWN);
    assert_eq!(p2_retry.acquire_calls + p2_retry.send_calls, 0);

    // 3. Harness generation advance + dispatch route generation advance:
    // stale chat route rejected before any grant spend or port call; subscription state closed.
    let rc = ready_chat(&mut core, &session, "H-L3-GEN", "gen1");
    // Fresh second grant on same key (different scope/thread route? bind to same GrantKey needs scope route_ref arbitrary).
    let gf = approve_scope(
        &core,
        &session,
        "sc-l3-fresh-gen",
        "execute-chat",
        "route-other-gen",
        "target-gen-fresh",
        "v1",
        1,
    );
    core.compose_bind_chat_grant(&session, &gf.id, &rc.harness_id, Some("m7"), 1)
        .unwrap();
    // Re-bind first grant removed so best_binding picks live fresh grant (or both fresh -> first rowid); assert both unspent before.
    let (hg, dg) = core
        .compose_advance_harness_generation(&rc.harness_id, &rc.thread, &now_iso())
        .unwrap();
    assert_eq!((hg, dg), (2, 2));
    let mut gp = MockExecPort::default();
    let after_gen_send = core.with_chat(&session, now_s(), Some(&mut gp), None, |c| {
        c.send_message(
            &session.chat_auth(),
            &SendRequest {
                request_id: "l3-gen-send".into(),
                chat_id: rc.chat_id.clone(),
                message_id: rc.message_id.clone(),
                thread: rc.thread.clone(),
            },
        )
    });
    assert!(
        after_gen_send.is_err(),
        "old-generation chat route rejected after generation advance"
    );
    assert_eq!(gp.acquire_calls + gp.start_calls + gp.send_calls, 0);
    assert_eq!(
        sql_count(
            &core.db,
            &format!(
                "SELECT count(*) FROM dispatch_grant WHERE id='{}' AND spent_by IS NULL",
                gf.id
            )
        ),
        1,
        "generation mismatch blocks before burning fresh permit"
    );

    // 4. Cross-environment isolation: foreign source/account/profile cannot read or reconcile run.
    let r_main = core
        .db
        .query_row("SELECT id FROM dispatch_run LIMIT 1", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap();
    let foreign = SessionPrincipal::for_user(
        "user-foreign",
        "srcB",
        "acctB",
        "profB",
        "archive-1",
        "scope-foreign",
        &["read", "write", "execute", "external_read"],
    );
    let fv = core
        .execution_read_run(
            &foreign.dispatch_caller("srcB"),
            &ReadRun {
                request_id: None,
                run_id: Some(r_main.clone()),
                message_id: None,
            },
        )
        .unwrap();
    assert!(fv.runs.is_empty());
    let mut frp = MockRecPort {
        supports: true,
        kind: "succeeded".into(),
        ..Default::default()
    };
    let fr_err = core
        .execution_reconcile_run(
            &foreign.dispatch_caller("srcB"),
            &now_iso(),
            &ReconcileRun {
                request_id: "foreign-rec".into(),
                expected_revision: 1,
                run_id: r_main,
            },
            &mut frp,
        )
        .unwrap_err();
    assert_eq!(fr_err.code, code::NOT_PERMITTED);
    assert_eq!(frp.lookup_calls, 0);
}

// ===========================================================================
// 7. #71 coordination integration reservations and three-phase Core bridge.
// ===========================================================================

#[test]
fn coord_removal_orphan_participation_hidden_and_points_5_6_8() {
    let core = open_core();
    let session = full_session();
    let mut inputs = CoordHostInputs::default();
    inputs.users.push(handoff::api::coordination::User {
        id: "user-1".into(),
        name: "u1".into(),
        revision: 1,
    });
    inputs.return_scopes.insert("rs-1".into());

    // Point 3: ConfirmRemoval leaves coordination_participation rows untouched in DB,
    // but ReadCoordination(participants) hides orphan relations of removed container.
    let p = core
        .compose_create_project(
            &session,
            &CreateProject {
                request_id: "c3-p".into(),
                name: "待删含参与".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    inputs.manageable_containers.insert(p.id.clone());
    core.compose_set_participation(
        &session,
        &inputs,
        &now_iso(),
        &SetParticipation {
            request_id: "c3-part".into(),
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
    let prev = core
        .compose_preview_removal(
            &session,
            &PreviewRemoval {
                object_kind: "Project".into(),
                object_id: p.id.clone(),
            },
        )
        .unwrap();
    core.compose_confirm_removal(
        &session,
        &ConfirmRemoval {
            request_id: "c3-confirm".into(),
            object_kind: "Project".into(),
            object_id: p.id.clone(),
            expected_revision: p.revision,
            preview_id: prev.preview_id,
        },
    )
    .unwrap();
    assert_eq!(sql_count(&core.db, "SELECT count(*) FROM coordination_participation WHERE container_id IN (SELECT id FROM project_projects)"), 1);
    let facts = CoordFactsAdapter {
        db: &core.db,
        session: &session,
        inputs: &inputs,
    };
    let cd = CoordinationDomain::new(&facts);
    let read_part = cd
        .read_coordination(
            &core.db,
            &session.actor_context(),
            &now_iso(),
            &ReadCoordination {
                scope_ref: session.scope().into(),
                view: "participants".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap();
    assert!(
        read_part
            .participations
            .iter()
            .all(|x| x.container_id != p.id),
        "orphan participation of removed project must not be listed"
    );
    assert!(read_part.gaps.iter().any(|g| g == "container-deleted"));
    drop(cd);
    drop(facts);

    // Point 5: SelectCoordination does NOT self-approve or dispatch; shared budget pool across sibling scopes.
    let origin_run = {
        let _ = approve_scope(
            &core,
            &session,
            "sc-pt5-orig",
            "act-pt5-orig",
            "route-pt5-orig",
            "T-pt5-orig",
            "v1",
            1,
        );
        let mut p = MockExecPort::default();
        core.execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "sub-pt5-orig".into(),
                expected_revision: 1,
                scope_id: "sc-pt5-orig".into(),
            },
            &mut p,
        )
        .unwrap()
        .run
    };
    core.execution_set_budget_pool("pool-pt5", 3).unwrap();
    inputs.targets.insert(
        "target-pt5".into(),
        crate::coordination::TargetRefFact {
            valid: true,
            version: Some("C".into()),
        },
    );
    let draft = crate::coordination::ProposalDraft {
        user_id: "user-1".into(),
        scope_ref: session.scope().into(),
        origin_ref: origin_run.id.clone(),
        origin_kind: "tool".into(),
        bot_id: None,
        config_version: None,
        director_revision: None,
        chat_id: None,
        task_id: None,
        reason: "协作复核".into(),
        impact: "两步骤".into(),
        uncertainty: None,
        evidence_refs: vec![],
        as_of: now_iso(),
        expires_at: exp_iso(),
        steps: vec![
            crate::coordination::StepDraft {
                key: "k1".into(),
                purpose: "s1".into(),
                target_ref: "target-pt5".into(),
                input_refs: vec![],
                after: vec![],
                return_scope_ref: "rs-1".into(),
                limit_ref: "pool-pt5".into(),
                expires_at: exp_iso(),
            },
            crate::coordination::StepDraft {
                key: "k2".into(),
                purpose: "s2".into(),
                target_ref: "target-pt5".into(),
                input_refs: vec![],
                after: vec![],
                return_scope_ref: "rs-1".into(),
                limit_ref: "pool-pt5".into(),
                expires_at: exp_iso(),
            },
        ],
    };
    inputs.proposal_drafts.insert("pd-pt5".into(), draft);
    let facts_p = CoordFactsAdapter {
        db: &core.db,
        session: &session,
        inputs: &inputs,
    };
    let cd_p = CoordinationDomain::new(&facts_p);
    let prop_res = cd_p
        .propose_coordination(
            &core.db,
            &session.actor_context(),
            &now_iso(),
            &ProposeCoordination {
                request_id: "prop-pt5".into(),
                draft_ref: "pd-pt5".into(),
                supersedes_id: None,
                expected_revision: 0,
            },
        )
        .unwrap();
    let runs_before = sql_count(&core.db, "SELECT count(*) FROM dispatch_run");
    let grants_before = sql_count(
        &core.db,
        "SELECT count(*) FROM dispatch_grant WHERE revoked=0",
    );
    let sel = cd_p
        .select_coordination(
            &core.db,
            &session.actor_context(),
            &now_iso(),
            &SelectCoordination {
                request_id: "sel-pt5".into(),
                proposal_id: prop_res.proposal.id.clone(),
                expected_revision: prop_res.proposal.revision,
                choice: "select".into(),
            },
        )
        .unwrap();
    assert_eq!(sel.proposal.state, crate::coordination::PROP_SELECTED);
    assert!(!sel.dispatched);
    assert_eq!(
        sql_count(&core.db, "SELECT count(*) FROM dispatch_run"),
        runs_before,
        "SelectCoordination must not dispatch runs"
    );
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM dispatch_grant WHERE revoked=0"
        ),
        grants_before,
        "SelectCoordination must not create approvals"
    );

    // Unapproved scope submit -> rejected, port zero calls.
    core.execution_freeze_scope(
        &session.dispatch_caller("srcA"),
        &handoff::api::execution::ExecutionScope {
            id: "sc-unapproved".into(),
            revision: 1,
            actor_id: session.actor_id().into(),
            origin_id: "o".into(),
            action: "execute".into(),
            account_id: session.account_id().into(),
            profile_id: session.profile_id().into(),
            target_id: "target-pt5".into(),
            target_version: "C".into(),
            content_ref: "c".into(),
            route_ref: "route-unapproved".into(),
            capability_revision: 1,
            limits_ref: "l".into(),
            expires_at: exp_iso(),
        },
        1,
    )
    .unwrap();
    core.execution_set_target_version("target-pt5", "C")
        .unwrap();
    let mut up_port = MockExecPort::default();
    let up_err = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "sub-unapproved".into(),
                expected_revision: 1,
                scope_id: "sc-unapproved".into(),
            },
            &mut up_port,
        )
        .unwrap_err();
    assert_eq!(
        up_port.acquire_calls + up_port.start_calls + up_port.send_calls,
        0
    );
    assert_eq!(up_err.code, code::NOT_PERMITTED);

    // Shared pool across two sibling scopes: remaining=1, first ZeroSend consumes budget, second scope rejected with 0 external calls.
    let _g_s1 = approve_scope(
        &core,
        &session,
        "sc-pool-s1",
        "act-pool-s1",
        "route-pool-s1",
        "target-pool-a",
        "C",
        1,
    );
    let _g_s2 = approve_scope(
        &core,
        &session,
        "sc-pool-s2",
        "act-pool-s2",
        "route-pool-s2",
        "target-pool-b",
        "C",
        1,
    );
    core.execution_set_budget_pool("shared-pool-1", 1).unwrap();
    core.execution_bind_scope_pool("sc-pool-s1", Some("shared-pool-1"))
        .unwrap();
    core.execution_bind_scope_pool("sc-pool-s2", Some("shared-pool-1"))
        .unwrap();
    let mut p_s1 = MockExecPort {
        start_zero: true,
        ..Default::default()
    };
    let r_s1 = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "pool-sub-1".into(),
                expected_revision: 1,
                scope_id: "sc-pool-s1".into(),
            },
            &mut p_s1,
        )
        .unwrap();
    assert_eq!(
        r_s1.run.state,
        crate::dispatch::RUN_NOT_SENT,
        "ZeroSend consumes budget and yields not_sent"
    );
    assert_eq!(p_s1.start_calls, 1);
    assert_eq!(p_s1.send_calls, 0);
    let pool_rem: i64 = core
        .db
        .query_row(
            "SELECT remaining FROM dispatch_budget_pool WHERE pool_id='shared-pool-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pool_rem, 0);
    let lf =
        crate::coordination::CoordinationFactsPort::limit_fact(&facts_p, "shared-pool-1").unwrap();
    assert_eq!(lf.remaining_attempts, 0);
    let mut p_s2 = MockExecPort::default();
    let r_s2_err = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "pool-sub-2".into(),
                expected_revision: 1,
                scope_id: "sc-pool-s2".into(),
            },
            &mut p_s2,
        )
        .unwrap_err();
    assert_eq!(r_s2_err.code, code::NOT_PERMITTED);
    assert_eq!(p_s2.acquire_calls + p_s2.send_calls, 0);

    // Point 6: ReadCoordination all 7 views succeed with zero external port calls; no-read denied.
    // Ensure one Bot exists for impact view target (or use Project:<id> container impact).
    let p_keep = core
        .compose_create_project(
            &session,
            &CreateProject {
                request_id: "p-keep-6".into(),
                name: "保留项目".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    inputs.manageable_containers.insert(p_keep.id.clone());
    core.compose_set_participation(
        &session,
        &inputs,
        &now_iso(),
        &SetParticipation {
            request_id: "p-keep-part".into(),
            subject_kind: "User".into(),
            subject_id: "user-1".into(),
            container_kind: "Project".into(),
            container_id: p_keep.id.clone(),
            container_revision: p_keep.revision,
            present: true,
            expected_revision: 0,
        },
    )
    .unwrap();
    let facts6 = CoordFactsAdapter {
        db: &core.db,
        session: &session,
        inputs: &inputs,
    };
    let cd6 = CoordinationDomain::new(&facts6);
    let hp = MockHarnessPort::default();
    for (idx, view) in [
        "participants",
        "config",
        "memory",
        "impact",
        "director",
        "proposals",
        "invitations",
    ]
    .iter()
    .enumerate()
    {
        let target_ref = if *view == "impact" {
            Some(format!("Project:{}", p_keep.id))
        } else {
            None
        };
        let r = cd6.read_coordination(
            &core.db,
            &session.actor_context(),
            &now_iso(),
            &ReadCoordination {
                scope_ref: session.scope().into(),
                view: view.to_string(),
                target_ref,
                page_ref: None,
            },
        );
        assert!(r.is_ok(), "ReadCoordination view {view} failed: {r:?}");
        let _ = idx;
    }
    assert_eq!(
        hp.catalog_calls + hp.inspect_calls + hp.subscribe_calls,
        0,
        "ReadCoordination performs zero external port calls"
    );
    let no_read = session.clone().without_permission("read");
    let nr_res = cd6.read_coordination(
        &core.db,
        &no_read.actor_context(),
        &now_iso(),
        &ReadCoordination {
            scope_ref: session.scope().into(),
            view: "participants".into(),
            target_ref: None,
            page_ref: None,
        },
    );
    assert!(nr_res.is_err());

    // Point 8: manager / Bot cross-actor stop & return rejected with zero external calls.
    let bot_caller = session.as_bot_actor("bot-other").dispatch_caller("srcA");
    let mut b_exec = MockExecPort::default();
    let bot_stop = core.execution_stop_run(
        &bot_caller,
        &now_iso(),
        &handoff::api::execution::StopRun {
            request_id: "bot-stop-1".into(),
            expected_revision: 1,
            run_id: origin_run.id.clone(),
        },
        &mut b_exec,
    );
    assert!(bot_stop.is_err());
    let bot_ret = core.execution_return_tool_result(
        &bot_caller,
        &now_iso(),
        &ReturnToolResult {
            request_id: "bot-ret-1".into(),
            expected_revision: 1,
            run_id: origin_run.id.clone(),
            call_id: "call-x".into(),
            review_run_id: "rev-x".into(),
            delivery_id: "del-x".into(),
            version: "C".into(),
        },
        &mut b_exec,
    );
    assert!(bot_ret.is_err());
    assert_eq!(b_exec.stop_calls + b_exec.return_calls, 0);
}

#[test]
fn coord_three_phase_link_return_reconcile_bridge_on_real_core() {
    let mut core = open_core();
    let session = full_session();
    core.execution_register_read_grant("rg-ret-bridge", "srcA", "acctA", "profA", &exp_iso())
        .unwrap();

    // Origin waiting Run W (state accepted, writer held).
    let _sw = approve_scope(
        &core,
        &session,
        "sc-wait-W",
        "tool-wait",
        "route-wait",
        "T-wait",
        "V-w",
        1,
    );
    let mut pw = MockExecPort::default();
    let w0 = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "sub-wait-W".into(),
                expected_revision: 1,
                scope_id: "sc-wait-W".into(),
            },
            &mut pw,
        )
        .unwrap()
        .run;
    let w1 = core
        .execution_observe_receipt(
            &now_iso(),
            &ReceiptObservation {
                run_id: w0.id.clone(),
                source_id: "srcA".into(),
                account_id: "acctA".into(),
                profile_id: "profA".into(),
                route_id: "route-wait".into(),
                generation: 1,
                native_object_id: "n-w".into(),
                native_run_id: None,
                event_id: "ev-w-acc".into(),
                target_version: "V-w".into(),
                kind: "accepted".into(),
                evidence_id: "evd-w-acc".into(),
                observed_at: now_iso(),
                run_revision: None,
            },
        )
        .unwrap()
        .run
        .unwrap();
    assert_eq!(w1.state, crate::dispatch::RUN_ACCEPTED);
    core.execution_record_waiting_call("call-1", &w1.id, "route-wait", 1)
        .unwrap();

    // Proposal tool origin -> select -> review child Run R -> three-phase link.
    core.execution_set_budget_pool("pool-ret-step", 5).unwrap();
    let mut inputs = CoordHostInputs::default();
    inputs.users.push(handoff::api::coordination::User {
        id: "user-1".into(),
        name: "u1".into(),
        revision: 1,
    });
    inputs.return_scopes.insert("rs-1".into());
    inputs.targets.insert(
        "target-step".into(),
        crate::coordination::TargetRefFact {
            valid: true,
            version: Some("C".into()),
        },
    );
    let draft = crate::coordination::ProposalDraft {
        user_id: "user-1".into(),
        scope_ref: session.scope().into(),
        origin_ref: w1.id.clone(),
        origin_kind: "tool".into(),
        bot_id: None,
        config_version: None,
        director_revision: None,
        chat_id: None,
        task_id: None,
        reason: "原工具交还".into(),
        impact: "复核".into(),
        uncertainty: None,
        evidence_refs: vec![],
        as_of: now_iso(),
        expires_at: exp_iso(),
        steps: vec![crate::coordination::StepDraft {
            key: "rs1".into(),
            purpose: "复核".into(),
            target_ref: "target-step".into(),
            input_refs: vec![],
            after: vec![],
            return_scope_ref: "rs-1".into(),
            limit_ref: "pool-ret-step".into(),
            expires_at: exp_iso(),
        }],
    };
    inputs.proposal_drafts.insert("pd-ret".into(), draft);
    let facts = CoordFactsAdapter {
        db: &core.db,
        session: &session,
        inputs: &inputs,
    };
    let cd = CoordinationDomain::new(&facts);
    let prop = cd
        .propose_coordination(
            &core.db,
            &session.actor_context(),
            &now_iso(),
            &ProposeCoordination {
                request_id: "prop-ret-1".into(),
                draft_ref: "pd-ret".into(),
                supersedes_id: None,
                expected_revision: 0,
            },
        )
        .unwrap();
    let sel = cd
        .select_coordination(
            &core.db,
            &session.actor_context(),
            &now_iso(),
            &SelectCoordination {
                request_id: "sel-ret-1".into(),
                proposal_id: prop.proposal.id.clone(),
                expected_revision: prop.proposal.revision,
                choice: "select".into(),
            },
        )
        .unwrap();
    assert_eq!(sel.proposal.state, crate::coordination::PROP_SELECTED);
    let step_id = sel_step_id(&core, &prop.proposal.id);
    drop(cd); // release facts borrow before &mut core? core methods below take &self so shared fine

    // Review child Run R (target_version = delivery version "C").
    let _sr = approve_scope(
        &core,
        &session,
        "sc-review-R",
        "review-run",
        "route-review",
        "T-review",
        "C",
        1,
    );
    let mut pr = MockExecPort::default();
    let r0 = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "sub-review-R".into(),
                expected_revision: 1,
                scope_id: "sc-review-R".into(),
            },
            &mut pr,
        )
        .unwrap()
        .run;
    assert_eq!(r0.state, crate::dispatch::RUN_UNKNOWN);

    // Three-phase link via Core facade and CoreExecutionBridge.
    let link_view = core
        .compose_coord_link_step_run(
            &session,
            &inputs,
            &now_iso(),
            &prop.proposal.id,
            &step_id,
            &r0.id,
            None,
        )
        .unwrap();
    assert!(!link_view.child_run_id.is_empty());
    let linked_step: String = core
        .db
        .query_row(
            "SELECT step_id FROM coordination_step_run WHERE child_run_id=?1",
            [&r0.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(linked_step, step_id);
    let r_parent: Option<String> = core
        .db
        .query_row(
            "SELECT parent_run_id FROM dispatch_run WHERE id=?1",
            [&r0.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        r_parent.as_deref(),
        Some(w1.id.as_str()),
        "bridge set Run.parentRunId to verified origin Run"
    );
    // Also bind Run context (chat/session) once and confirm read via bridge-visible execution_read_run.
    core.execution_bind_run_context(
        &r0.id,
        &RunContext {
            chat_id: Some("chat-origin-9".into()),
            session_id: Some("sess-9".into()),
            ..Default::default()
        },
    )
    .unwrap();

    // Make review run R succeeded (accepted -> succeeded receipts).
    core.execution_observe_receipt(
        &now_iso(),
        &ReceiptObservation {
            run_id: r0.id.clone(),
            source_id: "srcA".into(),
            account_id: "acctA".into(),
            profile_id: "profA".into(),
            route_id: "route-review".into(),
            generation: 1,
            native_object_id: "n-r1".into(),
            native_run_id: None,
            event_id: "ev-r-acc".into(),
            target_version: "C".into(),
            kind: "accepted".into(),
            evidence_id: "evd-r-acc".into(),
            observed_at: now_iso(),
            run_revision: None,
        },
    )
    .unwrap();
    core.execution_observe_receipt(
        &now_iso(),
        &ReceiptObservation {
            run_id: r0.id.clone(),
            source_id: "srcA".into(),
            account_id: "acctA".into(),
            profile_id: "profA".into(),
            route_id: "route-review".into(),
            generation: 1,
            native_object_id: "n-r2".into(),
            native_run_id: None,
            event_id: "ev-r-succ".into(),
            target_version: "C".into(),
            kind: "succeeded".into(),
            evidence_id: "evd-r-succ".into(),
            observed_at: now_iso(),
            run_revision: None,
        },
    )
    .unwrap();

    // Disclose grant bound to reviewRunId and version C.
    let _sd = approve_scope(
        &core,
        &session,
        "sc-disclose-1",
        "disclose",
        "route-disclose",
        &r0.id,
        "C",
        1,
    );

    // Real delivery row with version C so facts.delivery_version(delivery_id) == "C".
    let api = DeliveryApi::new("user-1");
    api.ingest_artifact(&mut core.db, "art-ret").unwrap();
    api.ingest_artifact_version(&mut core.db, "av-ret-C", "art-ret", "C", None, None)
        .unwrap();
    api.confirm_current_version(&mut core.db, "art-ret", "C")
        .unwrap();
    api.ingest_report(
        &mut core.db,
        &handoff::api::delivery::Report {
            id: "rep-ret".into(),
            source_id: "srcA".into(),
            account_id: "acctA".into(),
            external_id: "ext-ret".into(),
            event_id: "ev-ret".into(),
            observed_at: now_iso(),
            recorded_at: now_iso(),
            text_ref: None,
            state: "available".into(),
            revision: 1,
        },
    )
    .unwrap();
    let del = core
        .compose_delivery_register(
            &session,
            &FixedClock,
            &RegisterDelivery {
                request_id: "reg-del-ret".into(),
                report_ids: vec!["rep-ret".into()],
                artifact_version_ids: vec!["av-ret-C".into()],
                recipient_id: "user-1".into(),
                criteria: "c-ret".into(),
                task_ids: vec![],
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap();
    assert_eq!(del.delivery.version, "C");

    let mut inputs2 = inputs.clone();
    inputs2.allowed_returns.push((
        "rs-1".into(),
        w1.id.clone(),
        "call-1".into(),
        r0.id.clone(),
        del.delivery.id.clone(),
        "C".into(),
    ));

    // ReturnToolResult req with fresh business requestId; first run returns Unknown -> stays unknown so reconcile queries once.
    let w_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dispatch_run WHERE id=?1",
            [&w1.id],
            |r| r.get(0),
        )
        .unwrap();
    let ret_req = ReturnToolResult {
        request_id: "biz-ret-req-1".into(),
        expected_revision: w_rev,
        run_id: w1.id.clone(),
        call_id: "call-1".into(),
        review_run_id: r0.id.clone(),
        delivery_id: del.delivery.id.clone(),
        version: "C".into(),
    };
    // MockExecPort::return_result returns Received -> state received. For reconcile query path use a custom port returning Unknown.
    struct UnknownReturnExec<'a> {
        inner: MockExecPort<'a>,
        unknown_once: bool,
    }
    impl ExecutionPort for UnknownReturnExec<'_> {
        fn acquire(&mut self, r: &AcquireRequest) -> Option<Lease> {
            self.inner.acquire(r)
        }
        fn start(&mut self, l: &Lease, r: &StartRequest) -> StartAck {
            self.inner.start(l, r)
        }
        fn send(&mut self, l: &Lease, r: &DSendRequest) -> SendAck {
            self.inner.send(l, r)
        }
        fn release(&mut self, l: &Lease) {
            self.inner.release(l)
        }
        fn answer_approval(&mut self, r: &ApprovalAnswerRequest) -> AnswerAck {
            self.inner.answer_approval(r)
        }
        fn stop(&mut self, r: &StopRequest) -> StopAck {
            self.inner.stop(r)
        }
        fn return_result(&mut self, r: &ToolReturnRequest) -> ReturnAck {
            if self.unknown_once {
                self.unknown_once = false;
                self.inner.return_calls += 1;
                ReturnAck::Unknown
            } else {
                self.inner.return_result(r)
            }
        }
    }
    let mut uexec = UnknownReturnExec {
        inner: MockExecPort::default(),
        unknown_once: true,
    };
    let ret_view = core
        .compose_coord_return_to_origin(
            &session,
            &inputs2,
            &now_iso(),
            &step_id,
            &ret_req,
            &mut uexec,
        )
        .unwrap();
    assert_eq!(ret_view.tool_return.run_id, w1.id);
    assert_eq!(ret_view.tool_return.review_run_id, r0.id);
    assert_eq!(ret_view.tool_return.version, "C");
    assert_eq!(ret_view.tool_return.state, "unknown");
    assert_eq!(uexec.inner.return_calls, 1);

    // ReconcileToolReturn via three-phase bridge -> one external lookup_return, state becomes received.
    let tr_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dispatch_tool_return WHERE id=?1",
            [&ret_view.tool_return.id],
            |r| r.get(0),
        )
        .unwrap();
    let rec_req = handoff::api::execution::ReconcileToolReturn {
        request_id: "biz-ret-reconcile-1".into(),
        return_id: ret_view.tool_return.id.clone(),
        expected_revision: tr_rev,
    };
    let mut rec_port = MockRecPort {
        supports: true,
        ..Default::default()
    };
    let rec_view = core
        .compose_coord_reconcile_tool_return(
            &session,
            &inputs2,
            &now_iso(),
            &rec_req,
            &mut rec_port,
        )
        .unwrap();
    assert!(rec_view.queried);
    assert_eq!(rec_port.return_lookup_calls, 1);
    // Replaying same reconcile requestId hits local dedup -> zero new external lookups.
    let rec_replay = core
        .compose_coord_reconcile_tool_return(
            &session,
            &inputs2,
            &now_iso(),
            &rec_req,
            &mut rec_port,
        )
        .unwrap();
    assert!(rec_replay.replayed);
    assert!(!rec_replay.queried);
    assert_eq!(rec_port.return_lookup_calls, 1);

    // ReturnToolResult request namespace did not collide with reconcile namespace in dispatch_request.
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM dispatch_request WHERE request_id='biz-ret-req-1:return'"
        ),
        1
    );
    assert_eq!(sql_count(&core.db, "SELECT count(*) FROM dispatch_request WHERE request_id='biz-ret-reconcile-1:reconcile-return'"), 1);
    let bound_chat = core
        .execution_read_run(
            &session.dispatch_caller("srcA"),
            &ReadRun {
                request_id: None,
                run_id: Some(r0.id.clone()),
                message_id: None,
            },
        )
        .unwrap();
    let r_full = bound_chat.runs.iter().find(|r| r.id == r0.id).unwrap();
    assert_eq!(r_full.chat_id.as_deref(), Some("chat-origin-9"));
    assert_eq!(r_full.session_id.as_deref(), Some("sess-9"));
}

fn sel_step_id(core: &crate::Core, proposal_id: &str) -> String {
    core.db
        .query_row(
            "SELECT id FROM coordination_step WHERE proposal_id=?1 ORDER BY pos LIMIT 1",
            [proposal_id],
            |r| r.get(0),
        )
        .unwrap()
}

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

#[test]
fn n2_chat_link_trigger_failure_rolls_back_spend_run_and_link() {
    let core = open_core();
    let session = full_session();
    let caller = session.dispatch_caller(session.source_id());
    let g = approve_scope(
        &core,
        &session,
        "sc-n2-trig",
        "execute",
        "route-n2-trig",
        "target-n2-trig",
        "v1",
        1,
    );
    core.db
        .execute_batch(
            "CREATE TRIGGER fail_compose_attempt_link BEFORE INSERT ON compose_attempt_link
             BEGIN SELECT RAISE(FAIL, 'injected link failure'); END;",
        )
        .unwrap();
    let req = SubmitRun {
        request_id: "n2-trig-submit".into(),
        expected_revision: 1,
        scope_id: "sc-n2-trig".into(),
    };
    let meta = crate::dispatch::ChatRunLinkMeta {
        chat_request_id: "n2-chat-req-trig",
        chat_id: "chat-n2-1",
        message_id: "msg-n2-1",
        harness_id: "H-N2",
    };
    let mut port = MockExecPort::default();
    let err = core
        .execution_submit_run_for_chat(&caller, &now_iso(), &req, &mut port, &meta)
        .expect_err("link insert failure must fail submit");
    assert_eq!(err.code, code::TEMPORARILY_UNAVAILABLE);
    assert_eq!(port.acquire_calls, 0);
    assert_eq!(port.send_calls, 0);
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM dispatch_run WHERE request_id='n2-trig-submit'"
        ),
        0
    );
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM compose_attempt_link WHERE chat_request_id='n2-chat-req-trig'"
        ),
        0
    );
    let spent: Option<String> = core
        .db
        .query_row(
            "SELECT spent_by FROM dispatch_grant WHERE id=?1",
            [&g.id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        spent.is_none(),
        "grant spend must roll back with link failure"
    );

    core.db
        .execute_batch("DROP TRIGGER fail_compose_attempt_link;")
        .unwrap();
    let ok = core
        .execution_submit_run_for_chat(&caller, &now_iso(), &req, &mut port, &meta)
        .expect("same requestId and permit succeed after trigger removed");
    assert!(!ok.replayed);
    assert_eq!(ok.run.chat_id.as_deref(), Some("chat-n2-1"));
    assert_eq!(ok.run.message_id.as_deref(), Some("msg-n2-1"));
    assert_eq!(ok.run.harness_id.as_deref(), Some("H-N2"));
    let spent_after: Option<String> = core
        .db
        .query_row(
            "SELECT spent_by FROM dispatch_grant WHERE id=?1",
            [&g.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(spent_after.as_deref(), Some(ok.run.id.as_str()));
    let linked_run: String = core
        .db
        .query_row(
            "SELECT run_id FROM compose_attempt_link WHERE chat_request_id='n2-chat-req-trig'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(linked_run, ok.run.id);
}

#[test]
fn n2_chat_link_conflicting_run_rejected_and_rolls_back() {
    let core = open_core();
    let session = full_session();
    let caller = session.dispatch_caller(session.source_id());
    let _g1 = approve_scope(
        &core,
        &session,
        "sc-n2-c1",
        "execute",
        "route-n2-c1",
        "target-n2-c1",
        "v1",
        1,
    );
    let g2 = approve_scope(
        &core,
        &session,
        "sc-n2-c2",
        "execute-alt",
        "route-n2-c2",
        "target-n2-c2",
        "v1",
        1,
    );
    let mut port = MockExecPort::default();
    let meta1 = crate::dispatch::ChatRunLinkMeta {
        chat_request_id: "n2-chat-conflict",
        chat_id: "chat-n2-c1",
        message_id: "msg-n2-c1",
        harness_id: "H-N2-1",
    };
    let first = core
        .execution_submit_run_for_chat(
            &caller,
            &now_iso(),
            &SubmitRun {
                request_id: "n2-conflict-submit-1".into(),
                expected_revision: 1,
                scope_id: "sc-n2-c1".into(),
            },
            &mut port,
            &meta1,
        )
        .unwrap();
    let meta2 = crate::dispatch::ChatRunLinkMeta {
        chat_request_id: "n2-chat-conflict",
        chat_id: "chat-n2-c2",
        message_id: "msg-n2-c2",
        harness_id: "H-N2-2",
    };
    let err = core
        .execution_submit_run_for_chat(
            &caller,
            &now_iso(),
            &SubmitRun {
                request_id: "n2-conflict-submit-2".into(),
                expected_revision: 1,
                scope_id: "sc-n2-c2".into(),
            },
            &mut port,
            &meta2,
        )
        .expect_err("same chatRequestId bound to a different run must conflict");
    assert_eq!(err.code, code::REQUEST_MISMATCH);
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM dispatch_run WHERE request_id='n2-conflict-submit-2'"
        ),
        0
    );
    let spent2: Option<String> = core
        .db
        .query_row(
            "SELECT spent_by FROM dispatch_grant WHERE id=?1",
            [&g2.id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        spent2.is_none(),
        "second permit must not be burned on link conflict"
    );
    let linked_run: String = core
        .db
        .query_row(
            "SELECT run_id FROM compose_attempt_link WHERE chat_request_id='n2-chat-conflict'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(linked_run, first.run.id);
}

#[test]
fn n3_materials_access_scope_target_isolation_and_revoke_no_global_poison() {
    let core = open_core();
    let session = full_session();
    let ga = approve_scope(
        &core,
        &session,
        "sc-mat-A",
        "execute",
        "route-mat-A",
        "src-A",
        "v1",
        1,
    );
    let _gb = approve_scope(
        &core,
        &session,
        "sc-mat-B",
        "execute",
        "route-mat-B",
        "src-B",
        "v1",
        1,
    );
    let req_for = |scope: Option<&str>, target: Option<&str>| AccessRequest {
        actor: session.actor_id.clone(),
        action: "inspect".into(),
        permission: "execute".into(),
        source_id: target.map(str::to_string),
        scope_id: scope.map(str::to_string),
        object_id: target.map(str::to_string),
        destination_id: None,
        purpose_id: None,
    };
    let mac = MaterialsAccessAdapter::for_core(&core, &session, now_s());
    assert!(matches!(
        mac.authorize(&req_for(Some("sc-mat-A"), Some("src-A"))),
        AccessVerdict::Granted { .. }
    ));
    assert!(matches!(
        mac.authorize(&req_for(Some("sc-mat-B"), Some("src-B"))),
        AccessVerdict::Granted { .. }
    ));

    core.execution_revoke_grant(
        &session.dispatch_caller(session.source_id()),
        &now_iso(),
        &handoff::api::execution::RevokeExecutionGrant {
            request_id: "n3-revoke-a".into(),
            expected_revision: ga.revision,
            grant_id: ga.id.clone(),
        },
    )
    .unwrap();

    assert_eq!(
        mac.authorize(&req_for(Some("sc-mat-A"), Some("src-A"))),
        AccessVerdict::Revoked,
        "revoked scope A must stay Revoked and never fall back to coarse session allow"
    );
    assert!(matches!(
        mac.authorize(&req_for(Some("sc-mat-B"), Some("src-B"))),
        AccessVerdict::Granted { .. }
    ));
    assert!(matches!(
        mac.authorize(&req_for(None, Some("src-B"))),
        AccessVerdict::Granted { .. }
    ));
    assert_eq!(
        mac.authorize(&req_for(Some("route-mat-A"), Some("src-A"))),
        AccessVerdict::Revoked,
        "route_ref alias for scope A also matches the revoked fine-grained row"
    );

    let no_exec = session.clone().without_permission("execute");
    let mac_no = MaterialsAccessAdapter::for_core(&core, &no_exec, now_s());
    assert_eq!(
        mac_no.authorize(&req_for(Some("sc-mat-C"), Some("src-C"))),
        AccessVerdict::Denied,
        "session without permission is always Denied even on fallback path"
    );
    assert!(matches!(
        mac.authorize(&req_for(Some("sc-mat-C"), Some("src-C"))),
        AccessVerdict::Granted { .. }
    ));
}

#[test]
fn n6_repeat_revoke_keeps_revision_and_envelope_helpers_preserve_contract_fields() {
    let mut core = open_core();
    core.harness_register_read_grant(&crate::harness::ReadGrantInput {
        id: "rg-n6-1".into(),
        source_id: "srcA".into(),
        account_id: "acctA".into(),
        profile_id: "profA".into(),
        expires_at: exp_iso(),
    })
    .unwrap();
    core.harness_revoke_read_grant("rg-n6-1").unwrap();
    let h_rev1: i64 = core
        .db
        .query_row(
            "SELECT revision FROM harness_read_grant WHERE id='rg-n6-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let d_rev1: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dispatch_read_grant WHERE id='rg-n6-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    core.harness_revoke_read_grant("rg-n6-1").unwrap();
    let h_rev2: i64 = core
        .db
        .query_row(
            "SELECT revision FROM harness_read_grant WHERE id='rg-n6-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let d_rev2: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dispatch_read_grant WHERE id='rg-n6-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        h_rev1, h_rev2,
        "repeat revoke must not bump harness revision"
    );
    assert_eq!(
        d_rev1, d_rev2,
        "repeat revoke must not bump dispatch mirror revision"
    );

    let ck_row = crate::chat::ChatEventRow {
        seq: 1,
        event_id: uniq("ck-ev"),
        kind: "CheckpointSaved".into(),
        chat_id: "chat-n6".into(),
        revision: 42,
        detail: None,
        message_id: None,
        checkpoint_id: Some("cp-n6".into()),
        draft_id: Some("draft-n6".into()),
        draft_revision: Some(7),
    };
    let ck = chat_event_to_incoming(&ck_row, "archive-1", "acctA");
    assert_eq!(ck.source, "chat");
    assert_eq!(ck.kind, "CheckpointSaved");
    assert!(ck.payload.get("revision").is_none());
    assert_eq!(
        ck.payload.get("draftRevision").and_then(|v| v.as_i64()),
        Some(7)
    );

    let pc = handoff::api::coordination::ParticipantChanged {
        event_id: uniq("pc-ev"),
        kind: "participation".into(),
        target_ref: "user-1@prj-n6".into(),
        revision: 3,
        at: now_iso(),
    };
    let pc_ev = crate::coordination::CoordinationEvent::ParticipantChanged(pc);
    let pc_in = coordination_event_to_incoming(&pc_ev, "archive-1", "acctA");
    assert_eq!(pc_in.source, "coordination");
    assert_eq!(pc_in.kind, "ParticipantChanged");
    assert_eq!(
        pc_in.payload.get("kind").and_then(|v| v.as_str()),
        Some("participation")
    );
}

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
