use super::approve_scope;
use super::exp_iso;
use super::full_session;
use super::now_iso;
use super::now_s;
use super::open_core;
use super::ready_chat;
use super::setup_harness_route;
use super::sql_count;
use super::uniq;
use super::MockExecPort;
use super::MockHarnessPort;
use super::MockRecPort;
use crate::chat;
use crate::chat::SendRequest;
use crate::dispatch::DispatchCaller;
use handoff::api::chat::CreateChat;
use handoff::api::code;
use handoff::api::execution::ReconcileRun;
use handoff::api::execution::SubmitRun;
use handoff::api::harness::RefreshHarnessCapabilities;
use rusqlite::Transaction;
use rusqlite::TransactionBehavior;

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
