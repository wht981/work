//! The compatibility entry takes a native thread, never the resume preview ID.
use super::super::{caller, granted_scope, submit_lost, DispatchCaller};
use super::{
    alias, bind, environment_for, ledger, obs_at, submit_req, Database, MockExec,
    RunApprovalObservation, EXP, KIND_ACCEPTED, KIND_SUCCEEDED, NOW,
};
use crate::{Core, Outcome};
use handoff::Request;
use mock_codex::Wire;
use mock_pool::PoolStub;

fn subject(req: &Request) -> DispatchCaller {
    let mut who = caller();
    who.source_id.clone_from(&req.source);
    who.account_id.clone_from(&req.account);
    who.profile_id.clone_from(&req.profile);
    who
}

fn legacy_peer(db: &Database, req: &Request) -> Core<PoolStub, Wire> {
    let peer = db.open().with_ports(PoolStub::default(), Wire::default());
    peer.mock_approve(req, 20).unwrap();
    peer
}

fn assert_busy(peer: &mut Core<PoolStub, Wire>, req: &Request) {
    let outcome = peer.dispatch(req, 10).unwrap();
    let calls = (peer.pool.requests, peer.pool.starts, peer.wire.sent.len());
    let writes: (bool, i64) = peer
        .db
        .query_row(
            "SELECT spent, (SELECT count(*) FROM attempts WHERE id=?1) FROM grants WHERE id=?1",
            [&req.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (outcome, calls, writes),
        (Outcome::Busy, (0, 0, 0), (false, 0))
    );
}

fn assert_accepted_once(peer: &mut Core<PoolStub, Wire>, req: &Request) {
    let outcome = peer.dispatch(req, 10).unwrap();
    assert!(matches!(outcome, Outcome::Accepted(_)));
    assert_eq!(peer.dispatch(req, 11).unwrap(), outcome);
    assert_eq!(
        (peer.pool.requests, peer.pool.starts, peer.wire.sent.len()),
        (1, 1, 1)
    );
}

fn resume(core: &mut Core, who: &DispatchCaller, native: &str) -> (String, String) {
    let scope = environment_for(core, who);
    let session = bind(core, &scope, native, "initial");
    let route = alias(core, &scope, &session);
    assert_ne!(route, native);
    granted_scope(core, who, "resume", "send", &route);
    (session, route)
}

// Run this interleaving in the named W5 rejection case as well as testing
// the lost-receipt and pending-approval states below.
pub(super) fn assert_blocked_during_send() {
    let db = Database::new();
    let mut core = db.open();
    let req = handoff::sample().request;
    let who = subject(&req);
    resume(&mut core, &who, &req.thread);
    let mut peer = legacy_peer(&db, &req);
    let mut port = MockExec::ready();
    port.on_send = Some(Box::new(move || assert_busy(&mut peer, &req)));
    core.execution_submit_run(&who, NOW, &submit_req("resume", "owner"), &mut port)
        .unwrap();
    assert!(port.on_send.is_none());
    assert_eq!((port.send_calls, ledger(&core)), (1, [1, 1, 1]));
}

#[test]
fn legacy_writer_blocks_a_later_resume_before_grant_spend() {
    let db = Database::new();
    let mut core = db.open();
    let req = handoff::sample().request;
    let who = subject(&req);
    resume(&mut core, &who, &req.thread);
    assert_accepted_once(&mut legacy_peer(&db, &req), &req);

    let mut port = MockExec::ready();
    let err = core
        .execution_submit_run(&who, NOW, &submit_req("resume", "loser"), &mut port)
        .unwrap_err();
    assert_eq!(err.code, handoff::api::code::WRITE_LOCK_HELD);
    assert_eq!((port.external_calls(), ledger(&core)), (0, [0; 3]));
}

#[test]
fn legacy_dispatch_cannot_bypass_an_unknown_resume_writer() {
    let db = Database::new();
    let mut core = db.open();
    let req = handoff::sample().request;
    let who = subject(&req);
    let (session, _) = resume(&mut core, &who, &req.thread);
    let owner = submit_lost(&mut core, &who, "resume", "owner");
    assert_eq!(owner.session_id.as_ref(), Some(&session));

    let mut peer = legacy_peer(&db, &req);
    assert_busy(&mut peer, &req);

    // Older rows had the immutable preview but no session_id.
    core.db
        .execute(
            "UPDATE dispatch_run SET session_id=NULL WHERE id=?",
            [&owner.id],
        )
        .unwrap();
    assert_busy(&mut peer, &req);
    assert_eq!(ledger(&core), [1, 1, 1]);
}

#[test]
fn legacy_dispatch_waits_for_pending_approval_after_reopen() {
    let db = Database::new();
    let mut core = db.open();
    let req = handoff::sample().request;
    let who = subject(&req);
    let (_, route) = resume(&mut core, &who, &req.thread);
    let owner = submit_lost(&mut core, &who, "resume", "owner");
    let observe = |kind| {
        let mut obs = obs_at(&owner, &route, kind, kind);
        obs.source_id.clone_from(&req.source);
        obs.account_id.clone_from(&req.account);
        obs.profile_id.clone_from(&req.profile);
        assert!(core.execution_observe_receipt(NOW, &obs).unwrap().recorded);
    };
    observe(KIND_ACCEPTED);
    let approval = core
        .execution_record_run_approval(
            NOW,
            &RunApprovalObservation {
                run_id: owner.id.clone(),
                scope_id: "resume".into(),
                route_id: route.clone(),
                generation: 1,
                item_id: "item".into(),
                native_approval_id: "approve".into(),
                expires_at: EXP.into(),
            },
        )
        .unwrap();
    observe(KIND_SUCCEEDED);
    drop(core);

    let mut peer = legacy_peer(&db, &req);
    assert_busy(&mut peer, &req);
    let core = db.open();
    assert_eq!(ledger(&core), [1, 1, 1]);
    core.execution_resolve_approval_externally(NOW, &approval.id, "deny")
        .unwrap();
    assert_eq!(ledger(&core), [0, 1, 1]);
    assert_accepted_once(&mut peer, &req);
}

#[test]
fn legacy_dispatch_still_detects_a_direct_writer() {
    let db = Database::new();
    let mut core = db.open();
    let req = handoff::sample().request;
    let who = subject(&req);
    granted_scope(&mut core, &who, "direct", "send", &req.thread);
    submit_lost(&mut core, &who, "direct", "owner");
    assert_busy(&mut legacy_peer(&db, &req), &req);
}

#[test]
fn legacy_dispatch_can_use_a_different_native_thread() {
    let db = Database::new();
    let mut core = db.open();
    let req = handoff::sample().request;
    let who = subject(&req);
    resume(&mut core, &who, "different-thread");
    submit_lost(&mut core, &who, "resume", "owner");
    assert_accepted_once(&mut legacy_peer(&db, &req), &req);
    assert_eq!(ledger(&core), [1, 1, 1]);
}

#[test]
fn legacy_dispatch_does_not_confuse_same_named_threads_across_subjects() {
    let req = handoff::sample().request;
    for field in 0..3 {
        let db = Database::new();
        let mut core = db.open();
        let mut other = subject(&req);
        match field {
            0 => other.source_id = "another-source".into(),
            1 => other.account_id = "another-account".into(),
            _ => other.profile_id = "another-profile".into(),
        }
        resume(&mut core, &other, &req.thread);
        submit_lost(&mut core, &other, "resume", "owner");
        assert_accepted_once(&mut legacy_peer(&db, &req), &req);
        assert_eq!(ledger(&core), [1, 1, 1]);
    }
}

#[test]
fn legacy_dispatch_observes_late_session_binding_before_context_backfill() {
    let db = Database::new();
    let mut core = db.open();
    let req = handoff::sample().request;
    let who = subject(&req);
    let scope = environment_for(&mut core, &who);
    granted_scope(&mut core, &who, "new", "send", "new-route");
    let owner = submit_lost(&mut core, &who, "new", "owner");
    assert!(owner.session_id.is_none());
    bind(&mut core, &scope, &req.thread, &owner.id);
    drop(core);
    assert_busy(&mut legacy_peer(&db, &req), &req);
}
