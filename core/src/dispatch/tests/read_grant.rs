use super::super::{store, DispatchCaller, KIND_ACCEPTED, RUN_ACCEPTED};
use super::{
    caller, granted_scope, obs_for, reconcile_req, submit_lost, unknown_with_read, MockRec, EXP,
    NOW, TARGET,
};
use crate::Core;
use handoff::api::code;
use handoff::api::execution::RevokeExecutionGrant;

#[test]
fn reconcile_run_authorization_checks_zero_query() {
    // Missing external_read permission.
    {
        let mut core = Core::memory().unwrap();
        let (_, run) = unknown_with_read(&mut core);
        let no_ext = DispatchCaller::new("srcA", "user", "acct", "prof", &["read"]);
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&no_ext, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // Missing read permission and invisible actor.
    {
        let mut core = Core::memory().unwrap();
        let (_, run) = unknown_with_read(&mut core);
        let no_read = DispatchCaller::new("srcA", "user", "acct", "prof", &["external_read"]);
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&no_read, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
        let other =
            DispatchCaller::new("srcA", "other", "acct", "prof", &["read", "external_read"]);
        assert_eq!(
            core.execution_reconcile_run(&other, NOW, &reconcile_req("Q2", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // No read grant registered at all.
    {
        let mut core = Core::memory().unwrap();
        let c = caller();
        granted_scope(&mut core, &c, "s1", "edit", "route-1");
        let run = submit_lost(&mut core, &c, "s1", "sub-1");
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&c, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // Revoked read grant.
    {
        let mut core = Core::memory().unwrap();
        let (c, run) = unknown_with_read(&mut core);
        core.execution_revoke_read_grant("rg1").unwrap();
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&c, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::AUTHORIZATION_WITHDRAWN
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // Expired read grant at the exact deadline.
    {
        let mut core = Core::memory().unwrap();
        let (c, run) = unknown_with_read(&mut core);
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&c, EXP, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::AUTHORIZATION_EXPIRED
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // Revoked execution grant blocks new reconciliation.
    {
        let mut core = Core::memory().unwrap();
        let (c, run) = unknown_with_read(&mut core);
        let grant = store::grant(&core.db, &run.grant_id).unwrap().unwrap();
        core.execution_revoke_grant(
            &c,
            NOW,
            &RevokeExecutionGrant {
                request_id: "rev".into(),
                expected_revision: grant.revision,
                grant_id: grant.id,
            },
        )
        .unwrap();
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&c, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::AUTHORIZATION_WITHDRAWN
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // Target version or connection generation drift.
    {
        let mut core = Core::memory().unwrap();
        let (c, run) = unknown_with_read(&mut core);
        core.execution_set_target_version(TARGET, "D").unwrap();
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&c, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::REVISION_MISMATCH
        );
        core.execution_set_target_version(TARGET, "C").unwrap();
        core.execution_advance_route_generation("route-1").unwrap();
        assert_eq!(
            core.execution_reconcile_run(&c, NOW, &reconcile_req("Q2", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::REVISION_MISMATCH
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // Stale expectedRevision for a new Q; malformed clock.
    {
        let mut core = Core::memory().unwrap();
        let (c, run) = unknown_with_read(&mut core);
        let mut rec = MockRec {
            capable: true,
            ..Default::default()
        };
        assert_eq!(
            core.execution_reconcile_run(&c, NOW, &reconcile_req("Q1", 7, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::REVISION_MISMATCH
        );
        assert_eq!(
            core.execution_reconcile_run(&c, "bad", &reconcile_req("Q2", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::INVALID
        );
        assert_eq!(rec.lookup_calls, 0);
    }
    // Permission before cache: after Q succeeds, withdrawing read rights makes
    // the same Q replay fail instead of returning the old accepted result.
    {
        let mut core = Core::memory().unwrap();
        let (c, run) = unknown_with_read(&mut core);
        let mut rec = MockRec {
            capable: true,
            lookup_result: Some(obs_for(&run, "accept-1", KIND_ACCEPTED)),
            ..Default::default()
        };
        let first = core
            .execution_reconcile_run(&c, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
            .unwrap();
        assert_eq!(first.run.state, RUN_ACCEPTED);
        assert_eq!(rec.lookup_calls, 1);
        core.execution_revoke_read_grant("rg1").unwrap();
        assert_eq!(
            core.execution_reconcile_run(&c, NOW, &reconcile_req("Q1", 1, &run.id), &mut rec)
                .unwrap_err()
                .code,
            code::AUTHORIZATION_WITHDRAWN
        );
        assert_eq!(rec.lookup_calls, 1);
        assert_eq!(
            store::run(&core.db, &run.id).unwrap().unwrap().state,
            RUN_ACCEPTED
        );
    }
}
