use super::approve_scope;
use super::exp_iso;
use super::full_session;
use super::now_iso;
use super::now_s;
use super::open_core;
use super::ready_chat;
use super::sql_count;
use super::MockExecPort;
use super::MockRecPort;
use super::StartHook;

use crate::chat::SendRequest;
use crate::compose::SessionPrincipal;
use crate::dispatch::DispatchCaller;
use handoff::api::code;
use handoff::api::execution::ReadRun;
use handoff::api::execution::ReconcileRun;
use handoff::api::execution::SubmitRun;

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
