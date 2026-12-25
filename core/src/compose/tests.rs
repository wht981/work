mod chat_flow;
mod chat_replay;
mod delivery;
mod dispatch;
mod grants;
mod harness;
mod history;
mod materials;
mod membership;
mod participants;
mod project;
mod projection;
mod review_flow;
mod revocation;
mod rollback;
mod schema;
mod scope;
mod seams;
mod subscriptions;
mod tool_return;
mod writer;

use crate::chat;
use crate::chat::CatalogObservation;

use crate::compose::SessionPrincipal;
use crate::delivery::Clock;
use crate::delivery::EvidenceSource;
use crate::dispatch::AcquireRequest;
use crate::dispatch::AnswerAck;
use crate::dispatch::ApprovalAnswerRequest;
use crate::dispatch::ExecutionPort;
use crate::dispatch::Lease;
use crate::dispatch::ReceiptObservation;
use crate::dispatch::ReconcilePort;
use crate::dispatch::ReconcileRequest;
use crate::dispatch::ReturnAck;
use crate::dispatch::ReturnProof;
use crate::dispatch::ReturnReconcileRequest;
use crate::dispatch::SendAck;
use crate::dispatch::SendRequest as DSendRequest;
use crate::dispatch::StartAck;
use crate::dispatch::StartRequest;
use crate::dispatch::StopAck;
use crate::dispatch::StopRequest;
use crate::dispatch::ToolReturnRequest;
use crate::materials::SelectionPort;
use crate::materials::SelectionSnapshot;
use handoff::api::chat::CreateChat;
use handoff::api::chat::ReadChat;
use handoff::api::chat::SaveMessage;
use handoff::api::chat::SelectChatTarget;
use handoff::api::events::ViewQuery;
use handoff::api::execution::DecideExecutionGrant;
use handoff::api::execution::RequestExecutionApproval;
use handoff::api::harness::Harness;
use handoff::api::harness::PreviewSessionRoute;
use handoff::api::harness::RefreshHarnessCapabilities;
use handoff::api::harness::SessionRoute;
use handoff::api::ApiError;
use rusqlite::Connection;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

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
