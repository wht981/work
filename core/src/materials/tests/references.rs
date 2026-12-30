use super::{
    count_events, fetch_material_for_test, open_db, register_one, snapshot, stored_content,
    TestAccess,
};
use crate::materials::{
    DisclosePort, DiscloseReply, DiscloseRequest, DiscloseVerdict, Excerpt, Failure,
    MaterialsDomain, ObserveVerdict, PortResult, PreviewOutcome, ReferenceView, VersionObservation,
    DIRECTION_BACKWARD, DIRECTION_FORWARD, KIND_TEXT, STATE_REMOVED, STATE_SELECTED,
    STATE_UNAVAILABLE,
};
use handoff::api::files::{DiscloseReference, PreviewReference, RemoveReference, SelectReference};
use rusqlite::Connection;
use std::cell::{Cell, RefCell};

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

const BODY: &str = "甲🧭中e\u{301}乙";

fn reverse_request(db: &Connection) -> SelectReference {
    let reg = register_one(
        db,
        "register",
        snapshot("manual", "object", "content-1", Some(BODY)),
    );
    SelectReference {
        request_id: "reverse".into(),
        material_id: reg.material.id,
        version_id: reg.version.id,
        expected_revision: reg.material.revision,
        start: Some(6),
        end: Some(1),
    }
}

fn preview(id: &str) -> PreviewReference {
    PreviewReference {
        reference_id: id.into(),
        destination_id: Some(" destination ".into()),
    }
}

fn excerpt(domain: &MaterialsDomain<'_>, id: &str) -> Excerpt {
    let PreviewOutcome::Excerpt(result) = domain.preview_reference(&preview(id)).unwrap() else {
        panic!("预期可预览片段");
    };
    result
}

fn disclose(id: &str) -> DiscloseReference {
    DiscloseReference {
        request_id: format!("disclose-{id}"),
        reference_id: id.into(),
        expected_revision: 1,
        destination_id: "destination".into(),
        purpose_id: "review".into(),
        run_id: None,
    }
}

// 只记录交给许可检查的合成输入，始终拒绝交付。
#[derive(Default)]
struct RefuseDisclosure {
    checks: RefCell<Vec<DiscloseRequest>>,
    deliveries: Cell<usize>,
}

impl DisclosePort for RefuseDisclosure {
    fn authorize(&self, req: &DiscloseRequest) -> DiscloseVerdict {
        self.checks.borrow_mut().push(req.clone());
        DiscloseVerdict::Denied
    }

    fn deliver(&self, _: &DiscloseRequest) -> PortResult<DiscloseReply> {
        self.deliveries.set(self.deliveries.get() + 1);
        Err(Failure::Denied)
    }
}

fn assert_preview_matches_disclosure(
    domain: &MaterialsDomain<'_>,
    selection: &SelectReference,
    original: &ReferenceView,
    part: &Excerpt,
    port: &RefuseDisclosure,
) {
    let id = &original.reference.id;
    assert_eq!(&part.reference, original);
    assert_eq!(part.reference.direction, DIRECTION_BACKWARD);
    assert_eq!((part.end, part.start), (selection.start, selection.end));
    assert_eq!(part.text.as_deref(), Some("🧭中e\u{301}"));
    assert_eq!(part.withheld, ["outside_selection"]);
    assert_eq!(part.version_id, selection.version_id);
    assert_eq!(part.content_id, "content-1");
    assert_eq!(part.destination_id.as_deref(), Some("destination"));
    assert_eq!(
        domain.disclose_reference(&disclose(id), port),
        Err(Failure::Denied)
    );
    let checks = port.checks.borrow();
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].reference_id, *id);
    assert_eq!(checks[0].version_id, part.version_id);
    assert_eq!(checks[0].content_id, part.content_id);
    assert_eq!(
        Some(&checks[0].destination_id),
        part.destination_id.as_ref()
    );
    assert_eq!(Some(&checks[0].text), part.text.as_ref());
}

#[test]
fn p4_c04_normal() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let selection = reverse_request(&db);
    let original = domain.select_reference(&selection).unwrap();
    let id = &original.reference.id;
    let before = count_events(&db);
    let port = RefuseDisclosure::default();
    let part = excerpt(&domain, id);
    assert_eq!(domain.select_reference(&selection).unwrap(), original);
    assert_eq!(count_events(&db), before);
    assert_preview_matches_disclosure(&domain, &selection, &original, &part, &port);

    let remove = RemoveReference {
        request_id: "remove".into(),
        reference_id: id.clone(),
        expected_revision: original.reference.revision,
    };
    let removed = domain.remove_reference(&remove).unwrap();
    assert_eq!(domain.remove_reference(&remove).unwrap(), removed);
    assert_eq!(removed.direction, DIRECTION_BACKWARD);
    assert!(matches!(
        domain.preview_reference(&preview(id)),
        Ok(PreviewOutcome::Missing(_))
    ));
    assert!(matches!(
        domain.select_reference(&selection),
        Err(Failure::Stale(_))
    ));
    assert!(matches!(
        domain.disclose_reference(&disclose(id), &port),
        Err(Failure::Stale(_))
    ));
    assert_eq!(port.checks.borrow().len(), 1);
    assert_eq!(port.deliveries.get(), 0);
    assert_eq!(
        stored_content(&db, &selection.version_id).as_deref(),
        Some(BODY)
    );
    let changes: Vec<_> = domain
        .events()
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "ReferenceChanged")
        .collect();
    assert_eq!(changes.len(), 2);
    for (event, (rev, state)) in changes
        .iter()
        .zip([(1, STATE_SELECTED), (2, STATE_REMOVED)])
    {
        assert_eq!(event.object_id, *id);
        assert_eq!(event.revision, rev);
        assert_eq!(event.payload["state"], state);
    }
    let fresh = domain
        .select_reference(&SelectReference {
            request_id: "explicit-reselection".into(),
            ..selection
        })
        .unwrap();
    assert_ne!(fresh.reference.id, *id);
    assert_eq!(excerpt(&domain, &fresh.reference.id).text, part.text);
}

#[test]
fn p4_c04_reject() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let selection = reverse_request(&db);
    let whole = SelectReference {
        request_id: "whole".into(),
        start: None,
        end: None,
        ..selection.clone()
    };
    let selected = domain.select_reference(&whole).unwrap();
    let id = &selected.reference.id;
    let port = RefuseDisclosure::default();
    let part = excerpt(&domain, id);
    assert_eq!(part.text.as_deref(), Some(BODY));
    assert_eq!((part.start, part.end), (None, None));
    assert_eq!(
        domain.disclose_reference(&disclose(id), &port),
        Err(Failure::Denied)
    );
    assert_eq!(port.checks.borrow().len(), 1);
    let before = count_events(&db);
    for offset in [2, 8, i64::MAX, -1] {
        assert!(matches!(
            domain.select_reference(&SelectReference {
                request_id: format!("range-{offset}"),
                start: Some(offset),
                ..selection.clone()
            }),
            Err(Failure::Range(_))
        ));
    }
    assert_eq!(count_events(&db), before);
    let obs = VersionObservation {
        version_id: "v2".into(),
        content_id: "content-2".into(),
        kind: KIND_TEXT.into(),
        content: Some("新".into()),
        seq: 2,
        observed_at: "2026-12-30T01:00:00Z".into(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: None,
    };
    assert_eq!(
        domain
            .observe_material_version(&whole.material_id, &obs)
            .unwrap(),
        ObserveVerdict::Updated
    );
    let before = count_events(&db);
    let PreviewOutcome::Stale(notice) = domain.preview_reference(&preview(id)).unwrap() else {
        panic!("换版后不可沿用旧选择");
    };
    assert!(!notice.relocate);
    assert_eq!(notice.reference, selected.reference);
    assert_eq!(notice.current_version_id.as_ref(), Some(&obs.version_id));
    assert!(matches!(
        domain.select_reference(&whole),
        Err(Failure::Stale(_))
    ));
    assert!(matches!(
        domain.disclose_reference(&disclose(id), &port),
        Err(Failure::Stale(_))
    ));
    assert_eq!(count_events(&db), before);
    assert_eq!(port.checks.borrow().len(), 1);
    assert_eq!(port.deliveries.get(), 0);
    let counts: (i64, i64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM files_references),
                (SELECT count(*) FROM files_disclosures)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(counts, (1, 0));
}

#[test]
fn unavailable_source_blocks_preview_and_selection_replay() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let req = reverse_request(&db);
    let view = domain.select_reference(&req).unwrap();
    let id = &view.reference.id;
    assert_eq!(excerpt(&domain, id).reference, view);
    domain
        .observe_source_state(&view.reference.source_id, 1, STATE_UNAVAILABLE)
        .unwrap();
    let before = count_events(&db);
    assert!(matches!(
        domain.preview_reference(&preview(id)),
        Err(Failure::Unavailable(_))
    ));
    assert!(matches!(
        domain.select_reference(&req),
        Err(Failure::Unavailable(_))
    ));
    assert_eq!(count_events(&db), before);
}

#[test]
fn malformed_saved_selection_never_expands_to_whole_text() {
    let db = open_db();
    let access = TestAccess::allow_all();
    let domain = MaterialsDomain::with_access(&db, "local", &access);
    let req = reverse_request(&db);
    let view = domain.select_reference(&req).unwrap();
    let id = &view.reference.id;
    let before = count_events(&db);
    for (start, end) in [
        (Some(1), None),
        (None, Some(6)),
        (Some(1), Some(1)),
        (Some(1), Some(2)),
        (Some(1), Some(8)),
    ] {
        db.execute(
            "UPDATE files_references SET start=?1,end=?2 WHERE id=?3",
            (start, end, id),
        )
        .unwrap();
        assert!(matches!(
            domain.preview_reference(&preview(id)),
            Ok(PreviewOutcome::Missing(_))
        ));
        assert!(matches!(
            domain.select_reference(&req),
            Err(Failure::Stale(_))
        ));
    }
    assert_eq!(count_events(&db), before);
}
