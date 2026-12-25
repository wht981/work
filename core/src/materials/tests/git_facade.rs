//! 经 #74 的公开门面与实际权限适配器，只替换外部 IO 端口。
use super::fixtures::SourceMock;
use super::git_fixture::{git_observation, worktree_fact, GitMock, RunMock};
use super::{dir_fact, snapshot, Selections};
use crate::materials::{
    Failure, InspectOutcome, InspectReply, LocationOutcome, RunReply, SubmitOutcome,
};
use handoff::api::files::{
    GitPlan, InspectGit, InspectLocation, PreviewGit, RegisterMaterial, SubmitGit,
};

use crate::compose::{ScopeGrantFact, SessionPrincipal};

const NOW: i64 = 1_798_156_800;

fn register_checkout(
    core: &crate::Core,
    session: &SessionPrincipal,
    grants: &[ScopeGrantFact],
) -> InspectGit {
    let registered = core
        .compose_materials_register_material(
            session,
            NOW,
            &RegisterMaterial {
                request_id: "register".into(),
                selection_id: "sel".into(),
                source_id: None,
                expected_revision: None,
            },
            &Selections::new(vec![snapshot("sel", "obj", "C", Some("原文"))]),
        )
        .unwrap();
    let source = SourceMock::new();
    let mut fact = dir_fact("dir-1", "/work/root/sub");
    fact.repository_id = Some("repo-1".into());
    fact.worktree_id = Some("wt-1".into());
    fact.worktree_fact = Some(worktree_fact());
    source.set_inspect(InspectReply::Resolved(fact));
    let location = core
        .compose_materials_inspect_location(
            session,
            NOW,
            "locate",
            &InspectLocation {
                source_id: registered.source.id,
                source_revision: registered.source.revision,
                candidate_id: "dir-1".into(),
                scope_id: "scope-1".into(),
                project_id: None,
                harness_id: None,
            },
            grants,
            Some(&source),
        )
        .unwrap();
    let LocationOutcome::Verified(location) = location else {
        panic!("应已核实检出位置")
    };
    InspectGit {
        location_id: location.id,
        location_revision: location.revision,
        scope_id: location.scope_id,
        compare_ids: None,
        run_id: None,
    }
}

#[test]
fn preview_git_through_core_requires_fresh_plan_and_never_resends_unknown() {
    let core = crate::Core::memory().unwrap();
    let session = SessionPrincipal::for_user(
        "local",
        "src",
        "account-1",
        "profile",
        "archive",
        "scope-1",
        &["read", "write", "external_read", "execute"],
    );
    let grants = [ScopeGrantFact {
        scope_id: "scope-1".into(),
        host_id: "host-1".into(),
        root_id: "root-1".into(),
        directory_id: Some("dir-1".into()),
        revision: 1,
    }];
    let inspect = register_checkout(&core, &session, &grants);
    let git = GitMock::new();
    let run = RunMock::new();
    assert!(matches!(
        core.compose_materials_inspect_git(
            &session,
            NOW,
            "absent",
            &inspect,
            &grants,
            None,
            Some(&run)
        ),
        Err(Failure::Unsupported(_))
    ));
    let observe = |key, head| {
        git.set_observation(git_observation(head, head, head));
        core.compose_materials_inspect_git(
            &session,
            NOW,
            key,
            &inspect,
            &grants,
            Some(&git),
            Some(&run),
        )
        .unwrap()
    };
    observe("first", "sha-d");
    let preview = |user: &SessionPrincipal| {
        core.compose_materials_preview_git(
            user,
            NOW,
            &PreviewGit {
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
    let request = |plan: GitPlan| SubmitGit {
        request_id: "submit".into(),
        plan_id: plan.id,
        expected_revision: plan.revision,
        approval_id: "approval".into(),
    };
    let submit = |user: &SessionPrincipal, req: &SubmitGit| {
        core.compose_materials_submit_git(user, NOW, req, &run)
    };
    assert_eq!(
        preview(&session.clone().without_permission("read")),
        Err(Failure::Denied)
    );
    let read_only = session
        .clone()
        .without_permission("execute")
        .without_permission("external_read");
    let old = request(preview(&read_only).unwrap());
    assert_eq!(git.calls(), 1);
    assert_eq!(run.call_counts(), (0, 0, 0));
    assert_eq!(submit(&read_only, &old), Err(Failure::Denied));
    observe("second", "sha-e");
    assert!(matches!(submit(&session, &old), Err(Failure::Stale(_))));
    let current = request(preview(&read_only).unwrap());
    assert_eq!(git.calls(), 2);
    assert_eq!(run.call_counts(), (0, 0, 0));

    run.set_submit(Ok(RunReply::Unknown {
        run_id: Some("run-u".into()),
    }));
    let unknown = SubmitOutcome::Unknown {
        run_id: Some("run-u".into()),
    };
    assert_eq!(submit(&session, &current), Ok(unknown.clone()));
    assert_eq!(run.call_counts(), (1, 1, 0));
    assert_eq!(submit(&session, &current), Ok(unknown));
    assert!(matches!(
        submit(
            &session,
            &SubmitGit {
                request_id: "retry".into(),
                ..current
            }
        ),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(run.call_counts(), (1, 1, 0));
    let check = InspectGit {
        run_id: Some("run-u".into()),
        ..inspect
    };
    for _ in 0..2 {
        let outcome = core
            .compose_materials_inspect_git(
                &session,
                NOW,
                "check",
                &check,
                &grants,
                Some(&git),
                Some(&run),
            )
            .unwrap();
        assert!(
            matches!(outcome, InspectOutcome::Run(state) if state.run_id == "run-u" && state.state == "unknown")
        );
    }
    assert_eq!(git.calls(), 2);
    assert_eq!(run.call_counts(), (1, 1, 1));
    assert_eq!(run.reconciled_ids(), ["run-u"]);
}
