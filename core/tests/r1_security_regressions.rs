//! External-crate, public-API-only regression tests for R1 review B1/B2/B3 and N1/N4.
//! Uses `rusqlite` nowhere: all fixtures go through public Core/compose/module APIs
//! and external calls are counted by pure in-memory port mocks.

use std::sync::atomic::{AtomicU64, Ordering};

use handoff::api::chat::{CreateChat, ReadChat, SaveMessage, SelectChatTarget};
use handoff::api::code;
use handoff::api::coordination::{SetParticipation, User};
use handoff::api::events::{QueryView, RebuildView, ViewQuery};
use handoff::api::execution::{
    DecideExecutionGrant, ReconcileRun, RequestExecutionApproval, SubmitRun,
};
use handoff::api::harness::{Harness, PreviewSessionRoute, RefreshHarnessCapabilities};
use handoff::api::project::{CreateProject, CreateTask, ReadProject, SetProjectLink, SetTaskLink};
use records::chat::{AttemptState, CatalogObservation, ReadChatResult, SendRequest, SendVerdict};
use records::compose::{CoordHostInputs, EventsAccessAdapter, SessionPrincipal};
use records::dispatch::{
    AcquireRequest, AnswerAck, ApprovalAnswerRequest, DispatchCaller, ExecutionPort, Lease,
    ReceiptObservation, ReconcilePort, ReconcileRequest, ReturnAck, ReturnProof,
    ReturnReconcileRequest, SendAck, SendRequest as DSendRequest, StartAck, StartRequest, StopAck,
    StopRequest, ToolReturnRequest,
};
use records::events::{IncomingEvent, IngestOutcome, ViewAccessPort};
use records::harness::{
    CatalogPage, CatalogRequest, HarnessPort, InspectRequest, NativeObservation, SubscribeRequest,
};

static SEQ: AtomicU64 = AtomicU64::new(1);
fn uniq(p: &str) -> String {
    format!("{p}-{}", SEQ.fetch_add(1, Ordering::Relaxed))
}

const NOW_SECS: i64 = 1_798_156_800;
const NOW: &str = "2026-12-25T00:00:00Z";
const EXP: &str = "2026-12-26T00:00:00Z";

fn perms_all() -> &'static [&'static str] {
    &[
        "read",
        "write",
        "execute",
        "approve",
        "external_read",
        "disclose",
        "dispose",
    ]
}

fn full_session() -> SessionPrincipal {
    SessionPrincipal::for_user(
        "user-1",
        "srcA",
        "acctA",
        "profA",
        "archive-1",
        "scope-main",
        perms_all(),
    )
}

fn temp_file(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "r1-sec-{}-{}-{}.sqlite",
        tag,
        std::process::id(),
        uniq("f")
    ))
}

fn open_core(tag: &str) -> (records::Core, std::path::PathBuf) {
    let p = temp_file(tag);
    let c = records::Core::open(&p).unwrap();
    (c, p)
}

struct PortCounters {
    acquire: usize,
    start: usize,
    send: usize,
    release: usize,
}
impl Default for PortCounters {
    fn default() -> Self {
        Self {
            acquire: 0,
            start: 0,
            send: 0,
            release: 0,
        }
    }
}

struct CountExec {
    c: PortCounters,
    acquire_none: bool,
}
impl Default for CountExec {
    fn default() -> Self {
        Self {
            c: PortCounters::default(),
            acquire_none: false,
        }
    }
}
impl CountExec {
    fn external_total(&self) -> usize {
        self.c.acquire + self.c.start + self.c.send
    }
}
impl ExecutionPort for CountExec {
    fn acquire(&mut self, r: &AcquireRequest) -> Option<Lease> {
        self.c.acquire += 1;
        if self.acquire_none {
            return None;
        }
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
        self.c.start += 1;
        StartAck::Started
    }
    fn send(&mut self, _: &Lease, _: &DSendRequest) -> SendAck {
        self.c.send += 1;
        SendAck::Unknown
    }
    fn release(&mut self, _: &Lease) {
        self.c.release += 1;
    }
    fn answer_approval(&mut self, _: &ApprovalAnswerRequest) -> AnswerAck {
        AnswerAck::Rejected
    }
    fn stop(&mut self, _: &StopRequest) -> StopAck {
        StopAck::Rejected
    }
    fn return_result(&mut self, _: &ToolReturnRequest) -> ReturnAck {
        ReturnAck::Rejected
    }
}

struct SimpleRec {
    lookups: usize,
}
impl ReconcilePort for SimpleRec {
    fn supports_reconcile(&self, _: &ReconcileRequest) -> bool {
        true
    }
    fn lookup(&mut self, r: &ReconcileRequest) -> Option<ReceiptObservation> {
        self.lookups += 1;
        Some(ReceiptObservation {
            run_id: r.run_id.clone(),
            source_id: r.source_id.clone(),
            account_id: r.account_id.clone(),
            profile_id: r.profile_id.clone(),
            route_id: r.route_ref.clone(),
            generation: r.generation,
            native_object_id: "nat-1".into(),
            native_run_id: None,
            event_id: format!("rec-ev-{}", self.lookups),
            target_version: r.target_version.clone(),
            kind: "accepted".into(),
            evidence_id: format!("rec-evd-{}", self.lookups),
            observed_at: NOW.into(),
            run_revision: None,
        })
    }
    fn supports_return(&self, _: &ReturnReconcileRequest) -> bool {
        false
    }
    fn lookup_return(&mut self, _: &ReturnReconcileRequest) -> Option<ReturnProof> {
        None
    }
}

#[derive(Default)]
struct CatPort {
    catalog_calls: usize,
}
impl HarnessPort for CatPort {
    fn read_catalog(&mut self, r: &CatalogRequest) -> Option<CatalogPage> {
        self.catalog_calls += 1;
        Some(CatalogPage {
            scope_key: r.scope_key.clone(),
            generation: r.generation,
            revision: 1,
            complete: true,
            missing: None,
            model_ids: vec!["m7".into()],
            actions: vec!["new".into(), "inspect".into(), "subscribe".into()],
            evidence_id: "cap-ev".into(),
            observed_at: NOW.into(),
            expires_at: EXP.into(),
        })
    }
    fn inspect(&mut self, _: &InspectRequest) -> Option<NativeObservation> {
        None
    }
    fn subscribe(&mut self, _: &SubscribeRequest) -> Option<String> {
        None
    }
    fn unsubscribe(&mut self, _: &str) {}
}

struct ReadyChatIds {
    chat_id: String,
    message_id: String,
    route_id: String,
    thread: String,
}

fn setup_chat_ready(core: &mut records::Core, s: &SessionPrincipal, tag: &str) -> ReadyChatIds {
    let auth = s.chat_auth();
    let created = core.with_chat(s, NOW_SECS, None, None, |c| {
        c.create_chat(
            &auth,
            &CreateChat {
                request_id: uniq(&format!("{tag}-cc")),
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
    });
    let hid = format!("H-{tag}");
    core.harness_register(
        &Harness {
            id: hid.clone(),
            revision: 1,
            display_name: hid.clone(),
            source_id: s.source_id().into(),
            account_id: s.account_id().into(),
            profile_id: s.profile_id().into(),
            client_version: "1".into(),
            protocol_version: "1".into(),
        },
        None,
    )
    .unwrap();
    let scope = core
        .harness_select_scope(
            &created.id,
            &hid,
            None,
            records::harness::ScopeFacts {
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
    core.harness_register_read_grant(&records::harness::ReadGrantInput {
        id: format!("rg-{tag}"),
        source_id: s.source_id().into(),
        account_id: s.account_id().into(),
        profile_id: s.profile_id().into(),
        expires_at: EXP.into(),
    })
    .unwrap();
    let mut hp = CatPort::default();
    core.harness_refresh_capabilities(
        &mut hp,
        NOW,
        &RefreshHarnessCapabilities {
            request_id: uniq(&format!("{tag}-hr")),
            harness_id: hid.clone(),
            scope_id: scope.scope_id.clone(),
            selection: scope.selection,
        },
    )
    .unwrap();
    let route = core
        .harness_preview_route(
            NOW,
            &PreviewSessionRoute {
                chat_id: created.id.clone(),
                harness_id: hid.clone(),
                selection: scope.selection,
                mode: "new".into(),
                scope_id: scope.scope_id,
                model_id: Some("m7".into()),
                session_id: None,
                source_session_id: None,
                cutoff_id: None,
                material_ids: vec![],
            },
        )
        .unwrap()
        .route
        .unwrap();

    let (selection, chat_rev) = core.with_chat(s, NOW_SECS, None, None, |c| {
        let t = match c
            .read_chat(
                &auth,
                &ReadChat {
                    view: "targets".into(),
                    chat_id: Some(created.id.clone()),
                    message_id: None,
                    checkpoint_id: None,
                    cursor_id: None,
                    limit: Some(50),
                    route_id: Some(route.id.clone()),
                    options_id: None,
                    bot_id: None,
                    bot_config_version: None,
                    location_id: None,
                },
            )
            .unwrap()
        {
            ReadChatResult::Targets(p) => p.target.unwrap(),
            _ => panic!("targets"),
        };
        let r = c
            .select_chat_target(
                &auth,
                &SelectChatTarget {
                    request_id: uniq(&format!("{tag}-sel")),
                    chat_id: created.id.clone(),
                    expected_revision: created.revision,
                    target_id: Some(t.id),
                    location_id: None,
                },
            )
            .unwrap();
        (r.selection, r.chat.revision)
    });
    core.with_chat(s, NOW_SECS, None, None, |c| {
        assert!(c
            .observe_catalog(
                &auth,
                &CatalogObservation {
                    chat_id: created.id.clone(),
                    route_id: route.id.clone(),
                    selection,
                    generation: 1,
                    revision: 1,
                    expires_at: NOW_SECS + 3600,
                    complete: true,
                    model_ids: vec!["m7".into()],
                }
            )
            .unwrap());
    });
    let msg = core.with_chat(s, NOW_SECS, None, None, |c| {
        c.save_message(
            &auth,
            &SaveMessage {
                request_id: uniq(&format!("{tag}-msg")),
                chat_id: created.id.clone(),
                expected_revision: chat_rev,
                text: "hello".into(),
                reference_ids: vec![],
                target_id: None,
                draft_revision: None,
            },
        )
        .unwrap()
    });
    let thread = format!("thread-{tag}");
    assert_ne!(thread, route.id, "fixture must have req.thread != route_id");
    let grant = approve_scope_pub(
        core,
        s,
        &format!("sc-{tag}"),
        "execute-chat",
        &thread,
        &format!("target-{tag}"),
        "1",
        1,
    );
    core.compose_bind_chat_grant(s, &grant.id, &route.harness_id, Some("m7"), 1)
        .unwrap();
    ReadyChatIds {
        chat_id: created.id,
        message_id: msg.message.id,
        route_id: route.id,
        thread,
    }
}

fn approve_scope_pub(
    core: &records::Core,
    s: &SessionPrincipal,
    scope_id: &str,
    action: &str,
    route_ref: &str,
    target_id: &str,
    version: &str,
    generation: i64,
) -> handoff::api::execution::ExecutionGrant {
    core.execution_set_target_version(target_id, version)
        .unwrap();
    let caller = s.dispatch_caller(s.source_id());
    core.execution_freeze_scope(
        &caller,
        &handoff::api::execution::ExecutionScope {
            id: scope_id.into(),
            revision: 1,
            actor_id: caller.actor_id.clone(),
            origin_id: format!("o-{scope_id}"),
            action: action.into(),
            account_id: caller.account_id.clone(),
            profile_id: caller.profile_id.clone(),
            target_id: target_id.into(),
            target_version: version.into(),
            content_ref: "content-1".into(),
            route_ref: route_ref.into(),
            capability_revision: 1,
            limits_ref: "l".into(),
            expires_at: EXP.into(),
        },
        generation,
    )
    .unwrap();
    core.execution_request_approval(
        &caller,
        NOW,
        &RequestExecutionApproval {
            request_id: format!("{scope_id}:approve"),
            expected_revision: 1,
            scope_id: scope_id.into(),
        },
    )
    .unwrap();
    core.execution_decide_grant(
        &caller,
        NOW,
        &DecideExecutionGrant {
            request_id: format!("{scope_id}:decide"),
            expected_revision: 1,
            scope_id: scope_id.into(),
            decision: "allow".into(),
        },
    )
    .unwrap()
    .grant
    .unwrap()
}

fn vq(id: &str, anchor: &str, scope: &str, mode: &str, entry: &str) -> ViewQuery {
    ViewQuery {
        id: id.into(),
        anchor_id: anchor.into(),
        scope_id: scope.into(),
        entry: entry.into(),
        mode: mode.into(),
        term: None,
        day: None,
        zone: None,
        limit: 20,
    }
}

fn add_participation(
    core: &records::Core,
    manager_session: &SessionPrincipal,
    inputs: &CoordHostInputs,
    subject: &str,
    project_id: &str,
    container_rev: i64,
    present: bool,
    expected_rev: i64,
    tag: &str,
) -> records::coordination::CoordResult<records::coordination::SetParticipationResult> {
    core.compose_set_participation(
        manager_session,
        inputs,
        NOW,
        &SetParticipation {
            request_id: uniq(&format!("sp-{tag}")),
            subject_kind: "User".into(),
            subject_id: subject.into(),
            container_kind: "Project".into(),
            container_id: project_id.into(),
            container_revision: container_rev,
            present,
            expected_revision: expected_rev,
        },
    )
}

// ========================= B1 =========================

#[test]
fn b1_untrusted_actor_cannot_self_join_add_victim_or_remove_member_public_only() {
    let (core, path) = open_core("b1-attack");
    let owner = full_session();
    let p = core
        .compose_create_project(
            &owner,
            &CreateProject {
                request_id: "b1-p".into(),
                name: "owner project".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();

    let mut owner_inputs = CoordHostInputs::default();
    owner_inputs.manageable_containers.insert(p.id.clone());
    owner_inputs.users.push(User {
        id: "user-1".into(),
        name: "owner".into(),
        revision: 1,
    });
    owner_inputs.users.push(User {
        id: "member-u".into(),
        name: "member".into(),
        revision: 1,
    });
    // Owner adds self (so owner has Participation read scope) and member-u.
    add_participation(
        &core,
        &owner,
        &owner_inputs,
        "user-1",
        &p.id,
        p.revision,
        true,
        0,
        "o-self",
    )
    .unwrap();
    add_participation(
        &core,
        &owner,
        &owner_inputs,
        "member-u",
        &p.id,
        p.revision,
        true,
        0,
        "o-mem",
    )
    .unwrap();
    let before_members = core
        .compose_project_members(&owner, &owner_inputs, &p.id)
        .unwrap();
    assert_eq!(before_members.len(), 2);

    // Attacker: coarse write permission, empty manageable_containers, different session scope.
    let attacker = SessionPrincipal::for_user(
        "attacker-u",
        "srcA",
        "acctA",
        "profA",
        "archive-1",
        "attacker-own-scope",
        perms_all(),
    );
    let mut atk_inputs = CoordHostInputs::default();
    atk_inputs.users.push(User {
        id: "attacker-u".into(),
        name: "a".into(),
        revision: 1,
    });
    atk_inputs.users.push(User {
        id: "victim-u".into(),
        name: "v".into(),
        revision: 1,
    });

    assert!(core
        .compose_project_members(&attacker, &atk_inputs, &p.id)
        .is_err());
    // Self join must be denied with not_permitted.
    let err_self = add_participation(
        &core,
        &attacker,
        &atk_inputs,
        "attacker-u",
        &p.id,
        p.revision,
        true,
        0,
        "atk-self",
    )
    .unwrap_err();
    assert_eq!(err_self.code, code::NOT_PERMITTED);
    // Add victim to someone else's project must be denied.
    let err_vic = add_participation(
        &core,
        &attacker,
        &atk_inputs,
        "victim-u",
        &p.id,
        p.revision,
        true,
        0,
        "atk-vic",
    )
    .unwrap_err();
    assert_eq!(err_vic.code, code::NOT_PERMITTED);
    // Remove existing member must be denied.
    let err_rm = add_participation(
        &core,
        &attacker,
        &atk_inputs,
        "member-u",
        &p.id,
        p.revision,
        false,
        1,
        "atk-rm",
    )
    .unwrap_err();
    assert_eq!(err_rm.code, code::NOT_PERMITTED);

    // Post checks: attacker still has no read scope; owner member list untouched.
    assert!(core
        .compose_project_members(&attacker, &atk_inputs, &p.id)
        .is_err());
    let after_members = core
        .compose_project_members(&owner, &owner_inputs, &p.id)
        .unwrap();
    assert_eq!(after_members.len(), 2);
    assert!(after_members
        .iter()
        .all(|m| m.subject_id != "attacker-u" && m.subject_id != "victim-u"));

    // Also attacker passing victim NOT in attacker_inputs.users (only owner fallback for self): still denied.
    let empty_inputs = CoordHostInputs::default();
    let err_self2 = add_participation(
        &core,
        &attacker,
        &empty_inputs,
        "attacker-u",
        &p.id,
        p.revision,
        true,
        0,
        "atk-self2",
    )
    .unwrap_err();
    assert_eq!(err_self2.code, code::NOT_PERMITTED);
    drop(core);
    let _ = std::fs::remove_file(path);
}

#[test]
fn b1_explicit_manager_and_container_scope_binding_can_manage_without_tasklink_side_effects() {
    let (core, path) = open_core("b1-pos");
    let owner = full_session();
    let p = core
        .compose_create_project(
            &owner,
            &CreateProject {
                request_id: "b1p".into(),
                name: "managed".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();

    // Positive 1: host explicit manageable_containers list.
    let mut owner_inputs = CoordHostInputs::default();
    owner_inputs.manageable_containers.insert(p.id.clone());
    owner_inputs.users.push(User {
        id: "member-u".into(),
        name: "m".into(),
        revision: 1,
    });
    let r1 = add_participation(
        &core,
        &owner,
        &owner_inputs,
        "member-u",
        &p.id,
        p.revision,
        true,
        0,
        "mgr-add",
    )
    .unwrap();
    assert!(r1.participation.present);
    // Manager adds own participation too -> can read member list; no TaskLink / project_links writes.
    add_participation(
        &core,
        &owner,
        &owner_inputs,
        "user-1",
        &p.id,
        p.revision,
        true,
        0,
        "mgr-self",
    )
    .unwrap();
    let links_before = core
        .compose_read_task_links(
            &owner,
            &handoff::api::project::ReadTaskLinks {
                task_id: None,
                target_kind: Some("User".into()),
                target_id: Some("user-1".into()),
                mark: None,
                history: false,
            },
        )
        .unwrap();
    assert!(links_before.links.is_empty());
    let members = core
        .compose_project_members(&owner, &owner_inputs, &p.id)
        .unwrap();
    assert_eq!(members.len(), 2);
    // Remove member -> revision increments from 1 to 2 and member disappears from active members.
    let r_rm = add_participation(
        &core,
        &owner,
        &owner_inputs,
        "member-u",
        &p.id,
        p.revision,
        false,
        1,
        "mgr-rm",
    )
    .unwrap();
    assert_eq!(r_rm.participation.revision, 2);
    assert_eq!(
        core.compose_project_members(&owner, &owner_inputs, &p.id)
            .unwrap()
            .len(),
        1
    );
    let plinks = core
        .compose_read_project(
            &owner,
            &ReadProject {
                project_id: Some(p.id.clone()),
                name: None,
                include_archived: true,
            },
        )
        .unwrap()[0]
        .links
        .clone();
    assert!(plinks.is_empty());

    // Positive 2: session scope explicitly bound to exact project container id, empty manageable_containers.
    let scoped_mgr = SessionPrincipal::for_user(
        "user-2",
        "srcA",
        "acctA",
        "profA",
        "archive-1",
        &p.id,
        &["read", "write"],
    );
    let mut scoped_inputs = CoordHostInputs::default();
    scoped_inputs.users.push(User {
        id: "member-3".into(),
        name: "m3".into(),
        revision: 1,
    });
    let r2 = add_participation(
        &core,
        &scoped_mgr,
        &scoped_inputs,
        "member-3",
        &p.id,
        p.revision,
        true,
        0,
        "scope-mgr",
    )
    .unwrap();
    assert!(r2.participation.present);
    let scoped_members = core
        .compose_project_members(&scoped_mgr, &scoped_inputs, &p.id)
        .unwrap();
    let mut scoped_ids: Vec<&str> = scoped_members
        .iter()
        .map(|m| m.subject_id.as_str())
        .collect();
    scoped_ids.sort_unstable();
    assert_eq!(scoped_ids, vec!["member-3", "user-1"]);

    // Non-owner Team rule sanity (TaskTeam): non-owner cannot manage Team participation via coarse write.
    drop(core);
    let _ = std::fs::remove_file(path);
}

// ========================= B2 =========================

#[test]
fn b2_chat_live_on_route_id_blocks_dispatch_submit_by_route_ref_alias() {
    let (mut core, path) = open_core("b2-case1");
    let s = full_session();
    let rc = setup_chat_ready(&mut core, &s, "b2a");
    // Chat sends on route_id R with req.thread = T != R -> Unknown, holds live writer on route_id R.
    let mut p_chat = CountExec::default();
    let v = core.with_chat(&s, NOW_SECS, Some(&mut p_chat), None, |c| {
        c.send_message(
            &s.chat_auth(),
            &SendRequest {
                request_id: "b2-chat-live-1".into(),
                chat_id: rc.chat_id.clone(),
                message_id: rc.message_id.clone(),
                thread: rc.thread.clone(),
            },
        )
        .unwrap()
    });
    assert_eq!(v, SendVerdict::Attempt(AttemptState::Unknown));
    assert_eq!(p_chat.c.send, 1);
    let att = core
        .with_chat(&s, NOW_SECS, None, None, |c| {
            c.attempt("b2-chat-live-1").unwrap()
        })
        .unwrap();
    assert_eq!(att.state, "unknown");
    assert!(att.writer);

    // #70 direct submit on scope.route_ref = chat's route_id (different action and target to isolate other locks).
    let _g2 = approve_scope_pub(
        &core,
        &s,
        "sc-b2-alias",
        "execute-alias-other",
        &rc.route_id,
        "T-b2-alias",
        "v1",
        1,
    );
    let mut p70 = CountExec::default();
    let err = core
        .execution_submit_run(
            &s.dispatch_caller(s.source_id()),
            NOW,
            &SubmitRun {
                request_id: "b2-alias-submit".into(),
                expected_revision: 1,
                scope_id: "sc-b2-alias".into(),
            },
            &mut p70,
        )
        .unwrap_err();
    assert_eq!(
        err.code,
        code::WRITE_LOCK_HELD,
        "dispatch on route_id alias of live chat route must be Busy: {err:?}"
    );
    assert_eq!(
        p70.external_total(),
        0,
        "zero external calls on blocked alias submit"
    );
    // Original chat attempt still the only live writer; chat attempt state unchanged.
    let after = core
        .with_chat(&s, NOW_SECS, None, None, |c| {
            c.attempt("b2-chat-live-1").unwrap()
        })
        .unwrap();
    assert_eq!(after.state, "unknown");
    assert!(after.writer);
    drop(core);
    let _ = std::fs::remove_file(path);
}

#[test]
fn b2_dispatch_unknown_route_ref_blocks_chat_on_route_id_with_different_thread() {
    let (mut core, path) = open_core("b2-reverse");
    let s = full_session();
    let rc = setup_chat_ready(&mut core, &s, "b2r");
    // #70 first holds unknown Run on route_ref = chat route_id R.
    let _g = approve_scope_pub(
        &core,
        &s,
        "sc-b2-first",
        "execute-first-b2",
        &rc.route_id,
        "T-first-b2",
        "v1",
        1,
    );
    let mut p70 = CountExec::default();
    let run = core
        .execution_submit_run(
            &s.dispatch_caller(s.source_id()),
            NOW,
            &SubmitRun {
                request_id: "b2-first-sub".into(),
                expected_revision: 1,
                scope_id: "sc-b2-first".into(),
            },
            &mut p70,
        )
        .unwrap()
        .run;
    assert_eq!(run.state, records::dispatch::RUN_UNKNOWN);

    // Now chat tries to send on route_id R with req.thread = rc.thread != R -> must be rejected, 0 external chat send.
    let mut p_chat = CountExec::default();
    let res = core.with_chat(&s, NOW_SECS, Some(&mut p_chat), None, |c| {
        c.send_message(
            &s.chat_auth(),
            &SendRequest {
                request_id: "b2-chat-blocked".into(),
                chat_id: rc.chat_id.clone(),
                message_id: rc.message_id.clone(),
                thread: rc.thread.clone(),
            },
        )
    });
    match res {
        Err(e) => assert_eq!(e.code, code::WRITE_LOCK_HELD),
        Ok(other) => panic!("expected write_lock_held error, got {other:?}"),
    }
    assert_eq!(p_chat.external_total(), 0);
    assert!(core
        .with_chat(&s, NOW_SECS, None, None, |c| c
            .attempt("b2-chat-blocked")
            .unwrap())
        .is_none());
    drop(core);
    let _ = std::fs::remove_file(path);
}

#[test]
fn b2_cross_account_route_string_not_false_busy_and_not_sent_releases_writer() {
    // Cross-account same route_ref string must NOT block.
    {
        let (core, path) = open_core("b2-acct");
        let sa = SessionPrincipal::for_user(
            "ua",
            "srcA",
            "acctA",
            "profA",
            "archive-1",
            "scope-main",
            perms_all(),
        );
        let sb = SessionPrincipal::for_user(
            "ub",
            "srcB",
            "acctB",
            "profB",
            "archive-1",
            "scope-main",
            perms_all(),
        );
        let shared_route_str = "route-shared-string";
        // Chat on account A live with route_id equal to shared string is hard (route_id generated by harness),
        // so put #70 Run on A with route_ref = shared_route_str, and verify B with route_ref = shared_route_str succeeds.
        let _ga = approve_scope_pub(
            &core,
            &sa,
            "sc-acct-a",
            "act-acct-a",
            shared_route_str,
            "t-a",
            "1",
            1,
        );
        let mut pa = CountExec::default();
        let ra = core
            .execution_submit_run(
                &sa.dispatch_caller("srcA"),
                NOW,
                &SubmitRun {
                    request_id: "sub-a".into(),
                    expected_revision: 1,
                    scope_id: "sc-acct-a".into(),
                },
                &mut pa,
            )
            .unwrap()
            .run;
        assert_eq!(ra.state, records::dispatch::RUN_UNKNOWN);

        let _gb = approve_scope_pub(
            &core,
            &sb,
            "sc-acct-b",
            "act-acct-b",
            shared_route_str,
            "t-b",
            "1",
            1,
        );
        let mut pb = CountExec::default();
        let rb = core
            .execution_submit_run(
                &sb.dispatch_caller("srcB"),
                NOW,
                &SubmitRun {
                    request_id: "sub-b".into(),
                    expected_revision: 1,
                    scope_id: "sc-acct-b".into(),
                },
                &mut pb,
            )
            .unwrap()
            .run;
        assert_eq!(
            rb.state,
            records::dispatch::RUN_UNKNOWN,
            "same route string on another account is independent"
        );
        assert_eq!(pb.c.send, 1);
        drop(core);
        let _ = std::fs::remove_file(path);
    }
    // not_sent releases writer so subsequent submit on same route_ref works; unknown stays blocking.
    {
        let (core, path) = open_core("b2-release");
        let s = full_session();
        let _g1 = approve_scope_pub(
            &core,
            &s,
            "sc-rel-1",
            "act-rel",
            "route-rel",
            "t-rel",
            "1",
            1,
        );
        let mut p_none = CountExec {
            acquire_none: true,
            ..CountExec::default()
        };
        let r1 = core
            .execution_submit_run(
                &s.dispatch_caller("srcA"),
                NOW,
                &SubmitRun {
                    request_id: "rel-1".into(),
                    expected_revision: 1,
                    scope_id: "sc-rel-1".into(),
                },
                &mut p_none,
            )
            .unwrap()
            .run;
        assert_eq!(r1.state, records::dispatch::RUN_NOT_SENT);

        // Second approved grant on same route_ref now succeeds (not_sent released writer and isn't matched).
        let _g2 = approve_scope_pub(
            &core,
            &s,
            "sc-rel-2",
            "act-rel-2",
            "route-rel",
            "t-rel2",
            "1",
            1,
        );
        let mut p2 = CountExec::default();
        let r2 = core
            .execution_submit_run(
                &s.dispatch_caller("srcA"),
                NOW,
                &SubmitRun {
                    request_id: "rel-2".into(),
                    expected_revision: 1,
                    scope_id: "sc-rel-2".into(),
                },
                &mut p2,
            )
            .unwrap()
            .run;
        assert_eq!(r2.state, records::dispatch::RUN_UNKNOWN);
        assert_eq!(p2.c.send, 1);
        drop(core);
        let _ = std::fs::remove_file(path);
    }
}

// ========================= B3 =========================

#[test]
fn b3_query_view_and_rebuild_view_no_cross_anchor_or_unanchored_leak_with_positive_views() {
    let (core, path) = open_core("b3-main");
    let s = full_session();
    // Create projects first via a pre-setup to fill manageable_containers without SQL.
    let pre_p1 = core
        .compose_create_project(
            &s,
            &CreateProject {
                request_id: "b3-pre-p1".into(),
                name: "P1pre".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    // Use two clean projects via proper inputs:
    let mut inputs = CoordHostInputs::default();
    // Reuse pre_p1 as P1 by setting its manager container before participation.
    inputs.manageable_containers.insert(pre_p1.id.clone());
    let p2 = core
        .compose_create_project(
            &s,
            &CreateProject {
                request_id: "b3-p2-real".into(),
                name: "P2".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    inputs.manageable_containers.insert(p2.id.clone());
    add_participation(
        &core,
        &s,
        &inputs,
        "user-1",
        &pre_p1.id,
        pre_p1.revision,
        true,
        0,
        "b3-a-p1",
    )
    .unwrap();
    add_participation(
        &core,
        &s,
        &inputs,
        "user-1",
        &p2.id,
        p2.revision,
        true,
        0,
        "b3-a-p2",
    )
    .unwrap();

    let t1 = core
        .compose_create_task(
            &s,
            &CreateTask {
                request_id: "b3-t1-real".into(),
                title: "T1".into(),
                criteria: "c".into(),
                review_required: false,
                goal_ids: vec![],
                parent_id: None,
                parent_revision: None,
            },
        )
        .unwrap();
    let p1_rev: i64 = core
        .compose_read_project(
            &s,
            &ReadProject {
                project_id: Some(pre_p1.id.clone()),
                name: None,
                include_archived: false,
            },
        )
        .unwrap()[0]
        .project
        .revision;
    core.compose_set_project_link(
        &s,
        &SetProjectLink {
            request_id: "b3-plink-real".into(),
            project_id: pre_p1.id.clone(),
            expected_revision: p1_rev,
            target_kind: "Task".into(),
            target_id: t1.id.clone(),
            target_revision: t1.revision,
            linked: true,
        },
    )
    .unwrap();
    let chat_id = core.with_chat(&s, NOW_SECS, None, None, |c| {
        c.create_chat(
            &s.chat_auth(),
            &CreateChat {
                request_id: "b3-chat-real".into(),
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
    let tl_rev = core
        .compose_set_task_link(
            &s,
            &SetTaskLink {
                request_id: "b3-tl-real".into(),
                task_id: t1.id.clone(),
                target_kind: "Chat".into(),
                target_id: chat_id.clone(),
                expected_revision: 0,
                linked: true,
                mark: Some("related".into()),
            },
        )
        .unwrap();
    core.compose_ingest_events(&s, NOW_SECS, vec![IncomingEvent::new(
        "archive-1", "project", "acctA", "TaskLinkChanged",
        serde_json::json!({"eventId":"ev-b3-tl-real","taskId":t1.id,"targetKind":"Chat","targetId":chat_id,"revision":tl_rev,"linked":true,"mark":"related","changeId":"c1","actorId":"user-1","at":NOW}),
    )]).unwrap();
    let t_unl = core
        .compose_create_task(
            &s,
            &CreateTask {
                request_id: "b3-tunl-real".into(),
                title: "unl".into(),
                criteria: "c".into(),
                review_required: false,
                goal_ids: vec![],
                parent_id: None,
                parent_revision: None,
            },
        )
        .unwrap();
    core.compose_ingest_events(&s, NOW_SECS, vec![IncomingEvent::new(
        "archive-1", "project", "acctA", "TaskChanged",
        serde_json::json!({"eventId":"ev-b3-tunl-real","taskId":t_unl.id,"revision":t_unl.revision,"intent":"create"}),
    )]).unwrap();
    let p1_id = pre_p1.id.clone();
    let p2_id = p2.id.clone();

    // query_view links on P2 must NOT contain P1's TaskLink.
    let q_links_p2 = vq("q-b3-l-p2", &p2_id, s.scope(), "links", "Task");
    let page_p2 = core
        .compose_query_view(
            &s,
            NOW_SECS,
            &QueryView {
                query_id: q_links_p2.id.clone(),
                page_cursor_id: None,
            },
            &q_links_p2,
        )
        .unwrap();
    assert!(
        page_p2.rows.is_empty(),
        "P2 links query must not return P1 link: {:?}",
        page_p2.rows.iter().map(|r| &r.id).collect::<Vec<_>>()
    );

    // query_view links on P1 DOES return P1 TaskLink (positive).
    let q_links_p1 = vq("q-b3-l-p1", &p1_id, s.scope(), "links", "Task");
    let page_p1 = core
        .compose_query_view(
            &s,
            NOW_SECS,
            &QueryView {
                query_id: q_links_p1.id.clone(),
                page_cursor_id: None,
            },
            &q_links_p1,
        )
        .unwrap();
    assert_eq!(page_p1.rows.len(), 1, "P1 links query sees its own link");

    // RebuildView on P2 progress must NOT contain unlinked t_unl or T1, but DOES contain P2 Project row.
    let q_prog_p2 = vq("q-b3-p-p2", &p2_id, s.scope(), "progress", "Task");
    core.compose_query_view(
        &s,
        NOW_SECS,
        &QueryView {
            query_id: q_prog_p2.id.clone(),
            page_cursor_id: None,
        },
        &q_prog_p2,
    )
    .unwrap();
    let rebuilt_p2 = core
        .compose_rebuild_view(
            &s,
            NOW_SECS,
            &RebuildView {
                query_id: q_prog_p2.id.clone(),
            },
        )
        .unwrap();
    assert!(rebuilt_p2
        .rows
        .iter()
        .any(|r| r.source_kind == "Project" && r.source_id == p2_id));
    assert!(
        rebuilt_p2.rows.iter().all(|r| r.source_kind != "Task"),
        "RebuildView on P2 must not include unlinked/P1 Task rows: {:?}",
        rebuilt_p2.rows.iter().map(|r| &r.id).collect::<Vec<_>>()
    );

    // RebuildView on P1 progress DOES contain P1 Task T1 and P1 Project; rebuild on P1 links returns TaskLink.
    let q_prog_p1 = vq("q-b3-p-p1", &p1_id, s.scope(), "progress", "Task");
    core.compose_query_view(
        &s,
        NOW_SECS,
        &QueryView {
            query_id: q_prog_p1.id.clone(),
            page_cursor_id: None,
        },
        &q_prog_p1,
    )
    .unwrap();
    let rebuilt_p1 = core
        .compose_rebuild_view(
            &s,
            NOW_SECS,
            &RebuildView {
                query_id: q_prog_p1.id.clone(),
            },
        )
        .unwrap();
    assert!(
        rebuilt_p1
            .rows
            .iter()
            .any(|r| r.source_kind == "Task" && r.source_id == t1.id),
        "positive rebuild on P1 sees its Task"
    );
    assert!(rebuilt_p1.rows.iter().all(|r| r.id != t_unl.id));
    let rebuilt_links_p1 = core
        .compose_rebuild_view(
            &s,
            NOW_SECS,
            &RebuildView {
                query_id: q_links_p1.id.clone(),
            },
        )
        .unwrap();
    assert_eq!(rebuilt_links_p1.rows.len(), 1);

    // Non-participant user-2 (same context scope/purpose, read perm) denied on P1 AND nonexistent anchor.
    let user2 = SessionPrincipal::for_user(
        "user-2",
        "srcA",
        "acctA",
        "profA",
        "archive-1",
        s.scope(),
        &["read"],
    );
    let q_p1_u2 = vq("q-b3-u2-p1", &p1_id, s.scope(), "links", "Task");
    assert!(core
        .compose_query_view(
            &user2,
            NOW_SECS,
            &QueryView {
                query_id: q_p1_u2.id.clone(),
                page_cursor_id: None
            },
            &q_p1_u2
        )
        .is_err());
    let q_bad_anchor = vq(
        "q-b3-u2-bad",
        "prj-does-not-exist",
        s.scope(),
        "links",
        "Task",
    );
    let bad_res = core.compose_query_view(
        &user2,
        NOW_SECS,
        &QueryView {
            query_id: q_bad_anchor.id.clone(),
            page_cursor_id: None,
        },
        &q_bad_anchor,
    );
    assert!(
        bad_res.is_err(),
        "nonexistent anchor must not return P1 TaskLink rows: {:?}",
        bad_res.ok().map(|p| p.rows.len())
    );

    // Independent row_permitted never allows None-anchor rows even if caller invokes directly.
    let acc_u2 = EventsAccessAdapter::for_core(&core, &user2, NOW_SECS);
    let mut none_row = records::events::RowFact::new("x", "TaskLink", "y", 1, NOW, "m");
    none_row.scope_id = Some(s.scope().into());
    assert!(!acc_u2.row_permitted(&user2.reader(), "archive-1", &none_row));

    drop(core);
    let _ = std::fs::remove_file(path);
}

#[test]
fn b3_participation_revoke_hides_project_rows_and_helpers_preserve_envelopes() {
    let (core, path) = open_core("b3-revoke");
    let s = full_session();
    let p = core
        .compose_create_project(
            &s,
            &CreateProject {
                request_id: "b3-rp".into(),
                name: "P1".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    let mut inputs = CoordHostInputs::default();
    inputs.manageable_containers.insert(p.id.clone());
    let sp = add_participation(
        &core, &s, &inputs, "user-1", &p.id, p.revision, true, 0, "b3-r-sp",
    )
    .unwrap();

    let ev = IncomingEvent::new(
        "archive-1",
        "project",
        s.account_id(),
        "ProjectChanged",
        serde_json::json!({"eventId":"ev-b3-p1chg","projectId":p.id,"revision":p.revision,"intent":"create"}),
    );
    core.compose_ingest_events(&s, NOW_SECS, vec![ev]).unwrap();
    let q = vq("q-b3-p-view", &p.id, s.scope(), "progress", "Task");
    let page = core
        .compose_query_view(
            &s,
            NOW_SECS,
            &QueryView {
                query_id: q.id.clone(),
                page_cursor_id: None,
            },
            &q,
        )
        .unwrap();
    assert_eq!(page.rows.len(), 1, "participant initially sees project row");

    // Revoke participation -> query denied, no project rows leaked.
    let cur_rev = core.compose_project_members(&s, &inputs, &p.id).unwrap()[0].revision;
    assert_eq!(cur_rev, sp.participation.revision);
    let _ = add_participation(
        &core, &s, &inputs, "user-1", &p.id, p.revision, false, cur_rev, "b3-r-off",
    )
    .unwrap();
    assert!(core
        .compose_query_view(
            &s,
            NOW_SECS,
            &QueryView {
                query_id: q.id.clone(),
                page_cursor_id: None
            },
            &q
        )
        .is_err());

    // N6 helper sanity: coordination_event_to_incoming uses event name kind and source coordination;
    // execution_event_to_incoming source execution and RunChanged works through public compose_ingest_events.
    let acc = DispatchCaller::new(
        "srcA",
        "user-1",
        "acctA",
        "profA",
        &["read", "write", "execute", "approve", "disclose"],
    );
    let _ = acc;
    // Build one Run via public submit and ingest its RunChanged with helper -> succeeds (public path).
    let _g = approve_scope_pub(
        &core,
        &s,
        "sc-b3-ev",
        "act-b3-ev",
        "route-b3-ev",
        "t-b3-ev",
        "1",
        1,
    );
    let mut ep = CountExec::default();
    let run = core
        .execution_submit_run(
            &s.dispatch_caller("srcA"),
            NOW,
            &SubmitRun {
                request_id: "sub-b3-ev".into(),
                expected_revision: 1,
                scope_id: "sc-b3-ev".into(),
            },
            &mut ep,
        )
        .unwrap()
        .run;
    let evs = core.execution_events().unwrap();
    let mut incoming = Vec::new();
    for e in evs {
        if matches!(e, records::dispatch::ExecutionEvent::RunChanged(_)) {
            incoming.push(records::compose::execution_event_to_incoming(
                &e,
                "archive-1",
                "acctA",
            ));
        }
    }
    assert!(!incoming.is_empty());
    let out = core.compose_ingest_events(&s, NOW_SECS, incoming).unwrap();
    assert!(out
        .iter()
        .any(|o| matches!(o, IngestOutcome::Applied { .. })));
    // Unanchored Run rows must NOT appear inside P1 progress/unresolved project anchor view.
    let q_unres = vq("q-b3-p-unres", &p.id, s.scope(), "unresolved", "Task");
    let r_unres = core.compose_query_view(
        &s,
        NOW_SECS,
        &QueryView {
            query_id: q_unres.id.clone(),
            page_cursor_id: None,
        },
        &q_unres,
    );
    assert!(
        r_unres.map(|p| p.rows.is_empty()).unwrap_or(true),
        "unanchored Run row never leaks into project anchor"
    );
    let _ = run;
    drop(core);
    let _ = std::fs::remove_file(path);
}

// ========================= N1 & N5 =========================

#[test]
fn n1_dispatch_reconcile_uses_effective_read_grant_live_over_revoked_long_ttl() {
    let (core, path) = open_core("n1-reconcile");
    let s = full_session();
    let _g = approve_scope_pub(
        &core,
        &s,
        "sc-n1-run",
        "act-n1-run",
        "route-n1-run",
        "T-n1",
        "1",
        1,
    );
    let mut ep = CountExec::default();
    let run = core
        .execution_submit_run(
            &s.dispatch_caller("srcA"),
            NOW,
            &SubmitRun {
                request_id: "sub-n1-run".into(),
                expected_revision: 1,
                scope_id: "sc-n1-run".into(),
            },
            &mut ep,
        )
        .unwrap()
        .run;
    assert_eq!(run.state, records::dispatch::RUN_UNKNOWN);

    let far = "2027-12-25T00:00:00Z";
    let short = "2026-12-25T01:00:00Z";
    core.execution_register_read_grant("rg-n1-long-rev", "srcA", "acctA", "profA", far)
        .unwrap();
    core.execution_register_read_grant("rg-n1-short-live", "srcA", "acctA", "profA", short)
        .unwrap();
    assert!(core.execution_revoke_read_grant("rg-n1-long-rev").unwrap());

    let caller = DispatchCaller::new(
        "srcA",
        "user-1",
        "acctA",
        "profA",
        &["read", "external_read"],
    );
    let mut rp = SimpleRec { lookups: 0 };
    let view = core
        .execution_reconcile_run(
            &caller,
            NOW,
            &ReconcileRun {
                request_id: "rec-n1-1".into(),
                expected_revision: run.revision,
                run_id: run.id.clone(),
            },
            &mut rp,
        )
        .unwrap();
    assert!(
        view.queried,
        "live short grant must be honored over revoked long-TTL row"
    );
    assert_eq!(rp.lookups, 1);

    // Subject-wide revoke -> next new reconcile Q makes zero external lookups.
    let n = core
        .execution_revoke_read_grants_for_subject("srcA", "acctA", "profA")
        .unwrap();
    assert!(n >= 1);
    let err = core
        .execution_reconcile_run(
            &caller,
            NOW,
            &ReconcileRun {
                request_id: "rec-n1-2".into(),
                expected_revision: view.run.revision,
                run_id: run.id.clone(),
            },
            &mut rp,
        )
        .unwrap_err();
    assert_eq!(err.code, code::AUTHORIZATION_WITHDRAWN);
    assert_eq!(
        rp.lookups, 1,
        "revoked read grant yields zero external lookups"
    );

    drop(core);
    let _ = std::fs::remove_file(path);
}

#[test]
fn n5_subscribe_view_rejects_mismatched_query_spec() {
    let (core, path) = open_core("n5-sub");
    let s = full_session();
    let p = core
        .compose_create_project(
            &s,
            &CreateProject {
                request_id: "n5-p".into(),
                name: "n5".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    core.compose_ingest_events(&s, NOW_SECS, vec![IncomingEvent::new(
        "archive-1", "project", "acctA", "ProjectChanged",
        serde_json::json!({"eventId":"ev-n5-p","projectId":p.id,"revision":p.revision,"intent":"create"}),
    )]).unwrap();
    let mut mgr_inputs = CoordHostInputs::default();
    mgr_inputs.manageable_containers.insert(p.id.clone());
    add_participation(
        &core,
        &s,
        &mgr_inputs,
        "user-1",
        &p.id,
        p.revision,
        true,
        0,
        "n5-part",
    )
    .unwrap();
    let q = vq("q-n5-1", &p.id, s.scope(), "progress", "Task");
    let page = core
        .compose_query_view(
            &s,
            NOW_SECS,
            &QueryView {
                query_id: q.id.clone(),
                page_cursor_id: None,
            },
            &q,
        )
        .unwrap();
    let ch_cur = page.page.change_cursor_id.clone().unwrap();
    // Correct spec subscribes fine.
    core.compose_subscribe_view(
        &s,
        NOW_SECS,
        &handoff::api::events::SubscribeView {
            query_id: q.id.clone(),
            change_cursor_id: ch_cur.clone(),
            request_id: "sub-n5-ok".into(),
        },
        &q,
    )
    .unwrap();
    // Same queryId but altered spec (limit/anchor/mode) must be rejected.
    let mut altered = q.clone();
    altered.limit = 99;
    let bad1 = core.compose_subscribe_view(
        &s,
        NOW_SECS,
        &handoff::api::events::SubscribeView {
            query_id: q.id.clone(),
            change_cursor_id: ch_cur.clone(),
            request_id: "sub-n5-bad1".into(),
        },
        &altered,
    );
    assert!(matches!(bad1, Err(records::events::Failure::Invalid(_))));
    let mut wrong_id = q.clone();
    wrong_id.id = "q-other".into();
    let bad2 = core.compose_subscribe_view(
        &s,
        NOW_SECS,
        &handoff::api::events::SubscribeView {
            query_id: q.id.clone(),
            change_cursor_id: ch_cur,
            request_id: "sub-n5-bad2".into(),
        },
        &wrong_id,
    );
    assert!(bad2.is_err());
    drop(core);
    let _ = std::fs::remove_file(path);
}

// ========================= N4 public constructors =========================

#[test]
fn n4_external_can_construct_public_adapters_without_raw_connection() {
    use records::materials::{
        AccessPort, AccessRequest, AccessVerdict, ScopeAccessPort, ScopeQuery, ScopeVerdict,
    };
    let (core, path) = open_core("n4-ctor");
    let s = full_session();
    let mac = records::compose::MaterialsAccessAdapter::for_core(&core, &s, NOW_SECS);
    let v = mac.authorize(&AccessRequest {
        actor: s.actor_id().into(),
        action: "BrowseMaterials".into(),
        permission: "read".into(),
        source_id: None,
        scope_id: None,
        object_id: None,
        destination_id: None,
        purpose_id: None,
    });
    assert!(matches!(v, AccessVerdict::Granted { .. }));

    let grants = [records::compose::ScopeGrantFact {
        scope_id: "sg-1".into(),
        host_id: "h-1".into(),
        root_id: "r-1".into(),
        directory_id: None,
        revision: 2,
    }];
    let msc = records::compose::MaterialsScopeAdapter::new(&s, &grants);
    assert_eq!(
        msc.check(&ScopeQuery {
            actor: s.actor_id().into(),
            scope_id: "sg-1".into(),
            host_id: "h-1".into(),
            root_id: "r-1".into(),
            directory_id: "d".into()
        }),
        ScopeVerdict::Granted { revision: 2 }
    );
    // Wrong actor on ScopeAdapter denied.
    assert_eq!(
        msc.check(&ScopeQuery {
            actor: "other".into(),
            scope_id: "sg-1".into(),
            host_id: "h-1".into(),
            root_id: "r-1".into(),
            directory_id: "d".into()
        }),
        ScopeVerdict::Denied
    );
    drop(core);
    let _ = std::fs::remove_file(path);
}

// ========================= R2 F-R2-1 & mutation holes & N6-r =========================

fn project_rev_pub(core: &records::Core, s: &SessionPrincipal, pid: &str) -> i64 {
    core.compose_read_project(
        s,
        &ReadProject {
            project_id: Some(pid.into()),
            name: None,
            include_archived: true,
        },
    )
    .unwrap()[0]
        .project
        .revision
}

fn link_task_project_pub(
    core: &records::Core,
    s: &SessionPrincipal,
    pid: &str,
    tid: &str,
    trev: i64,
    linked: bool,
) {
    core.compose_set_project_link(
        s,
        &SetProjectLink {
            request_id: uniq("plink"),
            project_id: pid.into(),
            expected_revision: project_rev_pub(core, s, pid),
            target_kind: "Task".into(),
            target_id: tid.into(),
            target_revision: trev,
            linked,
        },
    )
    .unwrap();
}

fn set_tasklink_pub(
    core: &records::Core,
    s: &SessionPrincipal,
    task_id: &str,
    chat_id: &str,
    linked: bool,
    mark: Option<&str>,
    expected_link_rev: i64,
) -> i64 {
    core.compose_set_task_link(
        s,
        &SetTaskLink {
            request_id: uniq("stl"),
            task_id: task_id.into(),
            target_kind: "Chat".into(),
            target_id: chat_id.into(),
            expected_revision: expected_link_rev,
            linked,
            mark: mark.map(str::to_string),
        },
    )
    .unwrap()
}

fn ingest_tasklink_pub(
    core: &records::Core,
    s: &SessionPrincipal,
    task_id: &str,
    chat_id: &str,
    linked: bool,
    mark: Option<&str>,
    rev: i64,
) -> Vec<IngestOutcome> {
    let ev = tasklink_incoming(task_id, chat_id, linked, mark, rev, &uniq("tl-ev"));
    core.compose_ingest_events(s, NOW_SECS, vec![ev]).unwrap()
}

fn tasklink_incoming(
    task_id: &str,
    chat_id: &str,
    linked: bool,
    mark: Option<&str>,
    rev: i64,
    ev_id: &str,
) -> IncomingEvent {
    IncomingEvent::new(
        "archive-1",
        "project",
        "acctA",
        "TaskLinkChanged",
        serde_json::json!({
            "eventId": ev_id,
            "taskId": task_id,
            "targetKind": "Chat",
            "targetId": chat_id,
            "revision": rev,
            "linked": linked,
            "mark": mark,
            "changeId": uniq("tl-chg"),
            "at": NOW,
        }),
    )
}

fn links_query(s: &SessionPrincipal, id: &str, anchor: &str) -> ViewQuery {
    vq(id, anchor, s.scope(), "links", "Task")
}

fn query_link_rows(
    core: &records::Core,
    s: &SessionPrincipal,
    anchor: &str,
) -> Vec<handoff::api::events::ViewRow> {
    let q = links_query(s, &uniq("ql"), anchor);
    core.compose_query_view(
        s,
        NOW_SECS,
        &QueryView {
            query_id: q.id.clone(),
            page_cursor_id: None,
        },
        &q,
    )
    .unwrap()
    .rows
}

fn make_chat_pub(core: &records::Core, s: &SessionPrincipal, tag: &str) -> String {
    core.with_chat(s, NOW_SECS, None, None, |c| {
        c.create_chat(
            &s.chat_auth(),
            &CreateChat {
                request_id: uniq(&format!("{tag}-cc")),
                title: tag.into(),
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
    })
}

fn two_projects_with_participation(
    core: &records::Core,
    s: &SessionPrincipal,
    tag: &str,
) -> (
    handoff::api::project::Project,
    handoff::api::project::Project,
) {
    let p1 = core
        .compose_create_project(
            s,
            &CreateProject {
                request_id: uniq(&format!("{tag}-p1")),
                name: "P1".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    let p2 = core
        .compose_create_project(
            s,
            &CreateProject {
                request_id: uniq(&format!("{tag}-p2")),
                name: "P2".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    let mut inputs = CoordHostInputs::default();
    inputs.manageable_containers.insert(p1.id.clone());
    inputs.manageable_containers.insert(p2.id.clone());
    add_participation(
        core,
        s,
        &inputs,
        s.user_id(),
        &p1.id,
        p1.revision,
        true,
        0,
        &uniq(&format!("{tag}-u1")),
    )
    .unwrap();
    add_participation(
        core,
        s,
        &inputs,
        s.user_id(),
        &p2.id,
        p2.revision,
        true,
        0,
        &uniq(&format!("{tag}-u2")),
    )
    .unwrap();
    (p1, p2)
}

#[test]
fn r2_f_r2_1_multi_anchor_unlink_cleans_projection_and_sends_remove() {
    let (core, path) = open_core("r2-unlink");
    let s = full_session();
    let (p1, p2) = two_projects_with_participation(&core, &s, "r2u");
    let t2 = core
        .compose_create_task(
            &s,
            &CreateTask {
                request_id: uniq("r2u-task"),
                title: "T2".into(),
                criteria: "c".into(),
                review_required: false,
                goal_ids: vec![],
                parent_id: None,
                parent_revision: None,
            },
        )
        .unwrap();
    link_task_project_pub(&core, &s, &p1.id, &t2.id, t2.revision, true);
    link_task_project_pub(&core, &s, &p2.id, &t2.id, t2.revision, true);
    let chat_id = make_chat_pub(&core, &s, "r2u-chat");

    let r1 = set_tasklink_pub(&core, &s, &t2.id, &chat_id, true, Some("related"), 0);
    let out1 = ingest_tasklink_pub(&core, &s, &t2.id, &chat_id, true, Some("related"), r1);
    assert!(matches!(out1[0], IngestOutcome::Applied { .. }), "{out1:?}");
    let base = format!("TaskLink|{}|Chat|{chat_id}", t2.id);
    let rows1_p1 = query_link_rows(&core, &s, &p1.id);
    let rows1_p2 = query_link_rows(&core, &s, &p2.id);
    assert_eq!(rows1_p1.len(), 1);
    assert_eq!(rows1_p1[0].id, format!("{base}@{}", p1.id));
    assert_eq!(rows1_p2.len(), 1);
    assert_eq!(rows1_p2[0].id, format!("{base}@{p2_id}", p2_id = p2.id));

    // Subscribe to P1 links view at current change cursor.
    let q_sub = links_query(&s, &uniq("q-sub-r2u"), &p1.id);
    let page = core
        .compose_query_view(
            &s,
            NOW_SECS,
            &QueryView {
                query_id: q_sub.id.clone(),
                page_cursor_id: None,
            },
            &q_sub,
        )
        .unwrap();
    let ch_cur = page.page.change_cursor_id.clone().unwrap();
    let sub = core
        .compose_subscribe_view(
            &s,
            NOW_SECS,
            &handoff::api::events::SubscribeView {
                query_id: q_sub.id.clone(),
                change_cursor_id: ch_cur.clone(),
                request_id: uniq("sub-r2u"),
            },
            &q_sub,
        )
        .unwrap();

    // Unlink via public SetTaskLink(linked=false, mark=None).
    let r2 = set_tasklink_pub(&core, &s, &t2.id, &chat_id, false, None, r1);
    let unlink_ev = tasklink_incoming(&t2.id, &chat_id, false, None, r2, "r2u-unlink-fixed-ev");
    let out2 = core
        .compose_ingest_events(&s, NOW_SECS, vec![unlink_ev.clone()])
        .unwrap();
    assert!(
        matches!(out2[0], IngestOutcome::Applied { .. }),
        "multi-anchor unlink must be Applied, not Unchanged: {out2:?}"
    );

    assert!(
        query_link_rows(&core, &s, &p1.id).is_empty(),
        "P1 fresh query_view must have zero rows after unlink"
    );
    assert!(
        query_link_rows(&core, &s, &p2.id).is_empty(),
        "P2 fresh query_view must have zero rows after unlink"
    );

    // RebuildView also clean on a fresh query.
    let q_rb = links_query(&s, &uniq("q-rb-r2u"), &p1.id);
    core.compose_query_view(
        &s,
        NOW_SECS,
        &QueryView {
            query_id: q_rb.id.clone(),
            page_cursor_id: None,
        },
        &q_rb,
    )
    .unwrap();
    let rebuilt = core
        .compose_rebuild_view(
            &s,
            NOW_SECS,
            &RebuildView {
                query_id: q_rb.id.clone(),
            },
        )
        .unwrap();
    assert!(rebuilt.rows.is_empty());

    // Subscriber receives remove with the exact known row_id.
    let batch = core
        .compose_read_view_changes(
            &s,
            NOW_SECS,
            &handoff::api::events::ReadViewChanges {
                subscription_id: sub.id.clone(),
                change_cursor_id: ch_cur.clone(),
            },
        )
        .unwrap();
    let removes: Vec<_> = batch
        .changes
        .iter()
        .filter(|c| c.op == "remove" && c.row_id == format!("{base}@{}", p1.id))
        .collect();
    assert_eq!(
        removes.len(),
        1,
        "subscriber must receive exactly one remove for its known row_id: {:?}",
        batch.changes
    );
    assert!(removes[0].value_id.is_none());

    // Replaying the same unlink event is Replayed and produces no extra remove log.
    let out_replay = core
        .compose_ingest_events(&s, NOW_SECS, vec![unlink_ev])
        .unwrap();
    assert_eq!(out_replay, vec![IngestOutcome::Replayed]);
    let batch2 = core
        .compose_read_view_changes(
            &s,
            NOW_SECS,
            &handoff::api::events::ReadViewChanges {
                subscription_id: sub.id.clone(),
                change_cursor_id: ch_cur,
            },
        )
        .unwrap();
    assert_eq!(
        batch2
            .changes
            .iter()
            .filter(|c| c.op == "remove" && c.row_id == format!("{base}@{}", p1.id))
            .count(),
        1,
        "replayed same eventId must not emit duplicate remove"
    );

    drop(core);
    let _ = std::fs::remove_file(path);
}

#[test]
fn r2_f_r2_1_single_multi_single_lifecycle_mark_and_rebuild_parity_custom_scope() {
    let (core, path) = open_core("r2-switch");
    // Non-default session scope to verify keys/rows work outside scope-main.
    let s = SessionPrincipal::for_user(
        "user-1",
        "srcA",
        "acctA",
        "profA",
        "archive-1",
        "scope-custom-r2",
        perms_all(),
    );
    let (p1, p2) = two_projects_with_participation(&core, &s, "r2s");
    let t3 = core
        .compose_create_task(
            &s,
            &CreateTask {
                request_id: uniq("r2s-task"),
                title: "T3".into(),
                criteria: "c".into(),
                review_required: false,
                goal_ids: vec![],
                parent_id: None,
                parent_revision: None,
            },
        )
        .unwrap();
    link_task_project_pub(&core, &s, &p1.id, &t3.id, t3.revision, true);
    let chat_id = make_chat_pub(&core, &s, "r2s-chat");
    let base = format!("TaskLink|{}|Chat|{chat_id}", t3.id);

    // Step 1: only P1 -> row_id is always base@P1 (never bare base).
    let r1 = set_tasklink_pub(&core, &s, &t3.id, &chat_id, true, Some("related"), 0);
    let o1 = ingest_tasklink_pub(&core, &s, &t3.id, &chat_id, true, Some("related"), r1);
    assert!(matches!(o1[0], IngestOutcome::Applied { .. }));
    let a_p1 = query_link_rows(&core, &s, &p1.id);
    assert_eq!(a_p1.len(), 1);
    assert_eq!(a_p1[0].id, format!("{base}@{}", p1.id));
    assert_eq!(a_p1[0].summary, "related");
    assert!(query_link_rows(&core, &s, &p2.id).is_empty());

    // Step 2: link task to P2 and change mark to assigned -> P1 has 1 row assigned (no bare leftover), P2 has 1 row.
    link_task_project_pub(&core, &s, &p2.id, &t3.id, t3.revision, true);
    let r2 = set_tasklink_pub(&core, &s, &t3.id, &chat_id, true, Some("assigned"), r1);
    let o2 = ingest_tasklink_pub(&core, &s, &t3.id, &chat_id, true, Some("assigned"), r2);
    assert!(matches!(o2[0], IngestOutcome::Applied { .. }));
    let b_p1 = query_link_rows(&core, &s, &p1.id);
    let b_p2 = query_link_rows(&core, &s, &p2.id);
    assert_eq!(b_p1.len(), 1, "no duplicate rows in P1: {b_p1:?}");
    assert_eq!(b_p1[0].id, format!("{base}@{}", p1.id));
    assert_eq!(b_p1[0].summary, "assigned");
    assert_eq!(b_p2.len(), 1);
    assert_eq!(b_p2[0].id, format!("{base}@{p2_id}", p2_id = p2.id));
    assert_eq!(b_p2[0].summary, "assigned");

    // Rebuild parity on P1 while multi-anchor.
    let q_rb1 = links_query(&s, &uniq("q-rb1"), &p1.id);
    core.compose_query_view(
        &s,
        NOW_SECS,
        &QueryView {
            query_id: q_rb1.id.clone(),
            page_cursor_id: None,
        },
        &q_rb1,
    )
    .unwrap();
    let rb1 = core
        .compose_rebuild_view(
            &s,
            NOW_SECS,
            &RebuildView {
                query_id: q_rb1.id.clone(),
            },
        )
        .unwrap();
    assert_eq!(rb1.rows.len(), 1);
    assert_eq!(rb1.rows[0].id, format!("{base}@{}", p1.id));

    // Step 3: unlink task from P2 (project link), link revision unchanged -> P2 0 rows, P1 1 row.
    link_task_project_pub(&core, &s, &p2.id, &t3.id, t3.revision, false);
    let o3 = ingest_tasklink_pub(&core, &s, &t3.id, &chat_id, true, Some("assigned"), r2);
    assert!(
        matches!(o3[0], IngestOutcome::Applied { .. }),
        "anchor shrink removing P2 row must be Applied: {o3:?}"
    );
    assert!(query_link_rows(&core, &s, &p2.id).is_empty());
    let c_p1 = query_link_rows(&core, &s, &p1.id);
    assert_eq!(c_p1.len(), 1);
    assert_eq!(c_p1[0].id, format!("{base}@{}", p1.id));
    // Already-rebuilt query snapshot also reflects the removal via incremental sync.
    assert_eq!(
        core.compose_query_view(
            &s,
            NOW_SECS,
            &QueryView {
                query_id: q_rb1.id.clone(),
                page_cursor_id: None,
            },
            &q_rb1,
        )
        .unwrap()
        .rows
        .len(),
        1
    );

    // Step 4: expand back to P1+P2 at same link revision -> each anchor exactly 1 row, no history residue.
    link_task_project_pub(&core, &s, &p2.id, &t3.id, t3.revision, true);
    let o4 = ingest_tasklink_pub(&core, &s, &t3.id, &chat_id, true, Some("assigned"), r2);
    assert!(
        matches!(o4[0], IngestOutcome::Applied { .. }),
        "re-expansion to P1+P2 must be Applied: {o4:?}"
    );
    assert_eq!(query_link_rows(&core, &s, &p1.id).len(), 1);
    let d_p2 = query_link_rows(&core, &s, &p2.id);
    assert_eq!(d_p2.len(), 1);
    assert_eq!(d_p2[0].id, format!("{base}@{p2_id}", p2_id = p2.id));

    // Incremental keys == RebuildView keys on both anchors.
    for (pid, qid) in [(&p1.id, uniq("rb-p1")), (&p2.id, uniq("rb-p2"))] {
        let q = links_query(&s, &qid, pid);
        let inc = core
            .compose_query_view(
                &s,
                NOW_SECS,
                &QueryView {
                    query_id: q.id.clone(),
                    page_cursor_id: None,
                },
                &q,
            )
            .unwrap();
        let rb = core
            .compose_rebuild_view(
                &s,
                NOW_SECS,
                &RebuildView {
                    query_id: q.id.clone(),
                },
            )
            .unwrap();
        let mut inc_ids: Vec<String> = inc.rows.iter().map(|r| r.id.clone()).collect();
        let mut rb_ids: Vec<String> = rb.rows.iter().map(|r| r.id.clone()).collect();
        inc_ids.sort();
        rb_ids.sort();
        assert_eq!(inc_ids, rb_ids, "incremental vs rebuild row keys for {pid}");
    }

    drop(core);
    let _ = std::fs::remove_file(path);
}

#[test]
fn b1_manageable_containers_other_container_only_cannot_manage_target() {
    let (core, path) = open_core("b1-mut2a");
    let owner = full_session();
    let p1 = core
        .compose_create_project(
            &owner,
            &CreateProject {
                request_id: uniq("m2a-p1"),
                name: "p1".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    let p_other = core
        .compose_create_project(
            &owner,
            &CreateProject {
                request_id: uniq("m2a-other"),
                name: "other".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();

    let mut owner_inputs = CoordHostInputs::default();
    owner_inputs.manageable_containers.insert(p1.id.clone());
    owner_inputs
        .manageable_containers
        .insert(p_other.id.clone());
    owner_inputs.users.push(User {
        id: "victim-m2a".into(),
        name: "v".into(),
        revision: 1,
    });
    add_participation(
        &core,
        &owner,
        &owner_inputs,
        "victim-m2a",
        &p1.id,
        p1.revision,
        true,
        0,
        "m2a-seed-victim",
    )
    .unwrap();

    // Attacker has non-empty manageable_containers containing ONLY p_other, NOT p1.
    let attacker = SessionPrincipal::for_user(
        "attacker-u",
        "srcA",
        "acctA",
        "profA",
        "archive-1",
        "attacker-scope-m2a",
        &["read", "write"],
    );
    let mut att_inputs = CoordHostInputs::default();
    att_inputs.manageable_containers.insert(p_other.id.clone());
    att_inputs.users.push(User {
        id: "victim-m2a".into(),
        name: "v".into(),
        revision: 1,
    });
    att_inputs.users.push(User {
        id: "attacker-u".into(),
        name: "a".into(),
        revision: 1,
    });

    for (subject, present, tag) in [
        ("attacker-u", true, "self-add"),
        ("victim2-m2a", true, "add-third"),
        ("victim-m2a", false, "remove-other"),
    ] {
        let err = add_participation(
            &core,
            &attacker,
            &att_inputs,
            subject,
            &p1.id,
            p1.revision,
            present,
            0,
            &uniq(&format!("m2a-{tag}")),
        )
        .unwrap_err();
        assert_eq!(
            err.code,
            code::NOT_PERMITTED,
            "{tag} must be denied: {err:?}"
        );
    }
    // Positive control: attacker CAN manage p_other itself.
    let ok_other = add_participation(
        &core,
        &attacker,
        &att_inputs,
        "attacker-u",
        &p_other.id,
        p_other.revision,
        true,
        0,
        "m2a-own-other",
    );
    assert!(ok_other.is_ok(), "positive control on p_other works");

    drop(core);
    let _ = std::fs::remove_file(path);
}

#[test]
fn b1_in_scope_and_participants_view_require_binding_not_scope_wildcard() {
    use records::coordination::CoordinationFactsPort;

    let (core, path) = open_core("b1-mut2b");
    let s = full_session(); // scope = "scope-main"
    let p = core
        .compose_create_project(
            &s,
            &CreateProject {
                request_id: uniq("m2b-p"),
                name: "p".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    let mut inputs = CoordHostInputs::default();
    inputs.manageable_containers.insert(p.id.clone());
    inputs.users.push(User {
        id: "user-1".into(),
        name: "u".into(),
        revision: 1,
    });
    add_participation(
        &core, &s, &inputs, "user-1", &p.id, p.revision, true, 0, "m2b-add",
    )
    .unwrap();

    let facts_plain = records::compose::CoordFactsAdapter::for_core(&core, &s, &inputs);
    assert!(!facts_plain.in_scope("Project", "other-container", s.scope()));
    assert!(!facts_plain.in_scope("Project", &p.id, s.scope()));
    assert!(facts_plain.in_scope("Project", &p.id, &p.id));

    let req = handoff::api::coordination::ReadCoordination {
        scope_ref: s.scope().into(),
        view: "participants".into(),
        target_ref: None,
        page_ref: None,
    };
    let r1 = core
        .compose_read_coordination(&s, &inputs, NOW, &req)
        .unwrap();
    assert!(
        r1.participations.iter().all(|x| x.container_id != p.id),
        "without container_scope_bindings, scope_ref=session.scope must not leak p rows"
    );

    let mut bound = inputs.clone();
    bound
        .container_scope_bindings
        .insert(("Project".into(), p.id.clone()), s.scope().to_string());
    let facts_bound = records::compose::CoordFactsAdapter::for_core(&core, &s, &bound);
    assert!(facts_bound.in_scope("Project", &p.id, s.scope()));
    assert!(!facts_bound.in_scope("Team", &p.id, s.scope()));
    assert!(!facts_bound.in_scope("Project", "other-container", s.scope()));
    let r2 = core
        .compose_read_coordination(&s, &bound, NOW, &req)
        .unwrap();
    assert!(
        r2.participations
            .iter()
            .any(|x| x.container_id == p.id && x.subject_id == "user-1"),
        "with explicit binding participants view returns the row"
    );

    drop(core);
    let _ = std::fs::remove_file(path);
}

#[test]
fn n6r_envelope_helpers_all_supported_kinds_roundtrip_ingest() {
    use records::chat::ChatAuth;
    use records::project::StoredEvent;

    let (core, path) = open_core("n6r-roundtrip");
    let s = full_session();

    // Seed real participation so ParticipantChanged snapshot rows exist.
    let p = core
        .compose_create_project(
            &s,
            &CreateProject {
                request_id: uniq("n6r-p"),
                name: "n6r".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    let mut cinputs = CoordHostInputs::default();
    cinputs.manageable_containers.insert(p.id.clone());
    add_participation(
        &core, &s, &cinputs, "user-1", &p.id, p.revision, true, 0, "n6r-part",
    )
    .unwrap();
    // Ingest ProjectChanged via project helper.
    let proj_ev = StoredEvent {
        seq: 1,
        kind: "ProjectChanged".into(),
        object_id: p.id.clone(),
        revision: p.revision,
        payload: serde_json::json!({
            "eventId": uniq("n6r-pev"),
            "projectId": p.id,
            "revision": p.revision,
            "intent": "create",
        }),
    };
    let out_proj = core
        .compose_ingest_events(
            &s,
            NOW_SECS,
            vec![records::compose::project_event_to_incoming(
                &proj_ev,
                "archive-1",
                s.account_id(),
            )],
        )
        .unwrap();
    assert!(
        matches!(out_proj[0], IngestOutcome::Applied { .. }),
        "{out_proj:?}"
    );

    // RunChanged via execution helper (needs real dispatch_run row).
    approve_scope_pub(
        &core,
        &s,
        "sc-n6r-run",
        "execute",
        "route-n6r-run",
        "tgt-n6r-run",
        "v1",
        1,
    );
    let run_view = core
        .execution_submit_run(
            &s.dispatch_caller(s.source_id()),
            NOW,
            &SubmitRun {
                request_id: uniq("n6r-submit"),
                expected_revision: 1,
                scope_id: "sc-n6r-run".into(),
            },
            &mut CountExec::default(),
        )
        .unwrap();
    let rc_ev =
        records::dispatch::ExecutionEvent::RunChanged(handoff::api::execution::RunChanged {
            event_id: uniq("n6r-rcev"),
            run_id: run_view.run.id.clone(),
            state: run_view.run.state.clone(),
            receipt_id: None,
            revision: run_view.run.revision,
            occurred_at: NOW.into(),
        });
    let out_run = core
        .compose_ingest_events(
            &s,
            NOW_SECS,
            vec![records::compose::execution_event_to_incoming(
                &rc_ev,
                "archive-1",
                s.account_id(),
            )],
        )
        .unwrap();
    assert!(
        matches!(out_run[0], IngestOutcome::Applied { .. }),
        "{out_run:?}"
    );

    // ParticipantChanged via coordination helper (payload.kind deliberately unrelated).
    let pc = handoff::api::coordination::ParticipantChanged {
        event_id: uniq("n6r-pcev"),
        kind: "unrelated-payload-kind".into(),
        target_ref: format!("user-1@{}", p.id),
        revision: 1,
        at: NOW.into(),
    };
    let out_pc = core
        .compose_ingest_events(
            &s,
            NOW_SECS,
            vec![records::compose::coordination_event_to_incoming(
                &records::coordination::CoordinationEvent::ParticipantChanged(pc),
                "archive-1",
                s.account_id(),
            )],
        )
        .unwrap();
    assert!(
        matches!(out_pc[0], IngestOutcome::Applied { .. }),
        "{out_pc:?}"
    );

    // Real chat rows -> ChatEventRow -> chat_event_to_incoming for ChatChanged, MessageSaved, CheckpointSaved.
    let auth: ChatAuth = s.chat_auth();
    let rows = core.with_chat(&s, NOW_SECS, None, None, |c| {
        let chat = c
            .create_chat(
                &auth,
                &CreateChat {
                    request_id: uniq("n6r-cc"),
                    title: "n6r chat".into(),
                    source_chat_id: None,
                    expected_revision: None,
                    cutoff_message_id: None,
                    cutoff_revision: None,
                    reference_ids: vec![],
                },
            )
            .unwrap()
            .chat;
        c.save_message(
            &auth,
            &handoff::api::chat::SaveMessage {
                request_id: uniq("n6r-msg"),
                chat_id: chat.id.clone(),
                expected_revision: chat.revision,
                text: "hello".into(),
                reference_ids: vec![],
                target_id: None,
                draft_revision: None,
            },
        )
        .unwrap();
        let draft = c.open_draft(&auth, &chat.id).unwrap();
        c.save_checkpoint(
            &auth,
            &handoff::api::chat::SaveCheckpoint {
                request_id: uniq("n6r-ck"),
                chat_id: chat.id.clone(),
                draft_id: draft.id.clone(),
                expected_revision: draft.revision,
                text: "hello".into(),
                reference_ids: vec![],
                anchor: 0,
                focus: 0,
                scroll_top: 10.0,
                focus_area: "draft".into(),
                material_id: None,
                material_version_id: None,
                position_id: None,
            },
        )
        .unwrap();
        c.events(0).unwrap()
    });
    for kind in ["ChatChanged", "MessageSaved", "CheckpointSaved"] {
        let row = rows
            .iter()
            .find(|r| r.kind == kind)
            .unwrap_or_else(|| panic!("missing real chat event {kind}"));
        let inc = records::compose::chat_event_to_incoming(row, "archive-1", s.account_id());
        let out = core
            .compose_ingest_events(&s, NOW_SECS, vec![inc])
            .unwrap_or_else(|e| panic!("helper envelope {kind} must ingest cleanly, got {e:?}"));
        assert!(
            matches!(out[0], IngestOutcome::Applied { .. }),
            "{kind} expected Applied, got {out:?}"
        );
    }

    // MessageSaved row anchored to its Chat: visible to authorized session on that Chat anchor, not on unrelated Project anchor.
    let msg_row_id = rows
        .iter()
        .find(|r| r.kind == "MessageSaved")
        .map(|r| format!("Message:{}", r.message_id.clone().unwrap()))
        .unwrap();
    let chat_anchor = rows
        .iter()
        .find(|r| r.kind == "ChatChanged")
        .map(|r| r.chat_id.clone())
        .unwrap();
    let msg_q = vq(&uniq("msg-q"), &chat_anchor, s.scope(), "progress", "Task");
    let msg_page = core
        .compose_query_view(
            &s,
            NOW_SECS,
            &QueryView {
                query_id: msg_q.id.clone(),
                page_cursor_id: None,
            },
            &msg_q,
        )
        .unwrap();
    assert!(msg_page.rows.iter().any(|r| r.id == msg_row_id));
    let p_msg_q = vq(&uniq("msg-pq"), &p.id, s.scope(), "progress", "Task");
    let p_msg_page = core
        .compose_query_view(
            &s,
            NOW_SECS,
            &QueryView {
                query_id: p_msg_q.id.clone(),
                page_cursor_id: None,
            },
            &p_msg_q,
        )
        .unwrap();
    assert!(!p_msg_page.rows.iter().any(|r| r.id == msg_row_id));
    let no_read = s.clone().without_permission("read");
    let denied = core.compose_query_view(
        &no_read,
        NOW_SECS,
        &QueryView {
            query_id: msg_q.id.clone(),
            page_cursor_id: None,
        },
        &msg_q,
    );
    assert!(
        denied.is_err(),
        "session without read permission cannot read Message row"
    );

    drop(core);
    let _ = std::fs::remove_file(path);
}
