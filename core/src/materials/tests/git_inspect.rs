use super::fixtures::{SourceMock, TestScope};
use super::git_fixture::{git_observation, setup_git, GitMock, RunMock};
use super::{dir_fact, open_db, register_one, snapshot, TestAccess};
use crate::materials::{
    CommitFact, Failure, InspectOutcome, InspectReply, LocationOutcome, MaterialsDomain, RunReply,
    ScopeVerdict,
};
use handoff::api::files::{InspectGit, InspectLocation, ReadGit};

#[test]
fn git_optional_degradation_inspect_read_and_branch_move() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, _source_id, location) = setup_git(&db);
    assert_eq!(location.repository_id.as_deref(), Some("repo-1"));
    assert_eq!(location.worktree_id.as_deref(), Some("wt-1"));

    // Git 端口缺席：普通目录仍可用，但依赖检出的动作明确 unsupported 且零外调。
    let inspect_git_req = InspectGit {
        location_id: location.id.clone(),
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: None,
    };
    assert!(matches!(
        domain.inspect_git("git-no-port", &inspect_git_req, &scope, None, None),
        Err(Failure::Unsupported(_))
    ));
    // 端口在场但 scope 拒绝：零外调。
    let denied = TestScope::granted("host-1", "root-1", Some("dir-1"));
    denied.set(ScopeVerdict::Denied);
    let git_mock = GitMock::new();
    let mut first_obs = git_observation("sha-d", "sha-d", "tree-d");
    first_obs.unknown = vec!["lock".to_string()];
    git_mock.set_observation(first_obs);
    assert!(matches!(
        domain.inspect_git(
            "git-denied",
            &inspect_git_req,
            &denied,
            Some(&git_mock),
            None
        ),
        Err(Failure::Denied)
    ));
    assert_eq!(git_mock.calls(), 0);

    // 观察一次：核实的仓库、工作树、分支、提交、分路径差异与未知项。
    let outcome = domain
        .inspect_git("git-1", &inspect_git_req, &scope, Some(&git_mock), None)
        .unwrap();
    let view = match outcome {
        InspectOutcome::Observed(view) => view,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(git_mock.calls(), 1);
    assert_eq!(view.repository.revision, 2);
    assert_eq!(view.worktree.revision, 2);
    assert_eq!(view.worktree.content_id, "tree-d");
    assert_eq!(view.staged, vec!["staged.txt".to_string()]);
    assert_eq!(view.unstaged, vec!["unstaged.txt".to_string()]);
    assert_eq!(view.untracked, vec!["new.txt".to_string()]);
    assert_eq!(view.unknown, vec!["lock".to_string()]);
    let design_branch = view.branches.iter().find(|b| b.name == "design").unwrap();
    assert_eq!(design_branch.revision, 2);
    assert!(view.commits.iter().any(|c| c.object_id == "sha-d"));
    // 同标识同参重放零新外调；异参 conflict 零外调。
    let replay = domain
        .inspect_git("git-1", &inspect_git_req, &scope, Some(&git_mock), None)
        .unwrap();
    assert_eq!(replay, InspectOutcome::Observed(view.clone()));
    assert_eq!(git_mock.calls(), 1);
    let mut diff = inspect_git_req.clone();
    diff.scope_id = "scope-2".into();
    assert!(matches!(
        domain.inspect_git("git-1", &diff, &scope, Some(&git_mock), None),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(git_mock.calls(), 1);

    // ReadGit 只读本地事实，不启动扫描或伪造。
    let git_view = domain
        .read_git(&ReadGit {
            repository_id: "repo-1".into(),
            worktree_id: Some("wt-1".into()),
        })
        .unwrap();
    assert_eq!(git_view.repository.id, "repo-1");
    assert_eq!(git_view.worktrees.len(), 1);
    assert_eq!(git_view.unknown, vec!["lock".to_string()]);
    assert_eq!(
        git_view.head.as_ref().map(|c| c.object_id.as_str()),
        Some("sha-d")
    );
    assert_eq!(git_view.branches.len(), 2);
    assert_eq!(git_mock.calls(), 1);
    assert!(matches!(
        domain.read_git(&ReadGit {
            repository_id: "repo-missing".into(),
            worktree_id: None,
        }),
        Err(Failure::Missing(_))
    ));

    // 分支移动：分支须换修订，提交按对象标识，HEAD 更新；旧版本不冒充新版本。
    let mut moved = git_observation("sha-e", "sha-e", "tree-e");
    moved.commits.push(CommitFact {
        object_id: "sha-e".into(),
    });
    git_mock.set_observation(moved);
    let mut moved_req = inspect_git_req.clone();
    moved_req.compare_ids = Some(vec!["sha-e".into(), "sha-m".into()]);
    let view2 = match domain
        .inspect_git("git-2", &moved_req, &scope, Some(&git_mock), None)
        .unwrap()
    {
        InspectOutcome::Observed(view) => view,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(view2.repository.revision, 3);
    assert_eq!(view2.worktree.revision, 3);
    assert_eq!(view2.worktree.content_id, "tree-e");
    let design2 = view2.branches.iter().find(|b| b.name == "design").unwrap();
    assert_eq!(design2.revision, 3);
    let git_view2 = domain
        .read_git(&ReadGit {
            repository_id: "repo-1".into(),
            worktree_id: None,
        })
        .unwrap();
    assert_eq!(git_view2.repository.revision, 3);
    assert_eq!(
        git_view2.head.as_ref().map(|c| c.object_id.as_str()),
        Some("sha-e")
    );
    // 把浮动分支名当比较版本应被拒绝（不是不可变提交对象）。
    let mut branch_name_compare = inspect_git_req.clone();
    branch_name_compare.compare_ids = Some(vec!["design".into()]);
    git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
    assert!(matches!(
        domain.inspect_git(
            "git-branch-compare",
            &branch_name_compare,
            &scope,
            Some(&git_mock),
            None
        ),
        Err(Failure::Missing(_))
    ));
    // 超过两个比较版本非法。
    let mut too_many = inspect_git_req.clone();
    too_many.compare_ids = Some(vec!["a".into(), "b".into(), "c".into()]);
    assert!(matches!(
        domain.inspect_git("git-too-many", &too_many, &scope, Some(&git_mock), None),
        Err(Failure::Invalid(_))
    ));
}

#[test]
fn inspect_git_run_reconcile_and_optional_plain_location() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, _source_id, location) = setup_git(&db);
    let run = RunMock::new();
    let req = InspectGit {
        location_id: location.id.clone(),
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: Some("run-9".into()),
    };
    // 原 Run 核对只走 reconcile，不再发第二次 Git 查询。
    let git_mock = GitMock::new();
    run.set_reconcile(Ok(RunReply::Unknown { run_id: None }));
    match domain
        .inspect_git("run-key-1", &req, &scope, Some(&git_mock), Some(&run))
        .unwrap()
    {
        InspectOutcome::Run(state) => {
            assert_eq!(state.run_id, "run-9");
            assert_eq!(state.state, "unknown");
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(run.reconciles(), 1);
    assert_eq!(git_mock.calls(), 0);
    // 核对读权失效时零查询。
    let revoked = TestScope::granted("host-1", "root-1", Some("dir-1"));
    revoked.set(ScopeVerdict::Revoked);
    assert!(matches!(
        domain.inspect_git(
            "run-key-denied",
            &req,
            &revoked,
            Some(&git_mock),
            Some(&run)
        ),
        Err(Failure::Revoked)
    ));
    assert_eq!(run.reconciles(), 1);
    // 再次核对：状态推进到 verified，同键重放零新查询。
    let mut req2 = req.clone();
    req2.run_id = Some("run-10".into());
    run.set_reconcile(Ok(RunReply::Dispatched {
        run_id: "run-10".into(),
        receipt: Some("rcpt-10".into()),
    }));
    match domain
        .inspect_git("run-key-2", &req2, &scope, Some(&git_mock), Some(&run))
        .unwrap()
    {
        InspectOutcome::Run(state) => {
            assert_eq!(state.run_id, "run-10");
            assert_eq!(state.state, "verified");
            assert_eq!(state.receipt.as_deref(), Some("rcpt-10"));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(run.reconciles(), 2);
    let replay = domain
        .inspect_git("run-key-2", &req2, &scope, Some(&git_mock), Some(&run))
        .unwrap();
    assert!(matches!(replay, InspectOutcome::Run(_)));
    assert_eq!(run.reconciles(), 2);

    assert_eq!(run.reconciled_ids(), ["run-9", "run-10"]);

    // 普通目录位置（无检出）调用 InspectGit 明确 unsupported，零外调。
    let reg = register_one(
        &db,
        "reg-plain",
        snapshot("sel-plain", "obj-plain", "P", Some("正文")),
    );
    let plain_scope = TestScope::granted("host-1", "root-1", None);
    let source_mock = SourceMock::new();
    source_mock.set_inspect(InspectReply::Resolved(dir_fact(
        "dir-plain",
        "/work/root/plain",
    )));
    let plain_loc = match domain
        .inspect_location(
            "plain-key",
            &InspectLocation {
                source_id: reg.source.id.clone(),
                source_revision: 1,
                candidate_id: "dir-plain".into(),
                scope_id: "scope-1".into(),
                project_id: None,
                harness_id: None,
            },
            &plain_scope,
            Some(&source_mock),
            None,
        )
        .unwrap()
    {
        LocationOutcome::Verified(location) => location,
        other => panic!("unexpected {other:?}"),
    };
    let plain_req = InspectGit {
        location_id: plain_loc.id,
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: None,
    };
    assert!(matches!(
        domain.inspect_git(
            "plain-git",
            &plain_req,
            &plain_scope,
            Some(&git_mock),
            Some(&run)
        ),
        Err(Failure::Unsupported(_))
    ));
    assert_eq!(git_mock.calls(), 0);
    assert_eq!(run.reconciles(), 2);
    // 端口报告不可用时明确降级，不伪造 Git 信息。
    let git_err = GitMock::new();
    git_err.set_err(Failure::Unavailable("git 不可用".into()));
    let req_git = InspectGit {
        location_id: location.id,
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: None,
    };
    assert!(matches!(
        domain.inspect_git("git-unavailable", &req_git, &scope, Some(&git_err), None),
        Err(Failure::Unavailable(_))
    ));
    assert_eq!(git_err.calls(), 1);
    // 工作树未单独核实时位置不能凭空绑定（不伪造修订）。
    // （由 setup_git 提供主机事实后才可绑定；这里用缺件事实验证拒绝。）
    let bad_source = SourceMock::new();
    let mut fact = dir_fact("dir-9", "/work/root/sub9");
    fact.repository_id = Some("repo-1".into());
    fact.worktree_id = Some("wt-unknown".into());
    bad_source.set_inspect(InspectReply::Resolved(fact));
    let reg9 = register_one(&db, "reg-9", snapshot("sel-9", "obj-9", "Z", Some("正文")));
    let broad_scope = TestScope::granted("host-1", "root-1", None);
    assert!(matches!(
        domain.inspect_location(
            "loc-no-wt",
            &InspectLocation {
                source_id: reg9.source.id,
                source_revision: 1,
                candidate_id: "dir-9".into(),
                scope_id: "scope-1".into(),
                project_id: None,
                harness_id: None,
            },
            &broad_scope,
            Some(&bad_source),
            None,
        ),
        Err(Failure::Unavailable(_))
    ));
}
