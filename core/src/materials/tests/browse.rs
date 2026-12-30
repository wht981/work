use super::{open_db, register_one, snapshot, TestAccess};
use crate::materials::{Failure, MaterialsDomain, VersionObservation, KIND_TEXT};
use handoff::api::files::BrowseMaterials;

#[test]
fn browse_diff_and_missing_after_content_cleared() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲乙丙")),
    );
    let obs = VersionObservation {
        version_id: "version-2".into(),
        content_id: "D".into(),
        kind: KIND_TEXT.into(),
        content: Some("甲😀丙".into()),
        seq: 2,
        observed_at: "2026-12-25T00:02:00Z".into(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: None,
    };
    domain
        .observe_material_version(&reg.material.id, &obs)
        .unwrap();
    let view = domain
        .browse_materials(&BrowseMaterials {
            source_id: reg.source.id.clone(),
            material_id: Some(reg.material.id.clone()),
            version_ids: Some(vec![reg.version.id.clone(), "version-2".into()]),
        })
        .unwrap();
    let diff = view.diff.expect("two retained versions must diff");
    assert_eq!(diff.from_version_id, reg.version.id);
    assert_eq!(diff.to_version_id, "version-2");
    assert!(!diff.equal);
    assert_eq!(diff.added, 1);
    assert_eq!(diff.removed, 1);
    assert_eq!(view.materials.len(), 1);
    assert_eq!(view.materials[0].versions.len(), 2);
    // 同内容两版本差异为零。
    let same = VersionObservation {
        version_id: "version-3".into(),
        content_id: "D".into(),
        kind: KIND_TEXT.into(),
        content: Some("甲😀丙".into()),
        seq: 3,
        observed_at: "2026-12-25T00:03:00Z".into(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: None,
    };
    domain
        .observe_material_version(&reg.material.id, &same)
        .unwrap();
    let view = domain
        .browse_materials(&BrowseMaterials {
            source_id: reg.source.id.clone(),
            material_id: Some(reg.material.id.clone()),
            version_ids: Some(vec!["version-2".into(), "version-3".into()]),
        })
        .unwrap();
    let diff = view.diff.unwrap();
    assert!(diff.equal);
    assert_eq!((diff.added, diff.removed), (0, 0));
}

#[test]
fn b5_browse_rejects_cross_source_versions() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg1 = register_one(
        &db,
        "reg-b5-1",
        snapshot("sel-b5-1", "obj-b5-1", "C1", Some("甲乙")),
    );
    let mut s2 = snapshot("sel-b5-2", "obj-b5-2", "C2", Some("丙丁"));
    s2.origin_id = "origin-2".into();
    s2.root_id = "root-2".into();
    s2.account_id = "account-2".into();
    let reg2 = register_one(&db, "reg-b5-2", s2);
    assert_ne!(reg1.source.id, reg2.source.id);
    assert!(matches!(
        domain.browse_materials(&BrowseMaterials {
            source_id: reg1.source.id.clone(),
            material_id: None,
            version_ids: Some(vec![reg1.version.id.clone(), reg2.version.id.clone()]),
        }),
        Err(Failure::Denied)
    ));
    // 同来源正确 diff 仍可用。
    let view = domain
        .browse_materials(&BrowseMaterials {
            source_id: reg1.source.id,
            material_id: Some(reg1.material.id),
            version_ids: Some(vec![reg1.version.id]),
        })
        .unwrap();
    assert!(view.diff.is_none());
}

#[test]
fn browse_diff_budget_boundary() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    // 首尾都变，只有精确比较能找出中间未动的字符。
    for (len, expected) in [(1999, 2), (2000, 2), (2001, 2001)] {
        let middle = "甲".repeat(len - 2);
        let id = format!("v-{len}");
        let old = register_one(
            &db,
            &id,
            snapshot(&id, &id, "C", Some(&format!("a{middle}b"))),
        );
        let observation = VersionObservation {
            version_id: id.clone(),
            content_id: "D".into(),
            kind: KIND_TEXT.into(),
            content: Some(format!("x{middle}y")),
            seq: 2,
            observed_at: "2026-12-25T00:02:00Z".into(),
            location_id: None,
            repository_id: None,
            commit_id: None,
            relative_id: None,
        };
        domain
            .observe_material_version(&old.material.id, &observation)
            .unwrap();
        let diff = domain
            .browse_materials(&BrowseMaterials {
                source_id: old.source.id,
                material_id: Some(old.material.id),
                version_ids: Some(vec![old.version.id, id]),
            })
            .unwrap()
            .diff
            .unwrap();
        assert_eq!(
            (diff.added, diff.removed),
            (expected, expected),
            "len={len}"
        );
    }
}

#[test]
fn unavailable_source_suppresses_comparison_until_verified() {
    use crate::materials::{STATE_AVAILABLE, STATE_UNAVAILABLE};
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(&db, "a", snapshot("one", "obj", "C", Some("甲")));
    let mut next = snapshot("two", "obj", "D", Some("乙"));
    next.seq = 2;
    let second = register_one(&db, "b", next);
    let req = BrowseMaterials {
        source_id: reg.source.id.clone(),
        material_id: None,
        version_ids: Some(vec![reg.version.id, second.version.id]),
    };
    let offline = domain
        .observe_source_state(&req.source_id, 1, STATE_UNAVAILABLE)
        .unwrap();
    let view = domain.browse_materials(&req).unwrap();
    assert_eq!(view.source, offline);
    assert!(view.diff.is_none());
    assert_eq!(view.missing.len(), 2);
    assert!(view.missing.iter().all(|m| m.contains("来源不可用")));
    domain
        .observe_source_state(&req.source_id, offline.revision, STATE_AVAILABLE)
        .unwrap();
    assert!(domain.browse_materials(&req).unwrap().diff.is_some());
}

#[test]
fn byte_budget_and_unreadable_legacy_versions_never_compare_as_empty() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let at_limit = "😀".repeat(262_144);
    let reg = register_one(
        &db,
        "at-limit",
        snapshot("pick", "obj", "a", Some(&at_limit)),
    );
    let mut next = snapshot("pick-next", "obj", "b", Some(""));
    next.seq = 2;
    let current = register_one(&db, "empty", next);
    let req = BrowseMaterials {
        source_id: reg.source.id,
        material_id: Some(reg.material.id),
        version_ids: Some(vec![reg.version.id, current.version.id.clone()]),
    };
    let view = domain.browse_materials(&req).unwrap();
    assert!(view.missing.is_empty() && view.materials[0].retained);
    assert_eq!(view.diff.unwrap().removed, 262_144);

    for (value, reason) in [
        ("NULL", "未留存"),
        ("x'FF'", "不可读"),
        ("CAST(x'FF' AS TEXT)", "不可读"),
        ("CAST(zeroblob(1048577) AS TEXT)", "超限"),
    ] {
        db.execute(
            &format!("UPDATE files_versions SET content={value} WHERE id=?1"),
            [&current.version.id],
        )
        .unwrap();
        let view = domain.browse_materials(&req).unwrap();
        assert!(view.diff.is_none() && !view.materials[0].retained);
        assert_eq!(view.missing.len(), 1);
        assert!(view.missing[0].contains(reason));
    }
}
