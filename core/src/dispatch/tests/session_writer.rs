//! Two independent Core connections, real resume previews and counted synthetic sends.
use super::super::{store, RunApprovalObservation, KIND_ACCEPTED, KIND_SUCCEEDED, RUN_UNKNOWN};
use super::concurrent::prepare;
use super::{caller, obs_at, submit_req, temp_dispatch_db, MockExec, EXP, NOW};
use crate::harness::{
    CatalogPage, CatalogRequest, HarnessPort, InspectRequest, NativeObservation, ScopeFacts,
    ScopeSnapshot, SubscribeRequest,
};
use crate::Core;
use handoff::api::code;
use handoff::api::harness::{Harness, PreviewSessionRoute, RefreshHarnessCapabilities};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Barrier;

mod legacy;

struct Database(std::path::PathBuf);
impl Database {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = temp_dispatch_db(&format!("w5-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn open(&self) -> Core {
        Core::open(&self.0.join("sessions.sqlite")).unwrap()
    }
}
impl Drop for Database {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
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
            model_ids: vec!["model".into()],
            actions: vec!["new".into(), "resume".into(), "send".into()],
            evidence_id: "catalog".into(),
            observed_at: NOW.into(),
            expires_at: EXP.into(),
        })
    }

    fn inspect(&mut self, _: &InspectRequest) -> Option<NativeObservation> {
        panic!("unexpected inspection")
    }

    fn subscribe(&mut self, _: &SubscribeRequest) -> Option<String> {
        panic!("unexpected subscription")
    }

    fn unsubscribe(&mut self, _: &str) {
        panic!("unexpected unsubscribe")
    }
}

fn environment(core: &mut Core) -> ScopeSnapshot {
    environment_for(core, &caller())
}

fn environment_for(core: &mut Core, c: &super::DispatchCaller) -> ScopeSnapshot {
    core.harness_register(
        &Harness {
            id: "env".into(),
            revision: 1,
            display_name: "same display name".into(),
            source_id: c.source_id.clone(),
            account_id: c.account_id.clone(),
            profile_id: c.profile_id.clone(),
            client_version: "1".into(),
            protocol_version: "1".into(),
        },
        None,
    )
    .unwrap();
    core.execution_register_read_grant("read", &c.source_id, &c.account_id, &c.profile_id, EXP)
        .unwrap();
    let scope = core
        .harness_select_scope(
            "chat",
            "env",
            None,
            ScopeFacts {
                host_id: "host".into(),
                root_id: "root".into(),
                directory_id: "dir".into(),
                online: true,
                compatible: true,
                bounded: true,
                can_create_independent: true,
                ..Default::default()
            },
        )
        .unwrap();
    core.harness_refresh_capabilities(
        &mut Catalog,
        NOW,
        &RefreshHarnessCapabilities {
            request_id: "catalog".into(),
            harness_id: scope.harness_id.clone(),
            scope_id: scope.scope_id.clone(),
            selection: scope.selection,
        },
    )
    .unwrap();
    scope
}

fn bind(core: &mut Core, scope: &ScopeSnapshot, native: &str, run: &str) -> String {
    let intent = core
        .harness_register_intent(
            &scope.chat_id,
            &scope.harness_id,
            "new",
            None,
            None,
            &scope.scope_id,
            Some(run),
        )
        .unwrap();
    core.harness_bind_session(&intent, native, run, true)
        .unwrap()
        .id
}

fn alias(core: &mut Core, scope: &ScopeSnapshot, session: &str) -> String {
    core.harness_preview_route(
        NOW,
        &PreviewSessionRoute {
            chat_id: scope.chat_id.clone(),
            harness_id: scope.harness_id.clone(),
            selection: scope.selection,
            mode: "resume".into(),
            scope_id: scope.scope_id.clone(),
            model_id: Some("model".into()),
            session_id: Some(session.into()),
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

fn ledger(core: &Core) -> [i64; 3] {
    core.db
        .query_row(
            "SELECT (SELECT count(*) FROM dispatch_run WHERE writer_held=1),
                (SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL),
                (SELECT count(*) FROM dispatch_request WHERE action='SubmitRun')",
            [],
            |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?]),
        )
        .unwrap()
}

#[test]
fn w5_s07_normal() {
    let db = Database::new();
    let mut core = db.open();
    let scope = environment(&mut core);
    let session = bind(&mut core, &scope, "native-a", "initial-a");
    let first = alias(&mut core, &scope, &session);
    let second = alias(&mut core, &scope, &session);
    assert_ne!(first, second);
    prepare(&mut core, "a", &first);
    prepare(&mut core, "b", &second);
    let independent = bind(&mut core, &scope, "native-b", "initial-b");
    let third = alias(&mut core, &scope, &independent);
    prepare(&mut core, "other", &third);

    // Both aliases have distinct origins, targets, requests and grants.
    let start = Barrier::new(2);
    let results = std::thread::scope(|threads| {
        let peers = [("a", db.open()), ("b", db.open())];
        let workers = peers.map(|(id, peer)| {
            let start = &start;
            threads.spawn(move || {
                let mut port = MockExec::ready();
                start.wait();
                let result =
                    peer.execution_submit_run(&caller(), NOW, &submit_req(id, id), &mut port);
                (
                    id,
                    result,
                    [
                        port.acquire_calls,
                        port.start_calls,
                        port.send_calls,
                        port.release_calls,
                    ],
                )
            })
        });
        workers.map(|w| w.join().unwrap())
    });
    let sends: usize = results.iter().map(|(_, _, counts)| counts[2]).sum();
    assert_eq!((ledger(&core), sends), ([1, 1, 1], 1));
    for (id, result, counts) in results {
        let grant = store::grant_for_scope(&core.db, id, 1).unwrap().unwrap();
        match result {
            Ok(view) => {
                assert!(!view.replayed);
                assert_eq!(view.run.state, RUN_UNKNOWN);
                assert_eq!(grant.spent_by, Some(view.run.id));
                assert_eq!(counts, [1; 4]);
            }
            Err(err) => {
                assert_eq!(err.code, code::WRITE_LOCK_HELD);
                assert!(grant.spent_by.is_none());
                assert!(store::request(&core.db, id).unwrap().is_none());
                assert_eq!(counts, [0; 4]);
            }
        }
    }
    let mut port = MockExec::ready();
    port.send_accept = true;
    let other = core
        .execution_submit_run(&caller(), NOW, &submit_req("other", "other"), &mut port)
        .unwrap();
    assert_eq!(other.run.state, KIND_ACCEPTED);
    assert_eq!((port.send_calls, ledger(&core)), (1, [2, 2, 2]));
}

fn reject(core: &Core, scope: &str, id: &str, expected: &str) {
    let mut port = MockExec::ready();
    let before = ledger(core);
    let err = core
        .execution_submit_run(&caller(), NOW, &submit_req(scope, id), &mut port)
        .unwrap_err();
    assert_eq!(err.code, expected);
    assert_eq!(port.external_calls(), 0);
    assert_eq!(ledger(core), before);
    assert!(store::request(&core.db, id).unwrap().is_none());
}

#[test]
fn w5_s07_reject() {
    legacy::assert_blocked_during_send();

    let db = Database::new();
    let mut core = db.open();
    let scope = environment(&mut core);
    let session = bind(&mut core, &scope, "native", "initial");
    let route = alias(&mut core, &scope, &session);
    prepare(&mut core, "owner", &route);
    let run = super::submit_lost(&mut core, &caller(), "owner", "original");
    drop(core);

    let mut core = db.open();
    let renamed = alias(&mut core, &scope, &session);
    prepare(&mut core, "next", &renamed);
    prepare(&mut core, "raw", "native");
    reject(&core, "next", "after-reopen", code::WRITE_LOCK_HELD);
    reject(&core, "raw", "direct", code::WRITE_LOCK_HELD);
    reject(&core, "owner", "spent", code::AUTHORIZATION_SPENT);
    let accepted = obs_at(&run, &route, "accept", KIND_ACCEPTED);
    assert!(
        core.execution_observe_receipt(NOW, &accepted)
            .unwrap()
            .recorded
    );
    reject(&core, "next", "accepted", code::WRITE_LOCK_HELD);
    let approval = core
        .execution_record_run_approval(
            NOW,
            &RunApprovalObservation {
                run_id: run.id.clone(),
                scope_id: "owner".into(),
                route_id: route.clone(),
                generation: 1,
                item_id: "item".into(),
                native_approval_id: "approve".into(),
                expires_at: EXP.into(),
            },
        )
        .unwrap();
    let terminal = obs_at(&run, &route, "end", KIND_SUCCEEDED);
    assert!(
        core.execution_observe_receipt(NOW, &terminal)
            .unwrap()
            .recorded
    );
    drop(core);

    let core = db.open();
    reject(&core, "next", "unresolved", code::WRITE_LOCK_HELD);
    assert_eq!(ledger(&core), [1, 1, 1]);
    let resolved = core
        .execution_resolve_approval_externally(NOW, &approval.id, "deny")
        .unwrap();
    assert_eq!(ledger(&core), [0, 1, 1]);
    reject(&core, "owner", "spent-again", code::AUTHORIZATION_SPENT);
    let mut port = MockExec::ready();
    let fresh = core
        .execution_submit_run(&caller(), NOW, &submit_req("next", "fresh"), &mut port)
        .unwrap();
    assert_ne!(fresh.run.id, run.id);
    assert!(
        !core
            .execution_observe_receipt(NOW, &terminal)
            .unwrap()
            .recorded
    );
    assert_eq!(
        core.execution_resolve_approval_externally(NOW, &approval.id, "deny")
            .unwrap(),
        resolved
    );
    assert!(
        core.execution_submit_run(&caller(), NOW, &submit_req("owner", "original"), &mut port)
            .unwrap()
            .replayed
    );
    reject(&core, "raw", "late", code::WRITE_LOCK_HELD);
    assert_eq!((port.send_calls, ledger(&core)), (1, [1, 2, 2]));
}

#[test]
fn writer_recognizes_preexisting_routes_and_late_native_binding() {
    let mut core = Core::memory().unwrap();
    let scope = environment(&mut core);
    prepare(&mut core, "creator", "opaque-new-route");
    let created = super::submit_lost(&mut core, &caller(), "creator", "new-thread");
    assert!(created.session_id.is_none());

    // SessionBound is durable before the optional RunContext backfill.
    let session = bind(&mut core, &scope, "native", &created.id);
    let route = alias(&mut core, &scope, &session);
    prepare(&mut core, "resume", &route);
    reject(&core, "resume", "before-backfill", code::WRITE_LOCK_HELD);
    core.execution_bind_run_context(
        &created.id,
        &super::super::RunContext {
            session_id: Some(session.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    reject(&core, "resume", "after-backfill", code::WRITE_LOCK_HELD);
    let end = obs_at(&created, "opaque-new-route", "end", KIND_SUCCEEDED);
    assert!(core.execution_observe_receipt(NOW, &end).unwrap().recorded);

    let resumed = super::submit_lost(&mut core, &caller(), "resume", "resumed");
    assert_eq!(resumed.session_id.as_ref(), Some(&session));
    // Before W5, direct SubmitRun retained only the immutable route reference.
    core.db
        .execute(
            "UPDATE dispatch_run SET session_id=NULL WHERE id=?",
            [&resumed.id],
        )
        .unwrap();
    let another = alias(&mut core, &scope, &session);
    prepare(&mut core, "duplicate", &another);
    reject(&core, "duplicate", "old-row", code::WRITE_LOCK_HELD);
}

#[test]
fn native_writer_cannot_be_overridden_by_a_preview_or_old_generation() {
    let mut core = Core::memory().unwrap();
    let scope = environment(&mut core);
    let session = bind(&mut core, &scope, "native", "initial");
    let route = alias(&mut core, &scope, &session);
    prepare(&mut core, "resume", &route);
    core.harness_note_writer(&session, "external").unwrap();
    reject(&core, "resume", "taken", code::WRITE_LOCK_HELD);
    core.harness_clear_writer(&session).unwrap();
    core.harness_advance_generation("env", None, NOW).unwrap();
    reject(&core, "resume", "old-generation", code::REVISION_MISMATCH);
    assert_eq!(ledger(&core), [0; 3]);
}

#[test]
fn overlapping_native_sends_do_not_require_a_shared_process_lock() {
    let db = Database::new();
    let mut core = db.open();
    let scope = environment(&mut core);
    for name in ["alice", "bob"] {
        let session = bind(&mut core, &scope, name, &format!("initial-{name}"));
        let route = alias(&mut core, &scope, &session);
        prepare(&mut core, name, &route);
    }
    // The second connection finishes while the first is inside send.
    let peer = db.open();
    let mut port = MockExec::ready();
    port.on_send = Some(Box::new(move || {
        let mut other = MockExec::ready();
        other.send_accept = true;
        let view = peer
            .execution_submit_run(&caller(), NOW, &submit_req("bob", "bob"), &mut other)
            .unwrap();
        assert_eq!(view.run.state, KIND_ACCEPTED);
        assert_eq!((other.send_calls, other.release_calls), (1, 1));
    }));
    let view = core
        .execution_submit_run(&caller(), NOW, &submit_req("alice", "alice"), &mut port)
        .unwrap();
    assert_eq!(view.run.state, RUN_UNKNOWN);
    assert_eq!((port.send_calls, port.release_calls), (1, 1));
    assert_eq!(ledger(&core), [2, 2, 2]);
}

#[test]
fn losing_native_authority_during_start_keeps_unknown_without_sending() {
    let db = Database::new();
    let mut core = db.open();
    let scope = environment(&mut core);
    let session = bind(&mut core, &scope, "native", "initial");
    let route = alias(&mut core, &scope, &session);
    let other = alias(&mut core, &scope, &session);
    prepare(&mut core, "resume", &route);
    prepare(&mut core, "next", &other);
    let mut peer = db.open();
    let mut port = MockExec::ready();
    let taken = session.clone();
    port.on_start = Some(Box::new(move || {
        peer.harness_note_writer(&taken, "external").unwrap();
    }));
    let view = core
        .execution_submit_run(&caller(), NOW, &submit_req("resume", "q"), &mut port)
        .unwrap();
    assert_eq!(view.run.state, RUN_UNKNOWN);
    assert_eq!(
        (
            port.acquire_calls,
            port.start_calls,
            port.send_calls,
            port.release_calls
        ),
        (1, 1, 0, 1)
    );
    core.harness_clear_writer(&session).unwrap();
    reject(&core, "next", "take-over", code::WRITE_LOCK_HELD);
    assert_eq!(ledger(&core), [1, 1, 1]);
}

#[test]
fn raw_writer_fences_resume_but_separate_accounts_can_use_the_same_handle() {
    let mut core = Core::memory().unwrap();
    let scope = environment(&mut core);
    let session = bind(&mut core, &scope, "native", "initial");
    let route = alias(&mut core, &scope, &session);
    prepare(&mut core, "raw", "native");
    prepare(&mut core, "other", &route);
    let owner = super::submit_lost(&mut core, &caller(), "raw", "send");
    assert_eq!(owner.session_id.as_ref(), Some(&session));
    reject(&core, "other", "busy", code::WRITE_LOCK_HELD);

    let mut different = caller();
    different.account_id = "separate".into();
    super::granted_scope(&mut core, &different, "foreign", "send", &route);
    let mut port = MockExec::ready();
    let err = core
        .execution_submit_run(
            &different,
            NOW,
            &submit_req("foreign", "mismatch"),
            &mut port,
        )
        .unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    assert_eq!(port.external_calls(), 0);
    super::granted_scope(&mut core, &different, "independent", "send", "native");
    let separate = super::submit_lost(&mut core, &different, "independent", "parallel");
    assert!(separate.session_id.is_none());
    assert_eq!(ledger(&core), [2, 2, 2]);
}
