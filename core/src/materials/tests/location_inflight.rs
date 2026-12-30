use super::fixtures::{SourceMock, TestScope};
use super::{dir_fact, lookup_result, open_db, register_one, unique_snapshot, TestAccess};
use crate::materials::{AccessVerdict, Failure, InspectReply, MaterialsDomain, STATE_UNAVAILABLE};
use handoff::api::files::{InspectLocation, RevokeSource};
use std::rc::Rc;

#[test]
fn r1_r4_inspect_location_inflight_revoke_access_account_unavailable() {
    // R1：在途撤回来源后 InspectLocation 拒绝、不写位置、不复活台账。
    {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let reg = register_one(
            &db,
            "r1-reg",
            unique_snapshot("r1-sel", "r1-obj", "C", Some("正文"), "r1"),
        );
        let scope = TestScope::granted("host-1", "root-1", Some("dir-r1"));
        let source_mock = SourceMock::new();
        source_mock.set_inspect(InspectReply::Resolved(dir_fact("dir-r1", "/work/root/sub")));
        let cb_db = db.clone();
        let cb_access = access.clone();
        let source_id = reg.source.id.clone();
        source_mock.set_on_inspect(Rc::new(move || {
            let d = MaterialsDomain::with_access(&cb_db, "local", &cb_access);
            d.revoke_source(&RevokeSource {
                request_id: "r1-rv".into(),
                source_id: source_id.clone(),
                expected_revision: 1,
            })
            .unwrap();
        }));
        assert!(matches!(
            domain.inspect_location(
                "r1-key",
                &InspectLocation {
                    source_id: reg.source.id.clone(),
                    source_revision: 1,
                    candidate_id: "dir-r1".into(),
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
        let locations: i64 = db
            .query_row(
                "SELECT count(*) FROM files_locations WHERE source_id=?1",
                [&reg.source.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(locations, 0);
        assert!(lookup_result(&db, "r1-key").is_none());
    }
    // R4：在途 AccessPort 失权拒绝且零位置写入。
    {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let reg = register_one(
            &db,
            "r4-reg",
            unique_snapshot("r4-sel", "r4-obj", "C", Some("正文"), "r4"),
        );
        let scope = TestScope::granted("host-1", "root-1", Some("dir-r4"));
        let source_mock = SourceMock::new();
        source_mock.set_inspect(InspectReply::Resolved(dir_fact("dir-r4", "/work/root/sub")));
        let cb_access = access.clone();
        source_mock.set_on_inspect(Rc::new(move || {
            cb_access.set_verdict(AccessVerdict::Denied);
        }));
        assert!(matches!(
            domain.inspect_location(
                "r4-key",
                &InspectLocation {
                    source_id: reg.source.id.clone(),
                    source_revision: 1,
                    candidate_id: "dir-r4".into(),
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
        let locations: i64 = db
            .query_row(
                "SELECT count(*) FROM files_locations WHERE source_id=?1",
                [&reg.source.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(locations, 0);
        assert!(lookup_result(&db, "r4-key").is_none());
    }
    // 在途账户切换拒绝且不写位置/台账。
    {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let reg = register_one(
            &db,
            "r4a-reg",
            unique_snapshot("r4a-sel", "r4a-obj", "C", Some("正文"), "r4a"),
        );
        let scope = TestScope::granted("host-1", "root-1", Some("dir-r4a"));
        let source_mock = SourceMock::new();
        source_mock.set_inspect(InspectReply::Resolved(dir_fact(
            "dir-r4a",
            "/work/root/sub",
        )));
        let cb_access = access.clone();
        source_mock.set_on_inspect(Rc::new(move || {
            cb_access.set_account("acct-other");
        }));
        assert!(matches!(
            domain.inspect_location(
                "r4a-key",
                &InspectLocation {
                    source_id: reg.source.id.clone(),
                    source_revision: 1,
                    candidate_id: "dir-r4a".into(),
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
        access.clear_account();
        assert_eq!(source_mock.inspect_calls(), 1);
        let locations: i64 = db
            .query_row(
                "SELECT count(*) FROM files_locations WHERE source_id=?1",
                [&reg.source.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(locations, 0);
        assert!(lookup_result(&db, "r4a-key").is_none());
    }
    // 在途来源变为 unavailable：拒绝、不写位置/台账。
    {
        let db = open_db();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let reg = register_one(
            &db,
            "r1u-reg",
            unique_snapshot("r1u-sel", "r1u-obj", "C", Some("正文"), "r1u"),
        );
        let scope = TestScope::granted("host-1", "root-1", Some("dir-r1u"));
        let source_mock = SourceMock::new();
        source_mock.set_inspect(InspectReply::Resolved(dir_fact(
            "dir-r1u",
            "/work/root/sub",
        )));
        let cb_db = db.clone();
        let cb_access = access.clone();
        let source_id = reg.source.id.clone();
        source_mock.set_on_inspect(Rc::new(move || {
            let d = MaterialsDomain::with_access(&cb_db, "local", &cb_access);
            d.observe_source_state(&source_id, 1, STATE_UNAVAILABLE)
                .unwrap();
        }));
        assert!(matches!(
            domain.inspect_location(
                "r1u-key",
                &InspectLocation {
                    source_id: reg.source.id.clone(),
                    source_revision: 1,
                    candidate_id: "dir-r1u".into(),
                    scope_id: "scope-1".into(),
                    project_id: None,
                    harness_id: None,
                },
                &scope,
                Some(&source_mock),
                None
            ),
            Err(Failure::Unavailable(_))
        ));
        assert_eq!(source_mock.inspect_calls(), 1);
        let locations: i64 = db
            .query_row(
                "SELECT count(*) FROM files_locations WHERE source_id=?1",
                [&reg.source.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(locations, 0);
        assert!(lookup_result(&db, "r1u-key").is_none());
    }
}

#[test]
fn project_unlinked_while_resolving_cannot_register_location() {
    use crate::materials::{ProjectFactPort, ProjectVerdict};
    use std::cell::Cell;
    struct Project(Rc<Cell<bool>>);
    impl ProjectFactPort for Project {
        fn check_source(&self, _: &str, _: &str, _: &str) -> ProjectVerdict {
            if self.0.get() {
                ProjectVerdict::Linked { revision: 1 }
            } else {
                ProjectVerdict::NotLinked
            }
        }
    }

    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(&db, "reg", super::snapshot("sel", "obj", "c", Some("正文")));
    let scope = TestScope::granted("host-1", "root-1", None);
    let files = SourceMock::new();
    files.set_inspect(InspectReply::Resolved(dir_fact("docs", "/work/root/docs")));
    let linked = Rc::new(Cell::new(true));
    let project = Project(linked.clone());
    files.set_on_inspect(Rc::new(move || linked.set(false)));
    let req = InspectLocation {
        source_id: reg.source.id,
        source_revision: 1,
        candidate_id: "docs".into(),
        scope_id: "scope".into(),
        project_id: Some("p".into()),
        harness_id: None,
    };
    let before = super::count_events(&db);
    let inspect = || domain.inspect_location("pending", &req, &scope, Some(&files), Some(&project));
    assert!(matches!(inspect(), Err(Failure::Range(_))));
    assert_eq!(super::count_events(&db), before);
    assert_eq!(
        db.query_row("SELECT count(*) FROM files_locations", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(lookup_result(&db, "pending").is_none());
    project.0.set(true);
    assert_eq!(inspect(), Err(Failure::Unknown));
    assert_eq!(files.inspect_calls(), 1);
}
