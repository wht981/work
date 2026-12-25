use super::fixtures::{DiscloseMock, SourceMock, TestScope};
use super::git_fixture::{git_observation, preview, setup_git, GitMock, RunMock};
use super::{inspect_plain, open_db, register_one, snapshot, Selections, TestAccess};
use crate::materials::{DiscloseReply, DiscloseVerdict, Failure, MaterialsDomain, ReadReply};
use handoff::api::files::{
    DiscloseReference, InspectGit, InspectLocation, PreviewGit, ReadGit, ReadMaterial,
    RegisterMaterial, RemoveReference, RevokeSource, SelectReference, SubmitGit,
};
use rusqlite::Connection;

#[test]
fn b3_cross_subject_and_account_isolation() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-b3",
        snapshot("sel-b3", "obj-b3", "C", Some("甲😀乙")),
    );
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let source_mock = SourceMock::new();
    let location = inspect_plain(&db, &scope, &source_mock, &reg.source.id, 1, "loc-b3");
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "sel-b3-ref".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let read_req = ReadMaterial {
        location_id: location.id.clone(),
        location_revision: 1,
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
    };
    let source_read = SourceMock::new();
    source_read.set_read(ReadReply {
        text: "😀".into(),
        content_id: "C".into(),
    });
    domain
        .read_material("read-b3", &read_req, &scope, Some(&source_read))
        .unwrap();
    assert_eq!(source_read.read_calls(), 1);

    let user2_access = TestAccess::allow_all();
    let user2 = MaterialsDomain::with_access(&db, "user-2", &user2_access);
    let counts = |db: &Connection| -> (i64, i64, i64, i64) {
        db.query_row(
            "SELECT (SELECT count(*) FROM files_sources),(SELECT count(*) FROM files_materials),
                    (SELECT count(*) FROM files_references),(SELECT count(*) FROM files_events)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
    };
    let before = counts(&db);

    // 跨主体同 requestId 冲突，不返回他人结果，也不写新事实。
    let selections = Selections::new(vec![snapshot("sel-b3", "obj-b3", "C", Some("甲😀乙"))]);
    assert!(matches!(
        user2.register_material(
            &RegisterMaterial {
                request_id: "reg-b3".into(),
                selection_id: "sel-b3".into(),
                source_id: None,
                expected_revision: None,
            },
            &selections
        ),
        Err(Failure::Conflict(_))
    ));
    assert!(matches!(
        user2.register_material(
            &RegisterMaterial {
                request_id: "u2-reg".into(),
                selection_id: "sel-b3".into(),
                source_id: Some(reg.source.id.clone()),
                expected_revision: Some(1),
            },
            &selections
        ),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        user2.select_reference(&SelectReference {
            request_id: "sel-b3-ref".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        }),
        Err(Failure::Conflict(_))
    ));
    assert!(matches!(
        user2.select_reference(&SelectReference {
            request_id: "u2-sel".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        }),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        user2.read_material("read-b3", &read_req, &scope, Some(&source_read)),
        Err(Failure::Conflict(_))
    ));
    assert!(matches!(
        user2.read_material("u2-read", &read_req, &scope, Some(&source_read)),
        Err(Failure::Denied)
    ));
    assert_eq!(source_read.read_calls(), 1);
    assert!(matches!(
        user2.inspect_location(
            "loc-b3",
            &InspectLocation {
                source_id: reg.source.id.clone(),
                source_revision: 1,
                candidate_id: "dir-1".into(),
                scope_id: "scope-1".into(),
                project_id: None,
                harness_id: None,
            },
            &scope,
            Some(&source_mock),
            None
        ),
        Err(Failure::Conflict(_))
    ));
    assert!(matches!(
        user2.inspect_location(
            "u2-loc",
            &InspectLocation {
                source_id: reg.source.id.clone(),
                source_revision: 1,
                candidate_id: "dir-1".into(),
                scope_id: "scope-1".into(),
                project_id: None,
                harness_id: None,
            },
            &scope,
            Some(&source_mock),
            None
        ),
        Err(Failure::Denied)
    ));
    assert_eq!(source_mock.inspect_calls(), 1);
    // 移除与披露：跨主体拒绝；同号冲突。
    assert!(matches!(
        user2.remove_reference(&RemoveReference {
            request_id: "u2-rm".into(),
            reference_id: ref_view.reference.id.clone(),
            expected_revision: 1,
        }),
        Err(Failure::Denied)
    ));
    let disclose_port = DiscloseMock::new(
        DiscloseVerdict::Approved,
        Ok(DiscloseReply::Delivered {
            receipt: "rcpt-b3".into(),
        }),
    );
    let disclose_req = DiscloseReference {
        request_id: "disc-b3".into(),
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
        destination_id: "dest-b3".into(),
        purpose_id: "purpose-b3".into(),
        run_id: None,
    };
    domain
        .disclose_reference(&disclose_req, &disclose_port)
        .unwrap();
    assert_eq!(disclose_port.calls(), 1);
    assert!(matches!(
        user2.disclose_reference(&disclose_req, &disclose_port),
        Err(Failure::Conflict(_))
    ));
    let mut u2_disclose = disclose_req.clone();
    u2_disclose.request_id = "u2-disc".into();
    assert!(matches!(
        user2.disclose_reference(&u2_disclose, &disclose_port),
        Err(Failure::Denied)
    ));
    assert_eq!(disclose_port.calls(), 1);
    // 同一 actor 换账户身份（profile/account）时同号冲突。
    let other_account = TestAccess::allow_all();
    other_account.set_account("acct-other");
    let same_actor_other_account = MaterialsDomain::with_access(&db, "local", &other_account);
    assert!(matches!(
        same_actor_other_account.register_material(
            &RegisterMaterial {
                request_id: "reg-b3".into(),
                selection_id: "sel-b3".into(),
                source_id: None,
                expected_revision: None,
            },
            &selections
        ),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(counts(&db), before);

    // 撤回来源：跨主体同号冲突、换号无权拒绝。
    domain
        .revoke_source(&RevokeSource {
            request_id: "rv-b3".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 1,
        })
        .unwrap();
    assert!(matches!(
        user2.revoke_source(&RevokeSource {
            request_id: "rv-b3".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 1,
        }),
        Err(Failure::Conflict(_))
    ));
    assert!(matches!(
        user2.revoke_source(&RevokeSource {
            request_id: "u2-rv".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 2,
        }),
        Err(Failure::Denied)
    ));
}

#[test]
fn b3_cross_subject_git_actions_denied() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, _source_id, location) = setup_git(&db);
    let git_mock = GitMock::new();
    git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
    let req = InspectGit {
        location_id: location.id.clone(),
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: None,
    };
    domain
        .inspect_git("git-b3", &req, &scope, Some(&git_mock), None)
        .unwrap();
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
    let user2_access = TestAccess::allow_all();
    let user2 = MaterialsDomain::with_access(&db, "user-2", &user2_access);
    assert!(matches!(
        user2.inspect_git("git-b3", &req, &scope, Some(&git_mock), None),
        Err(Failure::Conflict(_))
    ));
    assert!(matches!(
        user2.inspect_git("u2-git", &req, &scope, Some(&git_mock), None),
        Err(Failure::Denied)
    ));
    assert_eq!(git_mock.calls(), 1);
    assert!(matches!(
        user2.read_git(&ReadGit {
            repository_id: "repo-1".into(),
            worktree_id: None,
        }),
        Err(Failure::Denied)
    ));
    assert!(matches!(
        user2.preview_git(&PreviewGit {
            operation: "remove".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: None,
        }),
        Err(Failure::Denied)
    ));
    let run = RunMock::new();
    assert!(matches!(
        user2.submit_git(
            &SubmitGit {
                request_id: "u2-sub".into(),
                plan_id: plan.id,
                expected_revision: 1,
                approval_id: "u2-app".into(),
            },
            &run
        ),
        Err(Failure::Denied)
    ));
    assert_eq!(run.submits(), 0);
}
