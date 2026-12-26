use super::approve_scope;
use super::exp_iso;
use super::full_session;
use super::now_iso;
use super::open_core;
use super::MockExecPort;
use super::StartHook;
use crate::compose::SessionPrincipal;
use crate::dispatch::DispatchCaller;
use crate::dispatch::RunContext;
use handoff::api::code;
use handoff::api::execution::DecideExecutionGrant;
use handoff::api::execution::ReadRun;
use handoff::api::execution::RequestExecutionApproval;
use handoff::api::execution::SubmitRun;
use rusqlite::Connection;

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
