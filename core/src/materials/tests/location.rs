use super::fixtures::{ProjectMock, SourceMock, TestScope};
use super::{dir_fact, open_db, register_one, select_whole_text, snapshot, TestAccess};
use crate::materials::{
    Candidate, DenyAllScope, Failure, InspectReply, LocationOutcome, MaterialsDomain,
    ProjectVerdict, ScopeVerdict,
};
use handoff::api::files::{InspectLocation, ReadMaterial};
use rusqlite::Connection;
use std::collections::HashMap;

#[test]
fn inspect_location_scope_denial_clarify_project_and_no_implicit_grant() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(&db, "reg-1", snapshot("sel-1", "obj-1", "C", Some("正文")));
    let source_mock = SourceMock::new();
    source_mock.set_inspect(InspectReply::Resolved(dir_fact("dir-1", "/work/root/sub")));
    let req = InspectLocation {
        source_id: reg.source.id.clone(),
        source_revision: 1,
        candidate_id: "dir-1".into(),
        scope_id: "scope-1".into(),
        project_id: None,
        harness_id: None,
    };
    // 缺权限拒绝且外部读取零调用。
    let denied = TestScope::granted("host-1", "root-1", Some("dir-1"));
    denied.set(ScopeVerdict::Denied);
    assert!(matches!(
        domain.inspect_location("k-denied", &req, &denied, Some(&source_mock), None),
        Err(Failure::Denied)
    ));
    assert_eq!(source_mock.inspect_calls(), 0);
    // 过期 / 撤回按语义区分且零外调。
    denied.set(ScopeVerdict::Expired);
    assert!(matches!(
        domain.inspect_location("k-exp", &req, &denied, Some(&source_mock), None),
        Err(Failure::Expired)
    ));
    denied.set(ScopeVerdict::Revoked);
    assert!(matches!(
        domain.inspect_location("k-rev", &req, &denied, Some(&source_mock), None),
        Err(Failure::Revoked)
    ));
    assert_eq!(source_mock.inspect_calls(), 0);
    // 越界候选（`..`、绝对路径）在调用外部端口前拒绝。
    let scope = TestScope::granted("host-1", "root-1", None);
    for candidate in ["../escape", "/etc/passwd", "a/../../b"] {
        let mut bad = req.clone();
        bad.candidate_id = candidate.into();
        assert!(matches!(
            domain.inspect_location(
                &format!("k-bad-{candidate}"),
                &bad,
                &scope,
                Some(&source_mock),
                None
            ),
            Err(Failure::Denied)
        ));
    }
    assert_eq!(source_mock.inspect_calls(), 0);
    // 来源修订不符先于外调拒绝。
    let mut stale_req = req.clone();
    stale_req.source_revision = 5;
    assert!(matches!(
        domain.inspect_location("k-stale", &stale_req, &scope, Some(&source_mock), None),
        Err(Failure::Stale(_))
    ));
    assert_eq!(source_mock.inspect_calls(), 0);
    // 项目关联事实：未关联拒绝，已关联写入项目修订，未知拒绝。
    let mut project_req = req.clone();
    project_req.project_id = Some("proj-a".into());
    let mut projects = HashMap::new();
    projects.insert("proj-a".into(), ProjectVerdict::Linked { revision: 4 });
    projects.insert("proj-no".into(), ProjectVerdict::NotLinked);
    let project_port = ProjectMock(projects);
    let mut unlinked = project_req.clone();
    unlinked.project_id = Some("proj-no".into());
    assert!(matches!(
        domain.inspect_location(
            "k-unlinked",
            &unlinked,
            &scope,
            Some(&source_mock),
            Some(&project_port)
        ),
        Err(Failure::Range(_))
    ));
    let mut missing_proj = project_req.clone();
    missing_proj.project_id = Some("proj-unknown".into());
    assert!(matches!(
        domain.inspect_location(
            "k-unknown-proj",
            &missing_proj,
            &scope,
            Some(&source_mock),
            Some(&project_port)
        ),
        Err(Failure::Denied)
    ));
    assert_eq!(source_mock.inspect_calls(), 0);

    // 明确授权 scope 后成功，记录项目修订与位置修订。
    match domain
        .inspect_location(
            "k-ok",
            &project_req,
            &scope,
            Some(&source_mock),
            Some(&project_port),
        )
        .unwrap()
    {
        LocationOutcome::Verified(location) => {
            assert_eq!(location.project_id.as_deref(), Some("proj-a"));
            assert_eq!(location.project_revision, Some(4));
            assert_eq!(location.source_revision, 1);
            assert_eq!(location.revision, 1);
            assert_eq!(source_mock.inspect_calls(), 1);
        }
        other => panic!("unexpected {other:?}"),
    }
    // 绑定/打开位置不授予目录权限：同一路径用拒绝 scope 读仍拒绝且零外调。
    let read_source = SourceMock::new();
    let read_ref = select_whole_text(&db, &reg.material.id, &reg.version.id);
    let deny_scope = DenyAllScope;
    let location_id: String = db
        .query_row("SELECT id FROM files_locations LIMIT 1", [], |r| r.get(0))
        .unwrap();
    let before_read = read_source.read_calls();
    assert!(matches!(
        domain.read_material(
            "k-read-deny",
            &ReadMaterial {
                location_id,
                location_revision: 1,
                reference_id: read_ref.reference.id,
                expected_revision: 1,
            },
            &deny_scope,
            Some(&read_source),
        ),
        Err(Failure::Denied)
    ));
    assert_eq!(read_source.read_calls(), before_read);

    // clarify / unavailable 结果。
    source_mock.set_inspect(InspectReply::Candidates(vec![Candidate {
        candidate_id: "dir-2".into(),
        host_id: "host-1".into(),
        root_id: "root-1".into(),
        directory_id: "dir-2".into(),
        detail: "同名目录".into(),
    }]));
    match domain
        .inspect_location("k-clarify", &req, &scope, Some(&source_mock), None)
        .unwrap()
    {
        LocationOutcome::Clarify(candidates) => {
            assert_eq!(candidates.len(), 1);
            assert_eq!(candidates[0].candidate_id, "dir-2");
        }
        other => panic!("unexpected {other:?}"),
    }
    source_mock.set_inspect(InspectReply::Unavailable);
    assert!(matches!(
        domain
            .inspect_location("k-unavail", &req, &scope, Some(&source_mock), None)
            .unwrap(),
        LocationOutcome::Unavailable(_)
    ));
    // 端口缺席为 unsupported，零外部调用。
    assert!(matches!(
        domain.inspect_location("k-no-port", &req, &scope, None, None),
        Err(Failure::Unsupported(_))
    ));
}

#[test]
fn inspect_location_containment_link_escape_and_f3_dedup() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(&db, "reg-1", snapshot("sel-1", "obj-1", "C", Some("正文")));
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let source_mock = SourceMock::new();
    let req = InspectLocation {
        source_id: reg.source.id.clone(),
        source_revision: 1,
        candidate_id: "dir-1".into(),
        scope_id: "scope-1".into(),
        project_id: None,
        harness_id: None,
    };
    // 同级前缀但不同目录必须拒绝（/work/root2 不在 /work/root 内）。
    source_mock.set_inspect(InspectReply::Resolved(dir_fact("dir-1", "/work/root2/sub")));
    assert!(matches!(
        domain.inspect_location("k-prefix", &req, &scope, Some(&source_mock), None),
        Err(Failure::Denied)
    ));
    assert_eq!(source_mock.inspect_calls(), 1);
    assert_eq!(count_locations(&db), 0);
    // 规范化路径含 .. 拒绝。
    let mut normalizing = dir_fact("dir-1", "/work/root/a/../b");
    normalizing.resolved_path = "/work/root/../escape".into();
    source_mock.set_inspect(InspectReply::Resolved(normalizing));
    assert!(matches!(
        domain.inspect_location("k-dots", &req, &scope, Some(&source_mock), None),
        Err(Failure::Denied)
    ));
    // 符号链接逃逸由主机事实带回后拒绝，不登记位置。
    let mut escaped = dir_fact("dir-1", "/work/root/sub");
    escaped.link_escaped = true;
    source_mock.set_inspect(InspectReply::Resolved(escaped));
    let calls_before = source_mock.inspect_calls();
    assert!(matches!(
        domain.inspect_location("k-link", &req, &scope, Some(&source_mock), None),
        Err(Failure::Denied)
    ));
    assert_eq!(source_mock.inspect_calls(), calls_before + 1);
    assert_eq!(count_locations(&db), 0);

    // F3 去重：同一标识同参重放返回已登记拒绝，零新外调；异参 conflict。
    let cached_calls = source_mock.inspect_calls();
    assert!(matches!(
        domain.inspect_location("k-link", &req, &scope, Some(&source_mock), None),
        Err(Failure::Denied)
    ));
    assert_eq!(source_mock.inspect_calls(), cached_calls);
    let mut different = req.clone();
    different.scope_id = "scope-2".into();
    assert!(matches!(
        domain.inspect_location("k-link", &different, &scope, Some(&source_mock), None),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(source_mock.inspect_calls(), cached_calls);

    // 已登记但未完成（模拟崩溃）的记录重放为 Unknown，且不再外调。
    let frozen = serde_json::to_value(&req).unwrap().to_string();
    db.execute(
        "INSERT INTO files_lookups(request_key,actor,account_id,action,frozen,result,external,source_id)
         VALUES('k-crash','local','acct-local','InspectLocation',?,NULL,1,?)",
        rusqlite::params![&frozen, &reg.source.id],
    )
    .unwrap();
    let before_crash = source_mock.inspect_calls();
    assert!(matches!(
        domain.inspect_location("k-crash", &req, &scope, Some(&source_mock), None),
        Err(Failure::Unknown)
    ));
    assert_eq!(source_mock.inspect_calls(), before_crash);
    // external=0 表示登记但尚未外调，允许重新外调并完成（不误判 Unknown）。
    db.execute(
        "INSERT INTO files_lookups(request_key,actor,account_id,action,frozen,result,external,source_id)
         VALUES('k-unsent','local','acct-local','InspectLocation',?,NULL,0,?)",
        rusqlite::params![&frozen, &reg.source.id],
    )
    .unwrap();
    let before_unsent = source_mock.inspect_calls();
    source_mock.set_inspect(InspectReply::Resolved(dir_fact(
        "dir-1",
        "/work/root/unsent",
    )));
    assert!(matches!(
        domain.inspect_location("k-unsent", &req, &scope, Some(&source_mock), None),
        Ok(LocationOutcome::Verified(_))
    ));
    assert_eq!(source_mock.inspect_calls(), before_unsent + 1);
    let unsent_external: i64 = db
        .query_row(
            "SELECT external FROM files_lookups WHERE request_key='k-unsent'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unsent_external, 1);
    // 成功核实后的同参重放也零外调。
    source_mock.set_inspect(InspectReply::Resolved(dir_fact("dir-1", "/work/root/sub")));
    let first = domain
        .inspect_location("k-ok", &req, &scope, Some(&source_mock), None)
        .unwrap();
    let calls_after_ok = source_mock.inspect_calls();
    let replay = domain
        .inspect_location("k-ok", &req, &scope, Some(&source_mock), None)
        .unwrap();
    assert_eq!(first, replay);
    assert_eq!(source_mock.inspect_calls(), calls_after_ok);
    let external_flag: i64 = db
        .query_row(
            "SELECT external FROM files_lookups WHERE request_key='k-ok'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(external_flag, 1);
    let denied_flag: i64 = db
        .query_row(
            "SELECT external FROM files_lookups WHERE request_key='k-prefix'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(denied_flag, 1);
    // 拒绝发生在外部端口前时根本不登记外读。
    let rejected_scope = TestScope::granted("host-1", "root-1", None);
    rejected_scope.set(ScopeVerdict::Denied);
    assert!(matches!(
        domain.inspect_location("k-never", &req, &rejected_scope, Some(&source_mock), None),
        Err(Failure::Denied)
    ));
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM files_lookups WHERE request_key='k-never'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
}

fn count_locations(db: &Connection) -> i64 {
    db.query_row("SELECT count(*) FROM files_locations", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn candidate_segments_before_external_read() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(&db, "reg", snapshot("sel", "obj", "C", Some("正文")));
    let scope = TestScope::granted("host-1", "root-1", None);
    let port = SourceMock::new();
    port.set_inspect_err(Failure::Unknown);
    for (candidate, permitted) in [
        ("draft/../x", false),
        ("draft/~/x", false),
        ("draft/.private/x", true),
        ("draft/.private-copy/x", true),
    ] {
        let request = InspectLocation {
            source_id: reg.source.id.clone(),
            source_revision: reg.source.revision,
            candidate_id: candidate.into(),
            scope_id: "scope-1".into(),
            project_id: None,
            harness_id: None,
        };
        let before = port.inspect_calls();
        let expected = if permitted {
            Failure::Unknown
        } else {
            Failure::Denied
        };
        for _ in 0..2 {
            assert_eq!(
                domain
                    .inspect_location(candidate, &request, &scope, Some(&port), None)
                    .unwrap_err(),
                expected,
                "{candidate}"
            );
        }
        assert_eq!(port.inspect_calls() - before, usize::from(permitted));
    }
}

#[test]
fn location_replay_rechecks_resolved_directory_and_project_revision() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(&db, "reg", snapshot("sel", "obj", "v", Some("正文")));
    let files = SourceMock::new();
    files.set_inspect(InspectReply::Resolved(dir_fact(
        "resolved",
        "/work/root/docs",
    )));
    let req = InspectLocation {
        source_id: reg.source.id,
        source_revision: 1,
        candidate_id: "alias".into(),
        scope_id: "scope".into(),
        project_id: Some("p".into()),
        harness_id: None,
    };
    let all = TestScope::granted("host-1", "root-1", None);
    let alias_only = TestScope::granted("host-1", "root-1", Some("alias"));
    let inspect = |scope: &TestScope, revision| {
        let project = ProjectMock(HashMap::from([(
            "p".into(),
            ProjectVerdict::Linked { revision },
        )]));
        domain.inspect_location("loc", &req, scope, Some(&files), Some(&project))
    };
    assert!(matches!(inspect(&all, 1), Ok(LocationOutcome::Verified(_))));
    assert_eq!(inspect(&alias_only, 1), Err(Failure::Denied));
    assert!(matches!(inspect(&all, 2), Err(Failure::Stale(_))));
    db.execute("UPDATE files_locations SET state='unavailable'", [])
        .unwrap();
    assert!(matches!(inspect(&all, 1), Err(Failure::Unavailable(_))));
    assert_eq!(files.inspect_calls(), 1);
}

#[test]
fn ambiguous_directories_require_current_host_and_scope_even_on_replay() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(&db, "reg", snapshot("sel", "obj", "v", Some("正文")));
    let files = SourceMock::new();
    let req = InspectLocation {
        source_id: reg.source.id,
        source_revision: 1,
        candidate_id: "docs".into(),
        scope_id: "scope".into(),
        project_id: None,
        harness_id: None,
    };
    let all = TestScope::granted("host-1", "root-1", None);
    let narrowed = TestScope::granted("host-1", "root-1", Some("docs"));
    let mut candidate = Candidate {
        candidate_id: "sub".into(),
        host_id: "host-1".into(),
        root_id: "root-1".into(),
        directory_id: "other".into(),
        detail: "同名".into(),
    };
    files.set_inspect(InspectReply::Candidates(vec![candidate.clone()]));
    let inspect = |key: &str, scope: &TestScope| {
        domain.inspect_location(key, &req, scope, Some(&files), None)
    };
    assert!(matches!(
        inspect("saved", &all),
        Ok(LocationOutcome::Clarify(_))
    ));
    assert_eq!(inspect("saved", &narrowed), Err(Failure::Denied));
    candidate.host_id = "host-2".into();
    files.set_inspect(InspectReply::Candidates(vec![candidate]));
    assert_eq!(inspect("mismatch", &all), Err(Failure::Denied));
    assert_eq!(files.inspect_calls(), 2);
}
