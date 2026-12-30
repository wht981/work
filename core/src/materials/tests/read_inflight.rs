use super::fixtures::{SourceMock, TestScope};
use super::{
    dir_fact, inspect_plain, lookup_result, open_db, register_one, unique_snapshot, TestAccess,
};
use crate::materials::{
    Failure, InspectReply, MaterialsDomain, ReadOutcome, ReadReply, STATE_AVAILABLE,
    STATE_UNAVAILABLE,
};
use handoff::api::files::{
    BrowseMaterials, InspectLocation, PreviewReference, ReadMaterial, SelectReference,
};
use std::rc::Rc;

#[test]
fn r5_unavailable_rejects_entry_replay_inflight_and_available_transition() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "r5-reg",
        unique_snapshot("r5-sel", "r5-obj", "C", Some("甲😀乙"), "r5"),
    );
    let scope = TestScope::granted("host-1", "root-1", None);
    let source_mock0 = SourceMock::new();
    let location = inspect_plain(&db, &scope, &source_mock0, &reg.source.id, 1, "r5-loc");
    let source_mock = SourceMock::new();
    source_mock.set_inspect(InspectReply::Resolved(dir_fact("dir-1", "/work/root/sub")));
    source_mock.set_read(ReadReply {
        text: "😀".into(),
        content_id: "C".into(),
    });
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "r5-sel-ref".into(),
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
    match domain
        .read_material("r5-read", &read_req, &scope, Some(&source_mock))
        .unwrap()
    {
        ReadOutcome::Content(c) => assert_eq!(c.text, "😀"),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_mock.read_calls(), 1);
    domain
        .observe_source_state(&reg.source.id, 1, STATE_UNAVAILABLE)
        .unwrap();
    assert!(lookup_result(&db, "r5-read").is_none());
    assert!(lookup_result(&db, "r5-loc").is_none());
    assert!(matches!(
        domain.read_material("r5-read", &read_req, &scope, Some(&source_mock)),
        Err(Failure::Unavailable(_))
    ));
    assert!(matches!(
        domain.inspect_location(
            "r5-loc",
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
        Err(Failure::Unavailable(_))
    ));
    assert_eq!(source_mock.read_calls(), 1);
    assert_eq!(source_mock.inspect_calls(), 0);
    // 恢复后旧键仍 Unknown。新键须先重新核实新来源修订的位置。
    domain
        .observe_source_state(&reg.source.id, 2, STATE_AVAILABLE)
        .unwrap();
    assert!(matches!(
        domain.read_material("r5-read", &read_req, &scope, Some(&source_mock)),
        Err(Failure::Unknown)
    ));
    assert!(matches!(
        domain.inspect_location(
            "r5-loc",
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
        Err(Failure::Stale(_))
    ));
    assert_eq!(source_mock.read_calls(), 1);
    assert_eq!(source_mock.inspect_calls(), 0);
    assert!(matches!(
        domain.read_material("r5-read-new", &read_req, &scope, Some(&source_mock)),
        Err(Failure::Stale(_))
    ));
    assert_eq!(source_mock.read_calls(), 1);
    let refreshed = inspect_plain(&db, &scope, &source_mock, &reg.source.id, 3, "r5-loc-new");
    assert_eq!(refreshed.revision, location.revision + 1);
    let read_req = ReadMaterial {
        location_revision: refreshed.revision,
        ..read_req
    };
    match domain
        .read_material("r5-read-new", &read_req, &scope, Some(&source_mock))
        .unwrap()
    {
        ReadOutcome::Content(c) => assert_eq!(c.text, "😀"),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_mock.read_calls(), 2);

    // 在途变为 unavailable：ReadMaterial 拒绝、丢弃在途内容、不写台账。
    let reg2 = register_one(
        &db,
        "r5i-reg",
        unique_snapshot("r5i-sel", "r5i-obj", "Ci", Some("甲😀乙"), "r5i"),
    );
    let loc2 = inspect_plain(
        &db,
        &scope,
        &SourceMock::new(),
        &reg2.source.id,
        1,
        "r5i-loc",
    );
    let ref2 = domain
        .select_reference(&SelectReference {
            request_id: "r5i-sel-ref".into(),
            material_id: reg2.material.id.clone(),
            version_id: reg2.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    let read2 = ReadMaterial {
        location_id: loc2.id,
        location_revision: 1,
        reference_id: ref2.reference.id,
        expected_revision: 1,
    };
    let source2 = SourceMock::new();
    source2.set_read(ReadReply {
        text: "😀".into(),
        content_id: "Ci".into(),
    });
    let cb_db = db.clone();
    let cb_access = access.clone();
    let sid = reg2.source.id.clone();
    source2.set_on_read(Rc::new(move || {
        let d = MaterialsDomain::with_access(&cb_db, "local", &cb_access);
        d.observe_source_state(&sid, 1, STATE_UNAVAILABLE).unwrap();
    }));
    assert!(matches!(
        domain.read_material("r5i-read", &read2, &scope, Some(&source2)),
        Err(Failure::Unavailable(_))
    ));
    assert_eq!(source2.read_calls(), 1);
    assert!(lookup_result(&db, "r5i-read").is_none());
    assert!(matches!(
        domain.read_material("r5i-read", &read2, &scope, Some(&source2)),
        Err(Failure::Unavailable(_))
    ));
    assert_eq!(source2.read_calls(), 1);
}

#[test]
fn m1_m2_m11_cross_subject_browse_preview_and_inflight_account_switch() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "m1m2-reg",
        unique_snapshot("m1m2-sel", "m1m2-obj", "C", Some("甲😀乙"), "m1m2"),
    );
    let scope = TestScope::granted("host-1", "root-1", None);
    let source_mock = SourceMock::new();
    let location = inspect_plain(&db, &scope, &source_mock, &reg.source.id, 1, "m1m2-loc");
    let ref_view = domain
        .select_reference(&SelectReference {
            request_id: "m1m2-sel-ref".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    // M1：BrowseMaterials 来源所有者复核，跨主体拒绝且不泄露材料/版本。
    let user2_access = TestAccess::allow_all();
    let user2 = MaterialsDomain::with_access(&db, "user-2", &user2_access);
    assert!(matches!(
        user2.browse_materials(&BrowseMaterials {
            source_id: reg.source.id.clone(),
            material_id: None,
            version_ids: Some(vec![reg.version.id.clone()]),
        }),
        Err(Failure::Denied)
    ));
    // M2：PreviewReference 所有者复核，跨主体拒绝不返回片段。
    assert!(matches!(
        user2.preview_reference(&PreviewReference {
            reference_id: ref_view.reference.id.clone(),
            destination_id: None,
        }),
        Err(Failure::Denied)
    ));
    // M11：ReadMaterial 在途账户切换拒绝并丢弃在途内容，不写台账。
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
    let cb_access = access.clone();
    source_read.set_on_read(Rc::new(move || {
        cb_access.set_account("acct-other");
    }));
    assert!(matches!(
        domain.read_material("m11-read", &read_req, &scope, Some(&source_read)),
        Err(Failure::Denied)
    ));
    access.clear_account();
    source_read.clear_on_read();
    assert_eq!(source_read.read_calls(), 1);
    assert!(lookup_result(&db, "m11-read").is_none());
    // 恢复后旧键为已外调未回写 Unknown，零新外调。
    assert!(matches!(
        domain.read_material("m11-read", &read_req, &scope, Some(&source_read)),
        Err(Failure::Unknown)
    ));
    assert_eq!(source_read.read_calls(), 1);
    // 新键在账户恢复后可正常读取（仅返回片段）。
    match domain
        .read_material("m11-read-new", &read_req, &scope, Some(&source_read))
        .unwrap()
    {
        ReadOutcome::Content(c) => assert_eq!(c.text, "😀"),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(source_read.read_calls(), 2);
}
