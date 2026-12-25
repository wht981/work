use super::git_fixture::{git_observation, setup_git, GitMock, RunMock};
use super::{lookup_result, open_db, TestAccess};
use crate::materials::{Failure, MaterialsDomain, RunReply, STATE_UNAVAILABLE};
use handoff::api::files::{InspectGit, RevokeSource};
use std::rc::Rc;

#[test]
fn r2_inspect_git_inflight_revoke_account_and_unavailable() {
    // R2：在途撤回拒绝，不升修订、不发事件、不写 Git 路径台账。
    {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let (scope, _source_mock, source_id, location) = setup_git(&db);
        let git_mock = GitMock::new();
        git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
        let cb_db = db.clone();
        let cb_access = access.clone();
        let sid = source_id.clone();
        git_mock.set_on_observe(Rc::new(move || {
            let d = MaterialsDomain::with_access(&cb_db, "local", &cb_access);
            d.revoke_source(&RevokeSource {
                request_id: "r2-rv".into(),
                source_id: sid.clone(),
                expected_revision: 1,
            })
            .unwrap();
        }));
        assert!(matches!(
            domain.inspect_git(
                "r2-key",
                &InspectGit {
                    location_id: location.id.clone(),
                    location_revision: 1,
                    scope_id: "scope-1".into(),
                    compare_ids: None,
                    run_id: None,
                },
                &scope,
                Some(&git_mock),
                None
            ),
            Err(Failure::Revoked)
        ));
        assert_eq!(git_mock.calls(), 1);
        let repo_rev: i64 = db
            .query_row(
                "SELECT revision FROM files_repositories WHERE id='repo-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let wt_rev: i64 = db
            .query_row(
                "SELECT revision FROM files_worktrees WHERE id='wt-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!((repo_rev, wt_rev), (1, 1));
        let git_events: i64 = db
            .query_row(
                "SELECT count(*) FROM files_events WHERE kind='GitObserved'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(git_events, 0);
        assert!(lookup_result(&db, "r2-key").is_none());
    }
    // 在途账户切换拒绝，不升修订不发事件。
    {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let (scope, _source_mock, _source_id, location) = setup_git(&db);
        let git_mock = GitMock::new();
        git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
        let cb_access = access.clone();
        git_mock.set_on_observe(Rc::new(move || {
            cb_access.set_account("acct-other");
        }));
        assert!(matches!(
            domain.inspect_git(
                "r2a-key",
                &InspectGit {
                    location_id: location.id.clone(),
                    location_revision: 1,
                    scope_id: "scope-1".into(),
                    compare_ids: None,
                    run_id: None,
                },
                &scope,
                Some(&git_mock),
                None
            ),
            Err(Failure::Denied)
        ));
        access.clear_account();
        assert_eq!(git_mock.calls(), 1);
        let repo_rev: i64 = db
            .query_row(
                "SELECT revision FROM files_repositories WHERE id='repo-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(repo_rev, 1);
        assert!(lookup_result(&db, "r2a-key").is_none());
        // 恢复后旧键为已外调未回写 Unknown，零新外调。
        assert!(matches!(
            domain.inspect_git(
                "r2a-key",
                &InspectGit {
                    location_id: location.id,
                    location_revision: 1,
                    scope_id: "scope-1".into(),
                    compare_ids: None,
                    run_id: None,
                },
                &scope,
                Some(&git_mock),
                None
            ),
            Err(Failure::Unknown)
        ));
        assert_eq!(git_mock.calls(), 1);
    }
    // 在途来源 unavailable 拒绝，不升修订不发事件。
    {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let (scope, _source_mock, source_id, location) = setup_git(&db);
        let git_mock = GitMock::new();
        git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
        let cb_db = db.clone();
        let cb_access = access.clone();
        let sid = source_id.clone();
        git_mock.set_on_observe(Rc::new(move || {
            let d = MaterialsDomain::with_access(&cb_db, "local", &cb_access);
            d.observe_source_state(&sid, 1, STATE_UNAVAILABLE).unwrap();
        }));
        assert!(matches!(
            domain.inspect_git(
                "r2u-key",
                &InspectGit {
                    location_id: location.id,
                    location_revision: 1,
                    scope_id: "scope-1".into(),
                    compare_ids: None,
                    run_id: None,
                },
                &scope,
                Some(&git_mock),
                None
            ),
            Err(Failure::Unavailable(_))
        ));
        assert_eq!(git_mock.calls(), 1);
        let repo_rev: i64 = db
            .query_row(
                "SELECT revision FROM files_repositories WHERE id='repo-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(repo_rev, 1);
        assert!(lookup_result(&db, "r2u-key").is_none());
    }
}

#[test]
fn r3_inspect_git_reconcile_inflight_revoke_no_lookup_write() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, source_id, location) = setup_git(&db);
    let run = RunMock::new();
    run.set_reconcile(Ok(RunReply::Dispatched {
        run_id: "run-r3".into(),
        receipt: Some("rcpt-r3".into()),
    }));
    let cb_db = db.clone();
    let cb_access = access.clone();
    let sid = source_id.clone();
    run.set_on_reconcile(Rc::new(move || {
        let d = MaterialsDomain::with_access(&cb_db, "local", &cb_access);
        d.revoke_source(&RevokeSource {
            request_id: "r3-rv".into(),
            source_id: sid.clone(),
            expected_revision: 1,
        })
        .unwrap();
    }));
    let req = InspectGit {
        location_id: location.id.clone(),
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: Some("run-r3".into()),
    };
    assert!(matches!(
        domain.inspect_git("r3-key", &req, &scope, None, Some(&run)),
        Err(Failure::Revoked)
    ));
    assert_eq!(run.reconciles(), 1);
    assert!(lookup_result(&db, "r3-key").is_none());
    // 重放拒绝且不再次核对原尝试。
    assert!(matches!(
        domain.inspect_git("r3-key", &req, &scope, None, Some(&run)),
        Err(Failure::Revoked)
    ));
    assert_eq!(run.reconciles(), 1);
}
