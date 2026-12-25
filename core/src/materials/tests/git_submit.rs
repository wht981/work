use super::git_fixture::{git_observation, preview, setup_git, GitMock, RunMock};
use super::{open_db, TestAccess};
use crate::materials::{ApprovalVerdict, Failure, MaterialsDomain, RunReply, SubmitOutcome};
use handoff::api::files::{InspectGit, PreviewGit, SubmitGit};

#[test]
fn submit_git_approval_expiry_block_replay_and_unknown() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, _source_id, location) = setup_git(&db);
    let git_mock = GitMock::new();
    git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
    domain
        .inspect_git(
            "seed-git",
            &InspectGit {
                location_id: location.id.clone(),
                location_revision: 1,
                scope_id: "scope-1".into(),
                compare_ids: None,
                run_id: None,
            },
            &scope,
            Some(&git_mock),
            None,
        )
        .unwrap();
    let make_plan = || {
        preview(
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
        )
    };
    let plan = make_plan();
    let submit_req = SubmitGit {
        request_id: "sub-1".into(),
        plan_id: plan.id.clone(),
        expected_revision: 1,
        approval_id: "app-1".into(),
    };
    let run = RunMock::new();
    // 批准不通过 / 未批准：零派发，不消耗请求号。
    run.set_verdict(ApprovalVerdict::Denied);
    assert!(matches!(
        domain.submit_git(&submit_req, &run),
        Err(Failure::Denied)
    ));
    assert_eq!(run.submits(), 0);
    run.set_verdict(ApprovalVerdict::NeedsApproval);
    assert_eq!(
        domain.submit_git(&submit_req, &run).unwrap(),
        SubmitOutcome::NeedsApproval
    );
    assert_eq!(run.submits(), 0);
    run.set_verdict(ApprovalVerdict::Expired);
    assert!(matches!(
        domain.submit_git(&submit_req, &run),
        Err(Failure::Expired)
    ));
    assert_eq!(run.submits(), 0);
    // 计划修订不符 / 过期 / 不存在均在派发前拒绝。
    run.set_verdict(ApprovalVerdict::Approved);
    let mut stale = submit_req.clone();
    stale.expected_revision = 9;
    assert!(matches!(
        domain.submit_git(&stale, &run),
        Err(Failure::Stale(_))
    ));
    let mut missing = submit_req.clone();
    missing.plan_id = "plan-missing".into();
    assert!(matches!(
        domain.submit_git(&missing, &run),
        Err(Failure::Missing(_))
    ));
    let expired_plan = make_plan();
    db.execute(
        "UPDATE files_plans SET expires_at='2000-01-01T00:00:00Z' WHERE id=?1",
        [&expired_plan.id],
    )
    .unwrap();
    assert!(matches!(
        domain.submit_git(
            &SubmitGit {
                request_id: "sub-expired".into(),
                plan_id: expired_plan.id.clone(),
                expected_revision: 1,
                approval_id: "app-exp".into(),
            },
            &run
        ),
        Err(Failure::Expired)
    ));
    assert_eq!(run.submits(), 0);

    // 批准并派发一次；同请求同参重放零新派发；同号异参 conflict。
    run.set_submit(Ok(RunReply::Dispatched {
        run_id: "run-1".into(),
        receipt: Some("rcpt-1".into()),
    }));
    let outcome = domain.submit_git(&submit_req, &run).unwrap();
    match &outcome {
        SubmitOutcome::Dispatched {
            run_id,
            receipt,
            plan_id,
        } => {
            assert_eq!(run_id, "run-1");
            assert_eq!(receipt.as_deref(), Some("rcpt-1"));
            assert_eq!(plan_id, &plan.id);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(run.submits(), 1);
    let replay = domain.submit_git(&submit_req, &run).unwrap();
    assert_eq!(replay, outcome);
    assert_eq!(run.submits(), 1);
    let mut other_input = submit_req.clone();
    other_input.approval_id = "app-2".into();
    assert!(matches!(
        domain.submit_git(&other_input, &run),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(run.submits(), 1);
    // 派发成功关联 GitObserved 事件。
    let events = domain.events().unwrap();
    let git_event = events
        .iter()
        .rev()
        .find(|e| e.kind == "GitObserved" && e.payload["runId"] == "run-1")
        .unwrap();
    assert_eq!(git_event.object_id, "repo-1");

    // 结果未知：保留原尝试，仅允许按原 Run 核对，不换号重试。
    let plan2 = make_plan();
    let req2 = SubmitGit {
        request_id: "sub-unknown".into(),
        plan_id: plan2.id.clone(),
        expected_revision: 1,
        approval_id: "app-2".into(),
    };
    run.set_submit(Ok(RunReply::Unknown {
        run_id: Some("run-u".into()),
    }));
    let unknown = domain.submit_git(&req2, &run).unwrap();
    assert_eq!(
        unknown,
        SubmitOutcome::Unknown {
            run_id: Some("run-u".into())
        }
    );
    assert_eq!(run.submits(), 2);
    assert_eq!(domain.submit_git(&req2, &run).unwrap(), unknown);
    assert_eq!(run.submits(), 2);
    // 同计划换新 requestId 不得重试，提示已有未结尝试。
    let retry = SubmitGit {
        request_id: "sub-unknown-2".into(),
        plan_id: plan2.id.clone(),
        expected_revision: 1,
        approval_id: "app-2".into(),
    };
    assert!(matches!(
        domain.submit_git(&retry, &run),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(run.submits(), 2);
    // B4：已派发计划/批准换新 requestId 也不得二次派发。
    let retry_dispatched = SubmitGit {
        request_id: "sub-retry-dispatched".into(),
        plan_id: plan.id.clone(),
        expected_revision: 1,
        approval_id: "app-3".into(),
    };
    assert!(matches!(
        domain.submit_git(&retry_dispatched, &run),
        Err(Failure::Conflict(_))
    ));
    let reuse_approval = SubmitGit {
        request_id: "sub-reuse-approval".into(),
        plan_id: make_plan().id,
        expected_revision: 1,
        approval_id: "app-1".into(),
    };
    assert!(matches!(
        domain.submit_git(&reuse_approval, &run),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(run.submits(), 2);
    // 执行域明确拒绝视为未发出，释放请求号且零重试。
    let plan3 = make_plan();
    let req3 = SubmitGit {
        request_id: "sub-rej".into(),
        plan_id: plan3.id.clone(),
        expected_revision: 1,
        approval_id: "app-3".into(),
    };
    run.set_submit(Ok(RunReply::Rejected("缺口".into())));
    assert!(matches!(
        domain.submit_git(&req3, &run),
        Err(Failure::Invalid(_))
    ));
    assert_eq!(run.submits(), 3);
}

#[test]
fn submit_create_and_blocked_preview_flow() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, _source_id, location) = setup_git(&db);
    let git_mock = GitMock::new();
    git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
    domain
        .inspect_git(
            "seed-git",
            &InspectGit {
                location_id: location.id.clone(),
                location_revision: 1,
                scope_id: "scope-1".into(),
                compare_ids: None,
                run_id: None,
            },
            &scope,
            Some(&git_mock),
            None,
        )
        .unwrap();
    let create = preview(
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
    let run = RunMock::new();
    run.set_submit(Ok(RunReply::Dispatched {
        run_id: "run-create".into(),
        receipt: None,
    }));
    let req = SubmitGit {
        request_id: "sub-create".into(),
        plan_id: create.id.clone(),
        expected_revision: 1,
        approval_id: "app-create".into(),
    };
    match domain.submit_git(&req, &run).unwrap() {
        SubmitOutcome::Dispatched {
            run_id, receipt, ..
        } => {
            assert_eq!(run_id, "run-create");
            assert!(receipt.is_none());
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(run.submits(), 1);
    // 已占用槽位预览含风险，提交阻止且零派发。
    let occupied = preview(
        &domain,
        PreviewGit {
            operation: "create".into(),
            repository_id: "repo-1".into(),
            target_id: "dir-1".into(),
            scope_id: "scope-1".into(),
            base_id: Some("sha-d".into()),
            branch_id: Some("new-branch-2".into()),
            remote_id: None,
        },
    );
    assert_eq!(occupied.risks, vec!["occupied_path".to_string()]);
    match domain
        .submit_git(
            &SubmitGit {
                request_id: "sub-occupied".into(),
                plan_id: occupied.id,
                expected_revision: 1,
                approval_id: "app-create".into(),
            },
            &run,
        )
        .unwrap()
    {
        SubmitOutcome::Blocked { reasons } => {
            assert_eq!(reasons, vec!["occupied_path".to_string()]);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(run.submits(), 1);
}
