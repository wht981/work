//! #159 只用一次性 SQLite 与合成的文件、Git、执行端口。
use super::git_fixture::{
    create_request, git_observation, setup_git, worktree_fact, GitMock, RepositoryDouble, RunMock,
};
use super::{dir_fact, open_db, TestAccess, TestScope};
use crate::materials::{
    ApprovalVerdict, DirFact, Failure, GitRunPort, InspectOutcome, MaterialsDomain, PortResult,
    RunReply, SubmitOutcome, WorktreeFact,
};
use handoff::api::files::{GitPlan, InspectGit, InspectLocation, PreviewGit};
use rusqlite::Connection;

fn seed(db: &Connection) -> InspectGit {
    let (scope, _, _, location) = setup_git(db);
    let inspect = InspectGit {
        location_id: location.id,
        location_revision: location.revision,
        scope_id: location.scope_id,
        compare_ids: Some(vec!["sha-d".into(), "sha-m".into()]),
        run_id: None,
    };
    let git = GitMock::new();
    git.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
    MaterialsDomain::with_access(db, "local", &TestAccess::allow_all())
        .inspect_git("seed", &inspect, &scope, Some(&git), None)
        .unwrap();
    assert_eq!(git.calls(), 1);
    inspect
}

fn intent() -> PreviewGit {
    PreviewGit {
        operation: "create".into(),
        repository_id: "repo-1".into(),
        target_id: "new-slot".into(),
        scope_id: "scope-1".into(),
        base_id: Some("sha-d".into()),
        branch_id: Some("new-branch".into()),
        remote_id: None,
    }
}

#[test]
fn create_rejects_escape_and_unrelated_inputs_at_preview() {
    let db = open_db();
    seed(&db);
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    for target in [
        "../escape",
        "/absolute",
        "C:\\outside",
        "dir/../out",
        ".",
        ".git",
        "a//b",
    ] {
        let preview = domain.preview_git(&PreviewGit {
            target_id: target.into(),
            ..intent()
        });
        assert!(
            matches!(preview, Err(Failure::Denied)),
            "{target}: {preview:?}"
        );
    }
    for req in [
        PreviewGit {
            remote_id: Some("origin".into()),
            ..intent()
        },
        PreviewGit {
            branch_id: Some("-force".into()),
            ..intent()
        },
        PreviewGit {
            scope_id: "unrelated".into(),
            ..intent()
        },
    ] {
        assert!(domain.preview_git(&req).is_err());
    }
    assert_eq!(
        db.query_row("SELECT count(*) FROM files_plans", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn create_unknown_protects_slot_and_branch_across_new_plans() {
    let db = open_db();
    seed(&db);
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let run = RunMock::new();
    run.set_submit(Ok(RunReply::Unknown {
        run_id: Some("original".into()),
    }));
    let submit = |req| domain.submit_git(&create_request(&domain.preview_git(&req).unwrap()), &run);
    submit(intent()).unwrap();
    for req in [
        PreviewGit {
            target_id: "other".into(),
            ..intent()
        },
        PreviewGit {
            branch_id: Some("other".into()),
            ..intent()
        },
    ] {
        assert!(matches!(submit(req), Err(Failure::Busy(_))));
    }
    assert_eq!(run.call_counts(), (1, 1, 0));
}

#[test]
fn create_reconcile_rejects_foreign_receipts() {
    let db = open_db();
    let mut inspect = seed(&db);
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let run = RunMock::new();
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    inspect.run_id = Some("original".into());
    run.set_reconcile(Ok(RunReply::Dispatched {
        run_id: "different".into(),
        receipt: Some("wrong".into()),
    }));
    for _ in 0..2 {
        assert!(matches!(
            domain.inspect_git("check", &inspect, &scope, None, Some(&run)),
            Err(Failure::Stale(_))
        ));
    }
    assert_eq!(run.reconciled_ids(), ["original"]);
    run.set_reconcile(Ok(RunReply::Unknown {
        run_id: Some("different".into()),
    }));
    assert!(matches!(
        domain.inspect_git("check-again", &inspect, &scope, None, Some(&run)),
        Err(Failure::Stale(_))
    ));
}

#[test]
fn create_requires_fresh_evidence_even_with_approval() {
    struct ApprovalOnly;
    impl GitRunPort for ApprovalOnly {
        fn approved_create_slot(&self, _: &str, _: &GitPlan, _: &str) -> PortResult<DirFact> {
            Ok(dir_fact("new-slot", "/work/root/new-slot"))
        }
        fn authorize(&self, _: &str, _: &GitPlan, _: &str) -> ApprovalVerdict {
            ApprovalVerdict::Approved
        }
        fn submit(&self, _: &str, _: &GitPlan, _: &str, _: &str) -> PortResult<RunReply> {
            panic!("未核实就派发")
        }
        fn reconcile(&self, _: &str, _: &str) -> PortResult<RunReply> {
            panic!("不应核对")
        }
    }
    let db = open_db();
    seed(&db);
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let req = create_request(&domain.preview_git(&intent()).unwrap());
    assert!(matches!(
        domain.submit_git(&req, &ApprovalOnly),
        Err(Failure::Unsupported(_))
    ));
    assert_eq!(
        db.query_row("SELECT count(*) FROM files_runs", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn create_earlier_location_registration_cannot_authorize_a_replacement() {
    let db = open_db();
    let (scope, source, source_id, location) = setup_git(&db);
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let plan = domain
        .preview_git(&PreviewGit {
            base_id: Some("sha-c".into()),
            ..intent()
        })
        .unwrap();
    let inspect = InspectLocation {
        source_id,
        source_revision: location.source_revision,
        candidate_id: location.directory_id.clone(),
        scope_id: location.scope_id,
        project_id: None,
        harness_id: None,
    };
    let mut fact = dir_fact(&location.directory_id, "/work/root/sub");
    fact.repository_id = location.repository_id;
    fact.worktree_id = location.worktree_id;
    fact.worktree_fact = Some(WorktreeFact {
        registration_id: "replacement".into(),
        ..worktree_fact()
    });
    source.set_inspect(crate::materials::InspectReply::Resolved(fact));
    domain
        .inspect_location("rebind", &inspect, &scope, Some(&source), None)
        .unwrap();
    let run = RunMock::new();
    assert!(matches!(
        domain.submit_git(&create_request(&plan), &run),
        Err(Failure::Stale(_))
    ));
    assert_eq!(run.call_counts(), (0, 0, 0));
}

#[test]
fn create_pending_after_receipt_storage_failure_never_retries() {
    let db = open_db();
    seed(&db);
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let run = RunMock::new();
    let req = create_request(&domain.preview_git(&intent()).unwrap());
    db.execute_batch(
        "CREATE TEMP TRIGGER interrupt BEFORE UPDATE ON files_runs
                      BEGIN SELECT RAISE(ABORT, 'interrupted'); END;",
    )
    .unwrap();
    assert_eq!(domain.submit_git(&req, &run), Err(Failure::Unknown));
    db.execute_batch("DROP TRIGGER interrupt").unwrap();
    assert_eq!(
        domain.submit_git(&req, &run),
        Ok(SubmitOutcome::Unknown { run_id: None })
    );
    let next = create_request(&domain.preview_git(&intent()).unwrap());
    assert!(matches!(
        domain.submit_git(&next, &run),
        Err(Failure::Busy(_))
    ));
    assert_eq!(run.call_counts(), (1, 1, 0));
}

#[test]
fn create_after_preview_rejects_live_head_ref_dirty_and_path_drift_without_submit() {
    let db = open_db();
    seed(&db);
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let plan = domain.preview_git(&intent()).unwrap();
    let req = create_request(&plan);
    let mut repo = RepositoryDouble::new(&db, &plan);
    let check = |repo: &RepositoryDouble| {
        assert!(matches!(
            domain.submit_git(&req, repo),
            Err(Failure::Stale(_) | Failure::Denied)
        ));
        assert!(repo.created.borrow().is_empty());
        assert_eq!(repo.submits.get(), 0);
    };
    repo.live.worktree.head = Some("sha-e".into());
    check(&repo);
    repo.live = git_observation("sha-d", "sha-e", "tree-d");
    check(&repo);
    repo.live = git_observation("sha-d", "sha-d", "dirty");
    check(&repo);
    repo.live = git_observation("sha-d", "sha-d", "tree-d");
    repo.live.worktree.registration_id = "replacement".into();
    check(&repo);
    repo.live = git_observation("sha-d", "sha-d", "tree-d");
    repo.live.worktree.branch = Some("renamed".into());
    check(&repo);
    repo.live = git_observation("sha-d", "sha-d", "tree-d");
    repo.live.unknown.push("index".into());
    check(&repo);
    repo.live = git_observation("sha-d", "sha-d", "tree-d");
    repo.slot.link_escaped = true;
    check(&repo);
    for (id, path) in [
        ("new-slot", "/work/root2/escape"),
        ("new-slot", "/work/root/./"),
        ("new-slot", "/work/root/.git/worktrees"),
        ("another", "/work/root/another"),
    ] {
        repo.slot = dir_fact(id, path);
        check(&repo);
    }
    repo.slot = dir_fact("new-slot", "/work/root/new-slot");
    repo.slot.worktree_id = Some("occupied".into());
    check(&repo);
    assert_eq!(
        db.query_row("SELECT count(*) FROM files_runs", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn create_recheck_same_slot_cannot_move_under_authorized_root() {
    let db = open_db();
    seed(&db);
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let plan = domain.preview_git(&intent()).unwrap();
    let req = create_request(&plan);
    let mut repo = RepositoryDouble::new(&db, &plan);
    repo.slot.resolved_path = "/work/root/other/new-slot".into();
    assert!(matches!(
        domain.submit_git(&req, &repo),
        Err(Failure::Stale(_))
    ));
    assert_eq!(repo.submits.get(), 0);
    assert!(repo.created.borrow().is_empty());
    let fresh = domain.preview_git(&intent()).unwrap();
    let next = create_request(&fresh);
    assert_eq!(domain.submit_git(&next, &repo), Err(Failure::Denied));
    repo.approve(&db, &fresh);
    let sent = domain.submit_git(&next, &repo).unwrap();
    assert!(matches!(sent, SubmitOutcome::Dispatched { .. }));
    assert_eq!(domain.submit_git(&next, &repo), Ok(sent));
    assert_eq!(repo.submits.get(), 1);
    assert_eq!(repo.created.borrow().len(), 1);
}

#[test]
fn create_repreview_requires_new_grant_and_preserves_source_branch() {
    let db = open_db();
    let mut inspect = seed(&db);
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let old = domain.preview_git(&intent()).unwrap();
    let mut repo = RepositoryDouble::new(&db, &old);
    let git = GitMock::new();
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let updated = git_observation("sha-e", "sha-e", "tree-e");
    repo.live = updated.clone();
    git.set_observation(updated.clone());
    inspect.compare_ids = Some(vec!["sha-e".into(), "sha-m".into()]);
    let observed = domain
        .inspect_git("refresh", &inspect, &scope, Some(&git), None)
        .unwrap();
    let InspectOutcome::Observed(view) = observed else {
        panic!("应返回可比对的快照")
    };
    assert_eq!(view.untracked, ["new.txt"]);
    assert_eq!(view.staged, ["staged.txt"]);
    assert_eq!(view.unstaged, ["unstaged.txt"]);
    assert!(matches!(
        domain.submit_git(&create_request(&old), &repo),
        Err(Failure::Stale(_))
    ));
    let plan = domain
        .preview_git(&PreviewGit {
            base_id: Some("sha-e".into()),
            ..intent()
        })
        .unwrap();
    let req = create_request(&plan);
    assert_eq!(plan.base_id, view.worktree.head_id);
    assert_eq!(git.calls(), 1);
    assert_eq!(domain.submit_git(&req, &repo), Err(Failure::Denied));
    assert_eq!(repo.submits.get(), 0);
    assert!(repo.created.borrow().is_empty());
    repo.approve(&db, &plan);
    for _ in 0..2 {
        assert!(
            matches!(domain.submit_git(&req, &repo), Ok(SubmitOutcome::Dispatched {run_id, ..}) if run_id == "run-one")
        );
    }
    assert_eq!(repo.submits.get(), 1);
    let trees = repo.created.borrow();
    assert_eq!(trees.len(), 1);
    assert_eq!(trees[0].directory_id, "new-slot");
    assert_eq!(trees[0].branch.as_deref(), Some("new-branch"));
    assert_eq!(trees[0].head.as_deref(), Some("sha-e"));
    assert_eq!(repo.live, updated);
}

fn with_reopened_attempt(
    base: &str,
    check: impl FnOnce(&MaterialsDomain<'_>, &mut RepositoryDouble, &InspectGit, &TestScope),
) {
    let dir = std::env::temp_dir().join(format!(
        "work-create-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("once.sqlite");
    let access = TestAccess::allow_all();
    let unknown = SubmitOutcome::Unknown {
        run_id: Some("run-one".into()),
    };
    let request = PreviewGit {
        base_id: Some(base.into()),
        ..intent()
    };
    let (mut repo, req, mut inspect) = {
        let db = Connection::open(&path).unwrap();
        super::init(&db).unwrap();
        let inspect = seed(&db);
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let plan = domain.preview_git(&request).unwrap();
        let req = create_request(&plan);
        let mut repo = RepositoryDouble::new(&db, &plan);
        repo.interrupted = true;
        assert_eq!(domain.submit_git(&req, &repo), Ok(unknown.clone()));
        (repo, req, inspect)
    };
    let db = Connection::open(&path).unwrap();
    super::init(&db).unwrap();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    assert_eq!(domain.submit_git(&req, &repo), Ok(unknown));
    // 另批一个从当前 HEAD 开始的计划也不能重发或改变原 Run 的基准。
    let fresh = domain.preview_git(&intent()).unwrap();
    repo.approve(&db, &fresh);
    let retry = create_request(&fresh);
    assert!(matches!(
        domain.submit_git(&retry, &repo),
        Err(Failure::Busy(_))
    ));
    assert_eq!(repo.queries.get(), 0);
    inspect.run_id = Some("run-one".into());
    inspect.compare_ids = None;
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let mut selection = super::snapshot("s2", "obj-2", "C", Some("正文"));
    selection.origin_id = "other-origin".into();
    let other = super::register_one(&db, "other-source", selection);
    let plain = super::inspect_plain(
        &db,
        &scope,
        &super::SourceMock::new(),
        &other.source.id,
        other.source.revision,
        "plain",
    );
    let foreign = InspectGit {
        location_id: plain.id,
        location_revision: plain.revision,
        ..inspect.clone()
    };
    assert_eq!(
        domain.inspect_git("wrong-location", &foreign, &scope, None, Some(&repo)),
        Err(Failure::Denied)
    );
    assert_eq!(repo.queries.get(), 0);
    check(&domain, &mut repo, &inspect, &scope);
    assert_eq!(repo.queries.get(), 1);
    assert_eq!(repo.submits.get(), 1);
    assert_eq!(repo.created.borrow().len(), 1);
    drop(db);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn create_interrupted_reopens_and_reconciles_only_the_original_run() {
    with_reopened_attempt("sha-d", |domain, repo, inspect, scope| {
        for _ in 0..2 {
            let outcome = domain
                .inspect_git("verify", inspect, scope, None, Some(repo))
                .unwrap();
            assert!(
                matches!(outcome, InspectOutcome::Run(state) if state.run_id == "run-one"
                && state.state == "verified" && state.receipt.as_deref() == Some("new-registration"))
            );
        }
    });
}

#[test]
fn create_recheck_path_rebound_after_partial_cannot_verify() {
    with_reopened_attempt("sha-d", |domain, repo, inspect, scope| {
        repo.slot.resolved_path = "/work/root/other/new-slot".into();
        for _ in 0..2 {
            assert!(matches!(
                domain.inspect_git("moved", inspect, scope, None, Some(repo)),
                Err(Failure::Stale(_))
            ));
        }
        let next = create_request(&domain.preview_git(&intent()).unwrap());
        assert!(matches!(
            domain.submit_git(&next, repo),
            Err(Failure::Busy(_))
        ));
    });
}

#[test]
fn create_non_head_base_survives_interruption_and_reopen() {
    with_reopened_attempt("sha-m", |domain, repo, inspect, scope| {
        assert_eq!(repo.live, git_observation("sha-d", "sha-d", "tree-d"));
        assert_eq!(repo.created.borrow()[0].head.as_deref(), Some("sha-m"));
        let result = domain.inspect_git("verify-base", inspect, scope, None, Some(repo));
        assert!(matches!(result, Ok(InspectOutcome::Run(state))
            if state.state == "verified" && state.receipt.as_deref() == Some("new-registration")));
    });
}

#[test]
fn create_non_head_base_rejects_replaced_or_missing_target_head() {
    for head in [Some("sha-d".into()), None] {
        with_reopened_attempt("sha-m", |domain, repo, inspect, scope| {
            repo.created.borrow_mut()[0].head = head;
            let result = domain.inspect_git("wrong-base", inspect, scope, None, Some(repo));
            assert_eq!(result, Err(Failure::Denied));
        });
    }
}

#[test]
fn create_non_head_base_missing_from_live_commits_cannot_dispatch() {
    let db = open_db();
    seed(&db);
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let plan = domain
        .preview_git(&PreviewGit {
            base_id: Some("sha-m".into()),
            ..intent()
        })
        .unwrap();
    let mut repo = RepositoryDouble::new(&db, &plan);
    repo.live.commits.retain(|c| c.object_id != "sha-m");
    let result = domain.submit_git(&create_request(&plan), &repo);
    assert!(matches!(result, Err(Failure::Stale(_))));
    assert_eq!(repo.submits.get(), 0);
    assert!(repo.created.borrow().is_empty());
}

#[test]
fn create_non_head_base_unresolved_at_approval_cannot_dispatch() {
    let db = open_db();
    seed(&db);
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let plan = domain
        .preview_git(&PreviewGit {
            base_id: Some("sha-m".into()),
            ..intent()
        })
        .unwrap();
    let repo = RepositoryDouble::new(&open_db(), &plan);
    assert_eq!(
        domain.submit_git(&create_request(&plan), &repo),
        Err(Failure::Denied)
    );
    assert_eq!(repo.submits.get(), 0);
    assert!(repo.created.borrow().is_empty());
}
