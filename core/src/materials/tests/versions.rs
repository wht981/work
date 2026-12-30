use super::{open_db, register_one, snapshot, stored_content, TestAccess};
use crate::materials::{
    Failure, MaterialsDomain, ObserveVerdict, PreviewOutcome, VersionObservation, KIND_TEXT,
};
use handoff::api::files::{PreviewReference, SelectReference};

#[test]
fn version_observations_update_isolate_late_and_keep_reference() {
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
    assert_eq!(ref_view.reference.version_id, reg.version.id);

    let obs2 = VersionObservation {
        version_id: "version-2".into(),
        content_id: "D".into(),
        kind: KIND_TEXT.into(),
        content: Some("甲😀丙".into()),
        seq: 2,
        observed_at: "2026-12-25T00:01:00Z".into(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: Some("obj-1".into()),
    };
    assert_eq!(
        domain
            .observe_material_version(&reg.material.id, &obs2)
            .unwrap(),
        ObserveVerdict::Updated
    );
    assert_eq!(
        domain
            .observe_material_version(&reg.material.id, &obs2)
            .unwrap(),
        ObserveVerdict::Duplicate
    );
    let mut conflict = obs2.clone();
    conflict.content_id = "E".into();
    conflict.content = Some("另一版".into());
    assert!(matches!(
        domain.observe_material_version(&reg.material.id, &conflict),
        Err(Failure::Conflict(_))
    ));
    let mut resync = obs2.clone();
    resync.seq = 4;
    resync.version_id = "version-4".into();
    assert_eq!(
        domain
            .observe_material_version(&reg.material.id, &resync)
            .unwrap(),
        ObserveVerdict::Resync
    );
    // 新版本生效，旧引用保留原版本、原选区，预览提示 stale 需重定位。
    let stale = domain
        .preview_reference(&PreviewReference {
            reference_id: ref_view.reference.id.clone(),
            destination_id: None,
        })
        .unwrap();
    match stale {
        PreviewOutcome::Stale(notice) => {
            assert_eq!(notice.reference.version_id, reg.version.id);
            assert_eq!(notice.reference.start, Some(1));
            assert_eq!(notice.reference.end, Some(3));
            assert_eq!(notice.current_version_id.as_deref(), Some("version-2"));
            assert!(!notice.relocate);
        }
        other => panic!("unexpected preview {other:?}"),
    }
    // 旧版本正文仍在，不悄悄重写引用；迟到旧序号归原版登记不前移指针。
    let old_content = stored_content(&db, &reg.version.id);
    assert_eq!(old_content.as_deref(), Some("甲😀乙"));
    let current: Option<String> = db
        .query_row(
            "SELECT version_id FROM files_materials WHERE id=?1",
            [&reg.material.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(current.as_deref(), Some("version-2"));

    // 新材料的当前序号为 2，再观测序号 1 属于迟到历史，不前移指针。
    let mut late_snap = snapshot("sel-late", "obj-late", "L2", Some("初始"));
    late_snap.seq = 2;
    let late_reg = register_one(&db, "reg-late", late_snap);
    let late_obs = VersionObservation {
        version_id: "version-late-1".into(),
        content_id: "L1".into(),
        kind: KIND_TEXT.into(),
        content: Some("旧版".into()),
        seq: 1,
        observed_at: "2026-12-24T23:00:00Z".into(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: None,
    };
    assert_eq!(
        domain
            .observe_material_version(&late_reg.material.id, &late_obs)
            .unwrap(),
        ObserveVerdict::Historical
    );
    let still: Option<String> = db
        .query_row(
            "SELECT version_id FROM files_materials WHERE id=?1",
            [&late_reg.material.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(still.as_deref(), Some(late_reg.version.id.as_str()));
}

#[test]
fn immutable_observation_rejects_aliases_and_conflicting_bytes() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(&db, "initial", snapshot("sel", "obj", "C", Some("甲")));
    let original = VersionObservation {
        version_id: reg.version.id.clone(),
        content_id: reg.version.content_id.clone(),
        kind: KIND_TEXT.into(),
        content: Some("甲".into()),
        seq: 1,
        observed_at: reg.version.observed_at.clone(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: None,
    };
    for changed in [
        VersionObservation {
            content: Some("乙".into()),
            ..original.clone()
        },
        VersionObservation {
            version_id: "another".into(),
            ..original.clone()
        },
        VersionObservation {
            seq: 2,
            ..original.clone()
        },
        VersionObservation {
            location_id: Some("other".into()),
            ..original.clone()
        },
    ] {
        assert!(matches!(
            domain.observe_material_version(&reg.material.id, &changed),
            Err(Failure::Conflict(_))
        ));
    }
    assert_eq!(stored_content(&db, &reg.version.id).as_deref(), Some("甲"));
    assert_eq!(domain.events().unwrap().len(), 2);
}
