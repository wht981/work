use super::{count_events, fetch_material_for_test, open_db, register_one, snapshot, TestAccess};
use crate::materials::{
    Failure, MaterialsDomain, PreviewOutcome, DIRECTION_BACKWARD, DIRECTION_FORWARD, STATE_REMOVED,
};
use handoff::api::files::{PreviewReference, RemoveReference, SelectReference};

#[test]
fn select_reference_utf16_reverse_ranges_and_remove() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let reg = register_one(
        &db,
        "reg-1",
        snapshot("sel-1", "obj-1", "C", Some("甲😀乙")),
    );
    assert_eq!(reg.version.id.is_empty(), false);
    let material_rev = fetch_material_for_test(&db, &reg.material.id);
    let events_before = count_events(&db);

    let partial = domain
        .select_reference(&SelectReference {
            request_id: "sel-1".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: material_rev,
            start: Some(1),
            end: Some(3),
        })
        .unwrap();
    assert_eq!(partial.reference.start, Some(1));
    assert_eq!(partial.reference.end, Some(3));
    assert_eq!(partial.direction, DIRECTION_FORWARD);
    assert_eq!(partial.reference.revision, 1);
    assert_eq!(count_events(&db), events_before + 1);

    let excerpt = domain
        .preview_reference(&PreviewReference {
            reference_id: partial.reference.id.clone(),
            destination_id: Some("dest-1".into()),
        })
        .unwrap();
    match excerpt {
        PreviewOutcome::Excerpt(e) => {
            assert_eq!(e.text.as_deref(), Some("😀"));
            assert_eq!(e.destination_id.as_deref(), Some("dest-1"));
            assert_eq!(e.start, Some(1));
            assert_eq!(e.end, Some(3));
            assert_eq!(e.withheld, vec!["outside_selection".to_string()]);
        }
        other => panic!("unexpected preview {other:?}"),
    }

    // 反向选区：anchor > focus 时规范化为 [end,start) 并保留 backward。
    let reversed = domain
        .select_reference(&SelectReference {
            request_id: "sel-rev".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: material_rev,
            start: Some(3),
            end: Some(1),
        })
        .unwrap();
    assert_eq!(reversed.reference.start, Some(1));
    assert_eq!(reversed.reference.end, Some(3));
    assert_eq!(reversed.direction, DIRECTION_BACKWARD);
    match domain
        .preview_reference(&PreviewReference {
            reference_id: reversed.reference.id.clone(),
            destination_id: None,
        })
        .unwrap()
    {
        PreviewOutcome::Excerpt(e) => {
            assert_eq!(e.reference.direction, DIRECTION_BACKWARD);
            assert_eq!(e.text.as_deref(), Some("😀"));
        }
        other => panic!("unexpected preview {other:?}"),
    }

    // 越界、切开代理对、空选区、单边偏移、修订漂移全部拒绝，事件数不变。
    let before_bad = count_events(&db);
    for (start, end, expected) in [
        (1, 2, "range"),
        (-1, 1, "range"),
        (1, 1, "range"),
        (1, 99, "range"),
        (4, 5, "range"),
    ] {
        let err = domain
            .select_reference(&SelectReference {
                request_id: format!("bad-{start}-{end}"),
                material_id: reg.material.id.clone(),
                version_id: reg.version.id.clone(),
                expected_revision: material_rev,
                start: Some(start),
                end: Some(end),
            })
            .unwrap_err();
        assert_eq!(err.candidate(), expected, "{start}..{end}");
    }
    assert!(matches!(
        domain.select_reference(&SelectReference {
            request_id: "bad-one".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: material_rev,
            start: Some(0),
            end: None,
        }),
        Err(Failure::Invalid(_))
    ));
    assert!(matches!(
        domain.select_reference(&SelectReference {
            request_id: "bad-rev".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: 99,
            start: None,
            end: None,
        }),
        Err(Failure::Stale(_))
    ));
    assert!(matches!(
        domain.select_reference(&SelectReference {
            request_id: "bad-ver".into(),
            material_id: reg.material.id.clone(),
            version_id: "version-missing".into(),
            expected_revision: material_rev,
            start: None,
            end: None,
        }),
        Err(Failure::Stale(_))
    ));
    assert_eq!(count_events(&db), before_bad);

    // 整件选择。
    let whole = domain
        .select_reference(&SelectReference {
            request_id: "sel-whole".into(),
            material_id: reg.material.id.clone(),
            version_id: reg.version.id.clone(),
            expected_revision: material_rev,
            start: None,
            end: None,
        })
        .unwrap();
    match domain
        .preview_reference(&PreviewReference {
            reference_id: whole.reference.id.clone(),
            destination_id: None,
        })
        .unwrap()
    {
        PreviewOutcome::Excerpt(e) => {
            assert_eq!(e.text.as_deref(), Some("甲😀乙"));
            assert!(e.withheld.is_empty());
        }
        other => panic!("unexpected preview {other:?}"),
    }

    // 移除：修订不符拒绝；正确移除后预览缺失、重复移除拒绝。
    assert!(matches!(
        domain.remove_reference(&RemoveReference {
            request_id: "rm-bad".into(),
            reference_id: whole.reference.id.clone(),
            expected_revision: 9,
        }),
        Err(Failure::Stale(_))
    ));
    let removed = domain
        .remove_reference(&RemoveReference {
            request_id: "rm-1".into(),
            reference_id: whole.reference.id.clone(),
            expected_revision: 1,
        })
        .unwrap();
    assert_eq!(removed.reference.state, STATE_REMOVED);
    assert_eq!(removed.reference.revision, 2);
    assert!(matches!(
        domain.preview_reference(&PreviewReference {
            reference_id: whole.reference.id.clone(),
            destination_id: None,
        }),
        Ok(PreviewOutcome::Missing(_))
    ));
    assert!(matches!(
        domain.remove_reference(&RemoveReference {
            request_id: "rm-again".into(),
            reference_id: whole.reference.id.clone(),
            expected_revision: 2,
        }),
        Err(Failure::Stale(_))
    ));
}
