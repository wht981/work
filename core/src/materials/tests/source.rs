use super::fixtures::{DiscloseMock, SourceMock, TestScope};
use super::{inspect_plain, open_db, register_one, snapshot, stored_content, TestAccess};
use crate::materials::{
    init, DiscloseReply, DiscloseVerdict, Failure, MaterialsDomain, PreviewOutcome,
    STATE_AVAILABLE, STATE_REVOKED, STATE_UNAVAILABLE,
};
use handoff::api::files::{
    BrowseMaterials, DiscloseReference, InspectLocation, PreviewReference, RevokeSource,
    SelectReference,
};
use rusqlite::Connection;

#[test]
fn revoke_source_clears_cache_and_lists_retained_copies() {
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
    let disclose = DiscloseMock::new(
        DiscloseVerdict::Approved,
        Ok(DiscloseReply::Delivered {
            receipt: "receipt-1".into(),
        }),
    );
    let out = domain
        .disclose_reference(
            &DiscloseReference {
                request_id: "disc-1".into(),
                reference_id: ref_view.reference.id.clone(),
                expected_revision: 1,
                destination_id: "dest-1".into(),
                purpose_id: "purpose-1".into(),
                run_id: Some("run-1".into()),
            },
            &disclose,
        )
        .unwrap();
    assert_eq!(out.receipt, "receipt-1");
    assert_eq!(out.disclosure_id, "disclosure-1");
    // 修订不符拒绝且不改状态。
    assert!(matches!(
        domain.revoke_source(&RevokeSource {
            request_id: "rv-bad".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 9,
        }),
        Err(Failure::Stale(_))
    ));
    let revoked = domain
        .revoke_source(&RevokeSource {
            request_id: "rv-1".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 1,
        })
        .unwrap();
    assert_eq!(revoked.source.revision, 2);
    assert_eq!(revoked.source.state, STATE_REVOKED);
    assert_eq!(
        revoked.affected_references,
        vec![ref_view.reference.id.clone()]
    );
    assert_eq!(revoked.cache_cleared, 1);
    assert_eq!(revoked.retained.len(), 1);
    assert!(revoked.retained[0].contains("dest-1"));
    // 派生缓存清空，预览/浏览只保留缺失原因，不再返回正文。
    let content = stored_content(&db, &reg.version.id);
    assert!(content.is_none());
    match domain
        .preview_reference(&PreviewReference {
            reference_id: ref_view.reference.id.clone(),
            destination_id: None,
        })
        .unwrap()
    {
        PreviewOutcome::Revoked(_) => {}
        other => panic!("unexpected {other:?}"),
    }
    let browse = domain
        .browse_materials(&BrowseMaterials {
            source_id: reg.source.id.clone(),
            material_id: None,
            version_ids: None,
        })
        .unwrap();
    assert!(!browse.materials[0].retained);
    assert_eq!(browse.source.state, STATE_REVOKED);
    // 撤回后披露重放与新的披露都拒绝，且不调用交付端口。
    assert!(matches!(
        domain.disclose_reference(
            &DiscloseReference {
                request_id: "disc-1".into(),
                reference_id: ref_view.reference.id.clone(),
                expected_revision: 1,
                destination_id: "dest-1".into(),
                purpose_id: "purpose-1".into(),
                run_id: Some("run-1".into()),
            },
            &disclose
        ),
        Err(Failure::Revoked)
    ));
    assert_eq!(disclose.calls(), 1);
    assert!(matches!(
        domain.revoke_source(&RevokeSource {
            request_id: "rv-2".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 2,
        }),
        Err(Failure::Revoked)
    ));
    let events = domain.events().unwrap();
    let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
    assert!(kinds.contains(&"SourceChanged"));
    let last_source_event = events
        .iter()
        .rev()
        .find(|e| e.kind == "SourceChanged")
        .unwrap();
    assert_eq!(last_source_event.payload["state"], STATE_REVOKED);
    assert_eq!(last_source_event.payload["revision"], 2);
}

#[test]
fn observe_source_state_transitions_and_revocation_boundary() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(&db, "reg-1", snapshot("sel-1", "obj-1", "C", Some("正文")));
    let unavailable = domain
        .observe_source_state(&reg.source.id, 1, STATE_UNAVAILABLE)
        .unwrap();
    assert_eq!(unavailable.state, STATE_UNAVAILABLE);
    assert_eq!(unavailable.revision, 2);
    // 重复同态观测零副作用。
    let same = domain
        .observe_source_state(&reg.source.id, 2, STATE_UNAVAILABLE)
        .unwrap();
    assert_eq!(same, unavailable);
    // 旧修订观测拒绝。
    assert!(matches!(
        domain.observe_source_state(&reg.source.id, 1, STATE_AVAILABLE),
        Err(Failure::Stale(_))
    ));
    let available = domain
        .observe_source_state(&reg.source.id, 2, STATE_AVAILABLE)
        .unwrap();
    assert_eq!(available.state, STATE_AVAILABLE);
    assert_eq!(available.revision, 3);
    // 不可用来源不能选择引用。
    domain
        .observe_source_state(&reg.source.id, 3, STATE_UNAVAILABLE)
        .unwrap();
    assert!(matches!(
        domain.select_reference(&SelectReference {
            request_id: "sel-unavail".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 1,
            start: None,
            end: None,
        }),
        Err(Failure::Unavailable(_))
    ));
    domain
        .observe_source_state(&reg.source.id, 4, STATE_AVAILABLE)
        .unwrap();
    // 撤回后可信观测不可复活来源。
    domain
        .revoke_source(&RevokeSource {
            request_id: "rv".into(),
            source_id: reg.source.id.clone(),
            expected_revision: 5,
        })
        .unwrap();
    assert!(matches!(
        domain.observe_source_state(&reg.source.id, 6, STATE_AVAILABLE),
        Err(Failure::Revoked)
    ));
    // 非法状态名拒绝。
    assert!(matches!(
        domain.observe_source_state(&reg.source.id, 1, "weird"),
        Err(Failure::Invalid(_))
    ));
}

#[test]
fn b2_revoke_clears_lookups_lists_unknown_and_survives_reopen() {
    let dir = std::env::temp_dir().join(format!(
        "work-materials-r2-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("core.sqlite");
    let source_id;
    let location_id;
    {
        let db = Connection::open(&path).unwrap();
        init(&db).unwrap();
        let access = TestAccess::allow_all();
        let domain = MaterialsDomain::with_access(&db, "local", &access);
        let reg = register_one(
            &db,
            "reg-b2",
            snapshot("sel-b2", "obj-b2", "C2", Some("甲😀乙")),
        );
        source_id = reg.source.id.clone();
        location_id = inspect_plain(
            &db,
            &TestScope::granted("host-1", "root-1", Some("dir-1")),
            &SourceMock::new(),
            &source_id,
            1,
            "loc-b2",
        )
        .id;
        let _ = location_id;
        let ref_view = domain
            .select_reference(&SelectReference {
                request_id: "sel-b2".into(),
                material_id: reg.material.id.clone(),
                version_id: reg.version.id.clone(),
                expected_revision: 1,
                start: None,
                end: None,
            })
            .unwrap();
        // 披露结果未知：进入 retained 待处理说明。
        let unknown_port = DiscloseMock::new(DiscloseVerdict::Approved, Ok(DiscloseReply::Unknown));
        assert!(matches!(
            domain.disclose_reference(
                &DiscloseReference {
                    request_id: "disc-b2-unknown".into(),
                    reference_id: ref_view.reference.id.clone(),
                    expected_revision: 1,
                    destination_id: "dest-unknown".into(),
                    purpose_id: "purpose-b2".into(),
                    run_id: None,
                },
                &unknown_port
            ),
            Err(Failure::Unknown)
        ));
        db.execute(
            "INSERT INTO files_lookups(request_key,actor,account_id,action,frozen,result,external,source_id)
             VALUES('legacy-empty','local','acct-local','ReadMaterial','legacy','\"legacy-old\"',1,'')",
            [],
        )
        .unwrap();
        let revoked = domain
            .revoke_source(&RevokeSource {
                request_id: "rv-b2".into(),
                source_id: source_id.clone(),
                expected_revision: 1,
            })
            .unwrap();
        assert!(revoked.retained.iter().any(|r| r.contains("dest-unknown")));
        let legacy: Option<String> = db
            .query_row(
                "SELECT result FROM files_lookups WHERE request_key='legacy-empty'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(legacy.is_none());
        assert!(revoked.pending_cleanup.is_empty());
        let source_lookups: i64 = db
            .query_row(
                "SELECT count(*) FROM files_lookups WHERE source_id=?1 AND result IS NOT NULL",
                [&source_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(source_lookups, 0);
    }
    let db = Connection::open(&path).unwrap();
    init(&db).unwrap();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let scope = TestScope::granted("host-1", "root-1", Some("dir-1"));
    let fresh = SourceMock::new();
    assert!(matches!(
        domain.inspect_location(
            "loc-b2",
            &InspectLocation {
                source_id: source_id.clone(),
                source_revision: 1,
                candidate_id: "dir-1".into(),
                scope_id: "scope-1".into(),
                project_id: None,
                harness_id: None,
            },
            &scope,
            Some(&fresh),
            None
        ),
        Err(Failure::Revoked)
    ));
    assert_eq!(fresh.inspect_calls(), 0);
    let leaked: i64 = db
        .query_row(
            "SELECT count(*) FROM files_lookups
             WHERE result LIKE '%😀%' OR result LIKE '%/work/root%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(leaked, 0);
    drop(db);
    std::fs::remove_dir_all(&dir).ok();
}
