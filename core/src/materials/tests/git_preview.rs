use super::git_fixture::{git_observation, preview, setup_git, GitMock, RunMock};
use super::{open_db, TestAccess};
use crate::materials::{Failure, InspectOutcome, MaterialsDomain, SubmitOutcome};
use handoff::api::files::{InspectGit, PreviewGit, SubmitGit};

#[test]
fn preview_git_risks_and_frozen_plan() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, _source_id, location) = setup_git(&db);
    let git_mock = GitMock::new();
    let git_req = InspectGit {
        location_id: location.id.clone(),
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: None,
    };
    git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
    domain
        .inspect_git("seed-git", &git_req, &scope, Some(&git_mock), None)
        .unwrap();
    let repo_rev: i64 = db
        .query_row(
            "SELECT revision FROM files_repositories WHERE id='repo-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();

    // remove 干净的非主工作树产出无风险计划，绑定仓库修订、范围、过期时间。
    let plan = preview(
        &domain,
        PreviewGit {
            operation: "remove".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: None,
        },
    );
    assert_eq!(plan.operation, "remove");
    assert_eq!(plan.repository_id, "repo-1");
    assert_eq!(plan.repository_revision, repo_rev);
    assert_eq!(plan.worktree_id.as_deref(), Some("wt-1"));
    assert_eq!(plan.worktree_revision, Some(2));
    assert!(plan.risks.is_empty());
    assert_eq!(plan.scope_id, "scope-1");
    assert!(!plan.expires_at.is_empty());
    assert_eq!(plan.revision, 1);
    // 重复预览产生新依据，旧确认不可沿用。
    let plan_again = preview(
        &domain,
        PreviewGit {
            operation: "remove".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: None,
        },
    );
    assert_ne!(plan_again.id, plan.id);

    // create：新分支/新槽位干净；占用路径/分支分别留风险。
    let create_clean = preview(
        &domain,
        PreviewGit {
            operation: "create".into(),
            repository_id: "repo-1".into(),
            target_id: "new-slot".into(),
            scope_id: "scope-1".into(),
            base_id: Some("sha-d".into()),
            branch_id: Some("new-branch".into()),
            remote_id: None,
        },
    );
    assert!(create_clean.risks.is_empty());
    assert!(create_clean.worktree_id.is_none());
    let create_occupied = preview(
        &domain,
        PreviewGit {
            operation: "create".into(),
            repository_id: "repo-1".into(),
            target_id: "dir-1".into(),
            scope_id: "scope-1".into(),
            base_id: Some("sha-d".into()),
            branch_id: Some("design".into()),
            remote_id: None,
        },
    );
    assert_eq!(
        create_occupied.risks,
        vec!["occupied_branch".to_string(), "occupied_path".to_string()]
    );
    // 提示会随计划冻结。执行端必须原序返回，不能申请批准或派发。
    let run = RunMock::new();
    assert_eq!(
        domain.submit_git(
            &SubmitGit {
                request_id: "sub-occupied-both".into(),
                plan_id: create_occupied.id,
                expected_revision: create_occupied.revision,
                approval_id: "app-occupied-both".into(),
            },
            &run,
        ),
        Ok(SubmitOutcome::Blocked {
            reasons: create_occupied.risks
        })
    );
    assert_eq!(run.call_counts(), (0, 0, 0));
    assert_eq!(git_mock.calls(), 1);
    // 缺基准提交或分支参数拒绝；未知操作拒绝。
    assert!(matches!(
        domain.preview_git(&PreviewGit {
            operation: "create".into(),
            repository_id: "repo-1".into(),
            target_id: "new-slot2".into(),
            scope_id: "scope-1".into(),
            base_id: Some("sha-missing".into()),
            branch_id: Some("b2".into()),
            remote_id: None,
        }),
        Err(Failure::Missing(_))
    ));
    assert!(matches!(
        domain.preview_git(&PreviewGit {
            operation: "create".into(),
            repository_id: "repo-1".into(),
            target_id: "new-slot2".into(),
            scope_id: "scope-1".into(),
            base_id: Some("sha-d".into()),
            branch_id: None,
            remote_id: None,
        }),
        Err(Failure::Missing(_))
    ));
    assert!(matches!(
        domain.preview_git(&PreviewGit {
            operation: "forcePush".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: None,
        }),
        Err(Failure::Invalid(_))
    ));

    // switch / commit / pull / push 冻结工作树修订并携带风险。
    let switch_plan = preview(
        &domain,
        PreviewGit {
            operation: "switch".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: Some("main".into()),
            remote_id: None,
        },
    );
    assert_eq!(switch_plan.worktree_revision, Some(2));
    assert!(switch_plan.branch_id.is_some());
    assert_eq!(switch_plan.scope_id, "scope-1");
    let commit_plan = preview(
        &domain,
        PreviewGit {
            operation: "commit".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: Some("sha-d".into()),
            branch_id: None,
            remote_id: None,
        },
    );
    let expected_commit_id: String = db
        .query_row(
            "SELECT id FROM files_commits WHERE repository_id='repo-1' AND object_id='sha-d'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        commit_plan.base_id.as_deref(),
        Some(expected_commit_id.as_str())
    );
    assert!(commit_plan.worktree_revision.is_some());
    let pull_plan = preview(
        &domain,
        PreviewGit {
            operation: "pull".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: Some("design".into()),
            remote_id: Some("remote-1".into()),
        },
    );
    assert_eq!(pull_plan.remote_id.as_deref(), Some("remote-1"));
    let push_plan = preview(
        &domain,
        PreviewGit {
            operation: "push".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: Some("design".into()),
            remote_id: Some("remote-1".into()),
        },
    );
    assert_eq!(push_plan.remote_id.as_deref(), Some("remote-1"));
    // 多处输入同时无效时，必须保留原错误优先级和动作名。
    for operation in ["pull", "push", "switch", "commit"] {
        let mut req = PreviewGit {
            operation: operation.into(),
            repository_id: "repo-1".into(),
            target_id: "missing-tree".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: None,
        };
        if matches!(operation, "pull" | "push") {
            assert_eq!(
                domain.preview_git(&req),
                Err(Failure::Missing(format!("{operation} 需要 remoteId")))
            );
            req.remote_id = Some("remote-1".into());
            assert_eq!(
                domain.preview_git(&req),
                Err(Failure::Missing(format!("{operation} 需要已登记 branchId")))
            );
            req.branch_id = Some("design".into());
        }
        assert_eq!(
            domain.preview_git(&req),
            Err(Failure::Missing("目标工作树不存在".into()))
        );
    }
    let fetch_plan = preview(
        &domain,
        PreviewGit {
            operation: "fetch".into(),
            repository_id: "repo-1".into(),
            target_id: "remote-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: Some("remote-1".into()),
        },
    );
    assert!(fetch_plan.risks.is_empty());
    // deleteBranch：使用中 + 合并依据未知都阻止。
    let delete_plan = preview(
        &domain,
        PreviewGit {
            operation: "deleteBranch".into(),
            repository_id: "repo-1".into(),
            target_id: "branch".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: Some("design".into()),
            remote_id: None,
        },
    );
    assert_eq!(delete_plan.risks, ["branch_in_use", "merge_unverified"]);
    // 主树 / 非 work 管理方 / 缺创建证据都进入 remove 风险。
    let mut primary = git_observation("sha-d", "sha-d", "tree-d");
    primary.worktree.primary = true;
    primary.worktree.risks = vec!["dirty".into()];
    primary.unknown = vec!["lock".into(), "dirty".into()];
    primary.worktree.manager = "harness".into();
    git_mock.set_observation(primary);
    let mut req = git_req.clone();
    req.compare_ids = None;
    let view = domain
        .inspect_git("seed-risky", &req, &scope, Some(&git_mock), None)
        .unwrap();
    let _: InspectOutcome = view;
    let risky = preview(
        &domain,
        PreviewGit {
            operation: "remove".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: None,
        },
    );
    assert_eq!(risky.risks, ["dirty", "lock", "main", "manager:harness"]);
    // 非管理方禁止接管，也无隐式清理。
    let submit = domain.submit_git(
        &SubmitGit {
            request_id: "sub-risky".into(),
            plan_id: risky.id.clone(),
            expected_revision: 1,
            approval_id: "app-1".into(),
        },
        &run,
    );
    assert_eq!(run.call_counts(), (0, 0, 0));
    match submit {
        Ok(SubmitOutcome::Blocked { reasons }) => {
            assert_eq!(reasons, risky.risks);
        }
        other => panic!("unexpected {other:?}"),
    }
}
