use super::fixtures::{SourceMock, TestScope};
use super::git_fixture::{git_observation, setup_git, GitMock};
use super::{count_events, inspect_plain, open_db, register_one, snapshot, Selections, TestAccess};
use crate::materials::{
    AccessVerdict, Failure, InspectOutcome, MaterialsDomain, ReadOutcome, ReadReply, ScopeVerdict,
};
use handoff::api::files::{
    InspectGit, InspectLocation, PreviewGit, ReadGit, ReadMaterial, RegisterMaterial,
    RemoveReference, RevokeSource, SelectReference,
};
use std::rc::Rc;

#[test]
fn b1_external_read_replay_rechecks_permissions_state_and_scope() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-b1",
        snapshot("sel-b1", "obj-b1", "C", Some("甲😀乙")),
    );
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let source_mock = SourceMock::new();
    let location = inspect_plain(&db, &scope, &source_mock, &reg.source.id, 1, "loc-b1");
    assert_eq!(source_mock.inspect_calls(), 1);
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "sel-b1-ref".into(),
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
    match domain
        .read_material("read-b1", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Content(content) => assert_eq!(content.text, "😀"),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 1);

    // B1：范围拒绝后同键重放不得返回旧正文，零新外调；权限恢复后按
    // 已登记结果回放（零外调），行为显式记录。
    scope.set(ScopeVerdict::Denied);
    assert!(matches!(
        domain.read_material("read-b1", &read_req, &scope, Some(&source_read)),
        Err(Failure::Denied)
    ));
    assert_eq!(source_read.read_calls(), 1);
    scope.set(ScopeVerdict::Granted { revision: 1 });
    match domain
        .read_material("read-b1", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Content(content) => assert_eq!(content.text, "😀"),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 1);

    // B3：权限端口失效后同键重放拒绝且不返回旧内容。
    access.set_verdict(AccessVerdict::Denied);
    assert!(matches!(
        domain.read_material("read-b1", &read_req, &scope, Some(&source_read)),
        Err(Failure::Denied)
    ));
    access.clear_verdict();

    // B1：引用移除后同键重放拒绝旧 Content；移除重放本身在撤权后也拒绝。
    let rm = RemoveReference {
        request_id: "rm-b1".into(),
        reference_id: ref_view.reference.id.clone(),
        expected_revision: 1,
    };
    domain.remove_reference(&rm).unwrap();
    assert!(matches!(
        domain.read_material("read-b1", &read_req, &scope, Some(&source_read)),
        Err(Failure::Stale(_))
    ));
    assert_eq!(source_read.read_calls(), 1);

    // B2/B6：撤回后同键 ReadMaterial/InspectLocation/RemoveReference 重放拒绝，
    // 台账旧结果被清除且不再返回位置/正文。
    let revoked = domain
        .revoke_source(&RevokeSource {
            request_id: "rv-b1".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 1,
        })
        .unwrap();
    assert!(!revoked.pending_cleanup.iter().any(|_| true));
    assert!(revoked.cache_cleared >= 2);
    match domain
        .read_material("read-b1", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Revoked(_) => {}
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 1);
    assert!(matches!(
        domain.remove_reference(&rm),
        Err(Failure::Revoked)
    ));
    assert!(matches!(
        domain.inspect_location(
            "loc-b1",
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
        Err(Failure::Revoked)
    ));
    assert_eq!(source_mock.inspect_calls(), 1);
    let lingering: i64 = db
        .query_row(
            "SELECT count(*) FROM files_lookups
             WHERE source_id=?1 AND result IS NOT NULL",
            [&reg.source.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(lingering, 0);
    let any_old_payload: i64 = db
        .query_row(
            "SELECT count(*) FROM files_lookups
             WHERE result LIKE '%甲😀乙%' OR result LIKE '%/work/root%'
                OR result LIKE '%😀%' OR result LIKE '%location-%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(any_old_payload, 0);

    // M3：读取途中范围失效丢弃在途内容，并缓存拒绝；后续零外调。
    let reg4 = register_one(
        &db,
        "reg-b1-m3",
        snapshot("sel-b1-m3", "obj-b1-m3", "C4", Some("甲😀乙")),
    );
    let loc4 = inspect_plain(&db, &scope, &source_mock, &reg4.source.id, 1, "loc-b1-m3");
    let ref4 = domain
        .select_reference(&SelectReference {
            request_id: "sel-b1-m3".into(),
            material_id: reg4.material.id.clone(),
            version_id: reg4.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let read4 = ReadMaterial {
        location_id: loc4.id.clone(),
        location_revision: 1,
        reference_id: ref4.reference.id.clone(),
        expected_revision: 1,
    };
    let source4 = SourceMock::new();
    source4.set_read(ReadReply {
        text: "😀".into(),
        content_id: "C4".into(),
    });
    let scope4 = scope.clone();
    source4.set_on_read(Rc::new(move || scope4.set(ScopeVerdict::Denied)));
    assert!(matches!(
        domain.read_material("read-b1-m3", &read4, &scope, Some(&source4)),
        Err(Failure::Denied)
    ));
    assert_eq!(source4.read_calls(), 1);
    assert!(matches!(
        domain.read_material("read-b1-m3", &read4, &scope, Some(&source4)),
        Err(Failure::Denied)
    ));
    assert_eq!(source4.read_calls(), 1);
    scope.set(ScopeVerdict::Granted { revision: 1 });
    // 在途失效结果不写台账：恢复后旧键为已外调未回写（Unknown），零外调、不泄露内容。
    assert!(matches!(
        domain.read_material("read-b1-m3", &read4, &scope, Some(&source4)),
        Err(Failure::Unknown)
    ));
    assert_eq!(source4.read_calls(), 1);
    let m3_result: Option<String> = db
        .query_row(
            "SELECT result FROM files_lookups WHERE request_key='read-b1-m3'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(m3_result.is_none());

    // M7：RegisterMaterial 同号重放在撤权后拒绝，不返回旧登记。
    let reg5 = register_one(
        &db,
        "reg-b1-m7",
        snapshot("sel-b1-m7", "obj-b1-m7", "C5", Some("正文")),
    );
    domain
        .revoke_source(&RevokeSource {
            request_id: "rv-b1-m7".into(),
            source_id: reg5.source.id.clone(),
            expected_revision: 1,
        })
        .unwrap();
    let selections = Selections::new(vec![snapshot("sel-b1-m7", "obj-b1-m7", "C5", Some("正文"))]);
    assert!(matches!(
        domain.register_material(
            &RegisterMaterial {
                request_id: "reg-b1-m7".into(),
                selection_id: "sel-b1-m7".into(),
                source_id: None,
                expected_revision: None,
            },
            &selections
        ),
        Err(Failure::Revoked)
    ));
}

#[test]
fn b1_inspect_git_replay_rechecks_state_and_revoke_clears_lookups() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let (scope, _source_mock, source_id, location) = setup_git(&db);
    let git_mock = GitMock::new();
    git_mock.set_observation(git_observation("sha-d", "sha-d", "tree-d"));
    let req = InspectGit {
        location_id: location.id.clone(),
        location_revision: 1,
        scope_id: "scope-1".into(),
        compare_ids: None,
        run_id: None,
    };
    let first = domain
        .inspect_git("git-b1", &req, &scope, Some(&git_mock), None)
        .unwrap();
    assert!(matches!(first, InspectOutcome::Observed(_)));
    assert_eq!(git_mock.calls(), 1);
    // 同一观察无变化：不升仓库修订、不发事件；同键重放零外调。
    let events_before = count_events(&db);
    let same = domain
        .inspect_git("git-b1b", &req, &scope, Some(&git_mock), None)
        .unwrap();
    match (&first, &same) {
        (InspectOutcome::Observed(a), InspectOutcome::Observed(b)) => {
            assert_eq!(a.repository.revision, b.repository.revision);
            assert_eq!(a.worktree.revision, b.worktree.revision);
        }
        _ => panic!("unexpected"),
    }
    assert_eq!(git_mock.calls(), 2);
    assert_eq!(count_events(&db), events_before);
    let replay = domain
        .inspect_git("git-b1", &req, &scope, Some(&git_mock), None)
        .unwrap();
    assert_eq!(replay, first);
    assert_eq!(git_mock.calls(), 2);
    // 事件最小信封：不包含 null runId 键。
    let events = domain.events().unwrap();
    let git_event = events
        .iter()
        .rev()
        .find(|e| e.kind == "GitObserved")
        .unwrap();
    let payload = git_event.payload.as_object().unwrap();
    assert!(!payload.contains_key("runId"));
    assert!(payload.contains_key("worktreeId"));

    // 撤权后同键 InspectGit 拒绝且零外调；ReadGit/PreviewGit 也停止。
    domain
        .revoke_source(&RevokeSource {
            request_id: "rv-b1-git".into(),
            source_id: source_id.clone(),
            expected_revision: 1,
        })
        .unwrap();
    assert!(matches!(
        domain.inspect_git("git-b1", &req, &scope, Some(&git_mock), None),
        Err(Failure::Revoked)
    ));
    assert_eq!(git_mock.calls(), 2);
    assert!(matches!(
        domain.read_git(&ReadGit {
            repository_id: "repo-1".into(),
            worktree_id: Some("wt-1".into()),
        }),
        Err(Failure::Revoked)
    ));
    assert!(matches!(
        domain.preview_git(&PreviewGit {
            operation: "remove".into(),
            repository_id: "repo-1".into(),
            target_id: "wt-1".into(),
            scope_id: "scope-1".into(),
            base_id: None,
            branch_id: None,
            remote_id: None,
        }),
        Err(Failure::Revoked)
    ));
    let lookups: Vec<Option<String>> = {
        let mut stmt = db
            .prepare("SELECT result FROM files_lookups WHERE source_id=?1")
            .unwrap();
        let rows = stmt
            .query_map([&source_id], |r| r.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        rows
    };
    assert!(lookups.iter().all(|row| row.is_none()));
    let leaked: i64 = db
        .query_row(
            "SELECT count(*) FROM files_lookups
             WHERE result LIKE '%staged.txt%' OR result LIKE '%design%'
                OR result LIKE '%wt-1%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(leaked, 0);
}
