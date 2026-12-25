use super::fixtures::{DiscloseMock, SourceMock, TestScope};
use super::{inspect_plain, open_db, register_one, snapshot, stored_content, TestAccess};
use crate::materials::{
    init, DiscloseReply, DiscloseVerdict, Failure, LocationOutcome, MaterialsDomain,
    VersionObservation, KIND_TEXT,
};
use handoff::api::files::{DiscloseReference, InspectLocation, RemoveReference, SelectReference};
use rusqlite::Connection;

#[test]
fn atomic_rejections_leave_zero_partial_writes() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    let baseline: (i64, i64, i64, i64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM files_sources),(SELECT count(*) FROM files_materials),
                    (SELECT count(*) FROM files_versions),(SELECT count(*) FROM files_events)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    // 同号异内容冲突必须整笔回滚，不新建版本或材料。
    let obs_conflict = VersionObservation {
        version_id: "v-conflict".into(),
        content_id: "C2".into(),
        kind: KIND_TEXT.into(),
        content: Some("冲突内容".into()),
        seq: 1,
        observed_at: "2026-12-25T01:00:00Z".into(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: None,
    };
    assert!(matches!(
        domain.observe_material_version(&reg.material.id, &obs_conflict),
        Err(Failure::Conflict(_))
    ));
    let after: (i64, i64, i64, i64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM files_sources),(SELECT count(*) FROM files_materials),
                    (SELECT count(*) FROM files_versions),(SELECT count(*) FROM files_events)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(after, baseline);
    assert!(stored_content(&db, &reg.version.id).is_some());
    // 拒绝的选择/移除不产生引用或事件。
    let refs_before: i64 = db
        .query_row("SELECT count(*) FROM files_references", [], |r| r.get(0))
        .unwrap();
    assert!(matches!(
        domain.select_reference(&SelectReference {
            request_id: "atomic-bad".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(2),
        }),
        Err(Failure::Range(_))
    ));
    assert_eq!(
        db.query_row("SELECT count(*) FROM files_references", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        refs_before
    );
    // 无权限的披露、未批准的披露均零记录零调用。
    let port = DiscloseMock::new(
        DiscloseVerdict::Denied,
        Ok(DiscloseReply::Delivered {
            receipt: "r".into(),
        }),
    );
    let reg2 = register_one(&db, "reg-2", snapshot("sel-2", "obj-2", "D", Some("正文")));
    let ref2 = domain
        .select_reference(&SelectReference {
            request_id: "sel-2".into(),
            material_id: reg2.material.id.clone(),
            version_id: reg2.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        })
        .unwrap();
    let count_disclosures = || -> i64 {
        db.query_row("SELECT count(*) FROM files_disclosures", [], |r| r.get(0))
            .unwrap()
    };
    assert!(matches!(
        domain.disclose_reference(
            &DiscloseReference {
                request_id: "disc-deny".into(),
                reference_id: ref2.reference.id,
                expected_revision: 1,
                destination_id: "dest".into(),
                purpose_id: "purpose".into(),
                run_id: None,
            },
            &port
        ),
        Err(Failure::Denied)
    ));
    assert_eq!(port.calls(), 0);
    assert_eq!(count_disclosures(), 0);
}

#[test]
fn events_are_minimal_and_ordered() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "sel-1".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let source_mock = SourceMock::new();
    let _ = inspect_plain(&db, &scope, &source_mock, &reg.source.id, 1, "loc-key");
    domain
        .remove_reference(&RemoveReference {
            request_id: "rm-1".into(),
            reference_id: ref_view.reference.id.clone(),
            expected_revision: 1,
        })
        .unwrap();
    let events = domain.events().unwrap();
    assert!(events.len() >= 5);
    let mut last_seq = 0;
    for event in &events {
        assert!(event.seq > last_seq);
        last_seq = event.seq;
        assert_eq!(
            event.payload["eventId"].as_str(),
            Some(event.event_id.as_str())
        );
        assert!(event.payload["at"].is_string());
        let encoded = event.payload.to_string();
        assert!(!encoded.contains("甲😀乙"));
        assert!(!encoded.contains("/work/root"));
    }
    let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
    for expected in [
        "SourceChanged",
        "MaterialVersionObserved",
        "ReferenceChanged",
        "LocationChanged",
    ] {
        assert!(kinds.contains(&expected), "missing {expected}");
    }
    assert_eq!(events[0].kind, "SourceChanged");
}

#[test]
fn f3_lookup_and_facts_persist_across_reopen() {
    let dir = std::env::temp_dir().join(format!(
        "work-materials-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("core.sqlite");
    let (source_id, frozen_key) = {
        let db = Connection::open(&path).unwrap();
        init(&db).unwrap();
        let out = register_one(
            &db,
            "reg-1",
            snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
        );
        let access = TestAccess::allow_all();
        let _domain = MaterialsDomain::with_access(&db, "local", &access);
        let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
        let mock = SourceMock::new();
        let location = inspect_plain(&db, &scope, &mock, &out.source.id, 1, "persist-key");
        assert_eq!(location.revision, 1);
        (out.source.id, "persist-key".to_string())
    };
    let db = Connection::open(&path).unwrap();
    init(&db).unwrap();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    // 重开后同标识同参直接返回已登记位置，不再调用外部端口。
    let fresh_mock = SourceMock::new();
    let req = InspectLocation {
        source_id: source_id.clone(),
        source_revision: 1,
        candidate_id: "dir-1".into(),
        scope_id: "scope-1".into(),
        project_id: None,
        harness_id: None,
    };
    match domain
        .inspect_location(&frozen_key, &req, &scope, Some(&fresh_mock), None)
        .unwrap()
    {
        LocationOutcome::Verified(location) => {
            assert_eq!(location.id, "location-1");
            assert_eq!(location.revision, 1);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(fresh_mock.inspect_calls(), 0);
    let events = domain.events().unwrap();
    assert!(events
        .iter()
        .any(|e| e.kind == "SourceChanged" && e.object_id == source_id));
    drop(db);
    std::fs::remove_dir_all(&dir).ok();
}
