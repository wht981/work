use super::{count_events, open_db, register_one, snapshot, Selections, TestAccess};
use crate::materials::{
    Failure, MaterialsDomain, NoSelections, PreviewOutcome, KIND_BINARY, STATE_AVAILABLE,
    STATE_REVOKED,
};
use handoff::api::files::{
    BrowseMaterials, PreviewReference, RegisterMaterial, RemoveReference, RevokeSource,
    SelectReference,
};

#[test]
fn register_browse_and_idempotent_requests() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let s1 = snapshot("sel-1", "obj-1", "C", Some("甲😀乙"));
    let selections = Selections::new(vec![s1.clone()]);
    let req = RegisterMaterial {
        request_id: "req-1".into(),
        selection_id: "sel-1".into(),
        source_id: None,
        expected_revision: None,
    };
    let first = domain.register_material(&req, &selections).unwrap();
    assert_eq!(first.source.state, STATE_AVAILABLE);
    assert_eq!(first.source.revision, 1);
    assert_eq!(first.material.revision, 1);
    assert!(first.changed && !first.replayed);
    assert_eq!(
        first.material.version_id.as_deref(),
        Some(first.version.id.as_str())
    );
    let events_after_first = count_events(&db);
    assert_eq!(events_after_first, 2);

    // 同 requestId 同参重放：同结果、无新事实、零事件。
    let replay = domain.register_material(&req, &selections).unwrap();
    assert!(replay.replayed && !replay.changed);
    assert_eq!(replay.version.id, first.version.id);
    assert_eq!(replay.material.id, first.material.id);
    assert_eq!(count_events(&db), events_after_first);

    // 同 requestId 异参：conflict，状态不变。
    let mut changed = req.clone();
    changed.selection_id = "other-sel".into();
    assert!(matches!(
        domain.register_material(&changed, &selections),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(count_events(&db), events_after_first);

    // 不同 requestId 重报同事实：duplicate，零副作用。
    let again = domain
        .register_material(
            &RegisterMaterial {
                request_id: "req-2".into(),
                selection_id: "sel-1".into(),
                source_id: Some(first.source.id.clone()),
                expected_revision: Some(1),
            },
            &selections,
        )
        .unwrap();
    assert!(!again.replayed && !again.changed);
    assert_eq!(again.material.id, first.material.id);
    assert_eq!(again.version.id, first.version.id);

    let browse = domain
        .browse_materials(&BrowseMaterials {
            source_id: first.source.id.clone(),
            material_id: None,
            version_ids: None,
        })
        .unwrap();
    assert_eq!(browse.source.id, first.source.id);
    assert_eq!(browse.materials.len(), 1);
    assert!(browse.materials[0].retained);
    assert_eq!(browse.materials[0].versions.len(), 1);
    assert!(browse.diff.is_none());

    let missing_browse = domain
        .browse_materials(&BrowseMaterials {
            source_id: first.source.id.clone(),
            material_id: None,
            version_ids: Some(vec![first.version.id.clone(), "version-missing".into()]),
        })
        .unwrap();
    assert!(missing_browse.diff.is_none());
    assert_eq!(missing_browse.missing, vec!["version-missing".to_string()]);
    assert!(matches!(
        domain.browse_materials(&BrowseMaterials {
            source_id: "source-missing".into(),
            material_id: None,
            version_ids: None,
        }),
        Err(Failure::Missing(_))
    ));
    assert!(matches!(
        domain.browse_materials(&BrowseMaterials {
            source_id: first.source.id,
            material_id: None,
            version_ids: Some(vec!["a".into(), "b".into(), "c".into()]),
        }),
        Err(Failure::Invalid(_))
    ));
}

#[test]
fn register_source_reuse_expected_revision_and_binary() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let s1 = snapshot("sel-1", "obj-1", "C", Some("正文"));
    let s2 = snapshot("sel-2", "obj-2", "D", Some("另一份"));
    let selections = Selections::new(vec![s1, s2]);
    let first = domain
        .register_material(
            &RegisterMaterial {
                request_id: "req-1".into(),
                selection_id: "sel-1".into(),
                source_id: None,
                expected_revision: None,
            },
            &selections,
        )
        .unwrap();
    // 同来源范围自动复用已有来源。
    let second = domain
        .register_material(
            &RegisterMaterial {
                request_id: "req-2".into(),
                selection_id: "sel-2".into(),
                source_id: None,
                expected_revision: None,
            },
            &selections,
        )
        .unwrap();
    assert_eq!(second.source.id, first.source.id);
    assert_ne!(second.material.id, first.material.id);
    // 复用给定来源时缺预期修订或修订不符都拒绝，且不写新事实。
    let before = count_events(&db);
    assert!(matches!(
        domain.register_material(
            &RegisterMaterial {
                request_id: "req-3".into(),
                selection_id: "sel-2".into(),
                source_id: Some(first.source.id.clone()),
                expected_revision: None,
            },
            &selections,
        ),
        Err(Failure::Missing(_))
    ));
    assert!(matches!(
        domain.register_material(
            &RegisterMaterial {
                request_id: "req-4".into(),
                selection_id: "sel-2".into(),
                source_id: Some(first.source.id.clone()),
                expected_revision: Some(9),
            },
            &selections,
        ),
        Err(Failure::Stale(_))
    ));
    assert_eq!(count_events(&db), before);

    // 二进制快照带正文被拒；无正文的二进制可登记且选择整件。
    let mut bad_binary = snapshot("sel-bad", "obj-bin", "B", Some("文本"));
    bad_binary.kind = KIND_BINARY.to_string();
    let bad_selections = Selections::new(vec![bad_binary]);
    assert!(matches!(
        domain.register_material(
            &RegisterMaterial {
                request_id: "req-bad".into(),
                selection_id: "sel-bad".into(),
                source_id: None,
                expected_revision: None,
            },
            &bad_selections,
        ),
        Err(Failure::Invalid(_))
    ));
    let mut binary = snapshot("sel-bin", "obj-bin", "B", None);
    binary.kind = KIND_BINARY.to_string();
    let binary_selections = Selections::new(vec![binary]);
    let bin = domain
        .register_material(
            &RegisterMaterial {
                request_id: "req-bin".into(),
                selection_id: "sel-bin".into(),
                source_id: None,
                expected_revision: None,
            },
            &binary_selections,
        )
        .unwrap();
    let whole = domain
        .select_reference(&SelectReference {
            request_id: "req-bin-ref".into(),
            material_id: bin.material.id.clone(),
            version_id: bin.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        })
        .unwrap();
    let preview = domain
        .preview_reference(&PreviewReference {
            reference_id: whole.reference.id.clone(),
            destination_id: None,
        })
        .unwrap();
    match preview {
        PreviewOutcome::Excerpt(excerpt) => {
            assert!(excerpt.text.is_none());
            assert_eq!(excerpt.withheld, vec!["binary".to_string()]);
        }
        other => panic!("unexpected preview {other:?}"),
    }
    assert!(matches!(
        domain.select_reference(&SelectReference {
            request_id: "req-bin-off".into(),
            material_id: bin.material.id,
            version_id: bin.version.id,
            expected_revision: 1,
            start: Some(0),
            end: Some(1),
        }),
        Err(Failure::Range(_))
    ));
    // 缺失快照拒绝。
    assert!(matches!(
        domain.register_material(
            &RegisterMaterial {
                request_id: "req-missing".into(),
                selection_id: "nope".into(),
                source_id: None,
                expected_revision: None,
            },
            &NoSelections,
        ),
        Err(Failure::Missing(_))
    ));
}

#[test]
fn write_request_idempotency_and_conflicts() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    let req = SelectReference {
        request_id: "sel-req".into(),
        material_id: reg.material.id.clone(),
        version_id: reg.version.id.clone(),
        expected_revision: 1,
        start: Some(0),
        end: Some(1),
    };
    let first = domain.select_reference(&req).unwrap();
    let events = count_events(&db);
    let replay = domain.select_reference(&req).unwrap();
    assert_eq!(replay.reference.id, first.reference.id);
    assert_eq!(count_events(&db), events);
    let mut different = req.clone();
    different.start = Some(1);
    different.end = Some(3);
    assert!(matches!(
        domain.select_reference(&different),
        Err(Failure::Conflict(_))
    ));
    // 移除请求幂等与冲突。
    let rm = RemoveReference {
        request_id: "rm-req".into(),
        reference_id: first.reference.id.clone(),
        expected_revision: 1,
    };
    let removed = domain.remove_reference(&rm).unwrap();
    let replay_rm = domain.remove_reference(&rm).unwrap();
    assert_eq!(replay_rm, removed);
    let mut rm_diff = rm.clone();
    rm_diff.reference_id = "reference-other".into();
    assert!(matches!(
        domain.remove_reference(&rm_diff),
        Err(Failure::Conflict(_))
    ));
    // 撤回请求幂等与冲突。
    let rv = RevokeSource {
        request_id: "rv-req".into(),
        source_id: reg.source.id.clone(),
        expected_revision: 1,
    };
    let revoked = domain.revoke_source(&rv).unwrap();
    let replay_rv = domain.revoke_source(&rv).unwrap();
    assert_eq!(replay_rv, revoked);
    assert_eq!(revoked.source.state, STATE_REVOKED);
    let mut rv_diff = rv.clone();
    rv_diff.expected_revision = 2;
    assert!(matches!(
        domain.revoke_source(&rv_diff),
        Err(Failure::Conflict(_))
    ));
    // 撤回后重放选择请求按当前读权拒绝，不泄露旧结果。
    assert!(matches!(
        domain.select_reference(&req),
        Err(Failure::Revoked)
    ));
}

#[test]
fn selection_identity_and_host_must_match_before_writing() {
    use crate::materials::{SelectionPort, SelectionSnapshot};
    struct WrongSelection;
    impl SelectionPort for WrongSelection {
        fn resolve(&self, _: &str, _: &str) -> Option<SelectionSnapshot> {
            Some(snapshot("other", "obj", "unexpected", Some("意外")))
        }
    }
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let mut req = RegisterMaterial {
        request_id: "req".into(),
        selection_id: "pick".into(),
        source_id: None,
        expected_revision: None,
    };
    assert!(matches!(
        domain.register_material(&req, &WrongSelection),
        Err(Failure::Invalid(_))
    ));
    assert_eq!(count_events(&db), 0);
    let mut local = snapshot("pick", "doc", "C", Some("甲"));
    local.host_id = None;
    let registered = domain
        .register_material(&req, &Selections::new(vec![local]))
        .unwrap();
    req.request_id = "host".into();
    req.source_id = Some(registered.source.id);
    req.expected_revision = Some(1);
    let other = Selections::new(vec![snapshot("pick", "doc2", "D", Some("乙"))]);
    assert!(matches!(
        domain.register_material(&req, &other),
        Err(Failure::Invalid(_))
    ));
    assert_eq!(count_events(&db), 2);
}
