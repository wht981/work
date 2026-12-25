use super::git_fixture::{git_observation, preview, setup_git, GitMock};
use super::{open_db, register_one, snapshot, TestAccess};
use crate::materials::{
    DisclosePort, DiscloseReply, DiscloseRequest, Failure, GitRunPort, MaterialsDomain, PortResult,
    RunReply, SubmitOutcome,
};
use handoff::api::files::{
    BrowseMaterials, DiscloseReference, GitPlan, InspectGit, PreviewGit, SelectReference, SubmitGit,
};
use std::cell::Cell;

struct DefaultDisclose {
    calls: Cell<usize>,
}
impl DisclosePort for DefaultDisclose {
    fn deliver(&self, _req: &DiscloseRequest) -> PortResult<DiscloseReply> {
        self.calls.set(self.calls.get() + 1);
        Ok(DiscloseReply::Delivered {
            receipt: "default".into(),
        })
    }
}

struct DefaultRun {
    submits: Cell<usize>,
}
impl GitRunPort for DefaultRun {
    fn submit(
        &self,
        _actor: &str,
        _plan: &GitPlan,
        _approval_id: &str,
        _request_id: &str,
    ) -> PortResult<RunReply> {
        self.submits.set(self.submits.get() + 1);
        Ok(RunReply::Dispatched {
            run_id: "default".into(),
            receipt: None,
        })
    }
    fn reconcile(&self, _actor: &str, _run_id: &str) -> PortResult<RunReply> {
        Ok(RunReply::Unknown { run_id: None })
    }
}

#[test]
fn m1_m2_default_authorizers_and_access_deny_all() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-m12",
        snapshot("sel-m12", "obj-m12", "C", Some("甲😀乙")),
    );
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "sel-m12".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    // M1：DisclosePort 默认 authorize 拒绝，零交还。
    let default_disclose = DefaultDisclose {
        calls: Cell::new(0),
    };
    assert!(matches!(
        domain.disclose_reference(
            &DiscloseReference {
                request_id: "disc-m1".into(),
                reference_id: ref_view.reference.id.clone(),
                expected_revision: 1,
                destination_id: "dest".into(),
                purpose_id: "purpose".into(),
                run_id: None,
            },
            &default_disclose
        ),
        Err(Failure::Denied)
    ));
    assert_eq!(default_disclose.calls.get(), 0);
    // 未显式注入 AccessPort 的默认拒绝：所有动作拒绝且零写入。
    let deny_domain = MaterialsDomain::new(&db);
    assert!(matches!(
        deny_domain.browse_materials(&BrowseMaterials {
            source_id: reg.source.id.clone(),
            material_id: None,
            version_ids: None,
        }),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        deny_domain.select_reference(&SelectReference {
            request_id: "sel-deny".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        }),
        Err(Failure::Denied)
    ));
    let refs_after: i64 = db
        .query_row("SELECT count(*) FROM files_references", [], |r| r.get(0))
        .unwrap();
    assert_eq!(refs_after, 1);
    drop(domain);
    drop(deny_domain);

    // M2：GitRunPort 默认 authorize 返回 NeedsApproval，零派发。
    let db2 = open_db();
    let access2 = TestAccess::allow_all();
    let domain2 = MaterialsDomain::with_access(&db2, "local", &access2);
    let (scope, _source_mock, _source_id, location) = setup_git(&db2);
    let git_mock = GitMock::new();
    git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
    domain2
        .inspect_git(
            "seed-m2",
            &InspectGit {
                location_id: location.id,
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
    let plan = preview(
        &domain2,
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
    let default_run = DefaultRun {
        submits: Cell::new(0),
    };
    assert_eq!(
        domain2
            .submit_git(
                &SubmitGit {
                    request_id: "sub-m2".into(),
                    plan_id: plan.id,
                    expected_revision: 1,
                    approval_id: "app-m2".into(),
                },
                &default_run
            )
            .unwrap(),
        SubmitOutcome::NeedsApproval
    );
    assert_eq!(default_run.submits.get(), 0);
    let runs: i64 = db2
        .query_row("SELECT count(*) FROM files_runs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(runs, 0);
}
