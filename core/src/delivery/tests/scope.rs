use super::{
    access, code_of, current_point, decide, fx, link, read_all, report, seed_delivery, Fx,
    RecordDecision, RegisterDelivery, RegisterDeliveryOutcome,
};
use handoff::api::code;

fn another(f: &mut Fx, name: &str, tasks: &[&str]) -> RegisterDeliveryOutcome {
    f.api.ingest_report(&mut f.db, &report(name, name)).unwrap();
    f.api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &RegisterDelivery {
                request_id: name.into(),
                report_ids: vec![name.into()],
                artifact_version_ids: vec!["av-input-C".into()],
                recipient_id: "me".into(),
                criteria: "enter".into(),
                task_ids: tasks.iter().map(|s| s.to_string()).collect(),
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap()
}

#[test]
fn cross_task_same_target_is_rejected_before_any_write() {
    let mut f = fx();
    let a = seed_delivery(&mut f, "a", "input", "C", "a");
    let ev = link(&mut f, "link", &a.delivery, "input", "C", "trial", "pass").unwrap();
    let b = another(&mut f, "b", &["task-2"]);
    let before = f.db.total_changes();
    let calls = f.source.calls.get();
    for action in ["accept", "adopt"] {
        let err = decide(
            &mut f,
            action,
            &b.points[0],
            action,
            vec![ev.evidence.id.clone()],
            "",
        )
        .unwrap_err();
        assert_eq!(code_of(&err), code::REVISION_MISMATCH);
        assert_eq!(f.db.total_changes(), before);
    }
    assert_eq!(current_point(&mut f, &b.points[0].id), b.points[0]);
    assert_eq!(f.source.calls.get(), calls);
}

#[test]
fn batch_partitions_evidence_by_task_and_never_partially_accepts() {
    let mut f = fx();
    let a = seed_delivery(&mut f, "a", "input", "C", "a");
    let b = another(&mut f, "b", &["task-2"]);
    let first = link(&mut f, "l-a", &a.delivery, "input", "C", "trial", "pass")
        .unwrap()
        .evidence
        .id;
    let second = link(&mut f, "l-b", &b.delivery, "input", "C", "trial", "pass")
        .unwrap()
        .evidence
        .id;
    let pa = current_point(&mut f, &a.points[0].id);
    let pb = current_point(&mut f, &b.points[0].id);
    let mut batch = RecordDecision {
        request_id: "batch".into(),
        point_ids: vec![pa.id, pb.id],
        expected_revisions: vec![pa.revision, pb.revision],
        delivery_ids: vec![pa.delivery_id, pb.delivery_id],
        target_ids: vec![pa.target_id, pb.target_id],
        versions: vec![pa.version, pb.version],
        criterion: "enter".into(),
        action: "accept".into(),
        evidence_ids: vec![first.clone()],
        reason: String::new(),
        supersedes_ids: None,
    };
    let before = f.db.total_changes();
    let err = f
        .api
        .record_decision(&mut f.db, &access(), &f.clock, &batch)
        .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    assert_eq!(f.db.total_changes(), before);
    batch.evidence_ids.insert(0, second.clone());
    let ok = f
        .api
        .record_decision(&mut f.db, &access(), &f.clock, &batch)
        .unwrap();
    assert_eq!(ok.decisions[0].evidence_ids, [first]);
    assert_eq!(ok.decisions[1].evidence_ids, [second]);
}

#[test]
fn unknown_origin_is_unavailable_before_any_write() {
    let mut f = fx();
    let a = seed_delivery(&mut f, "a", "input", "C", "a");
    let id = link(&mut f, "link", &a.delivery, "input", "C", "trial", "pass")
        .unwrap()
        .evidence
        .id;
    let point = current_point(&mut f, &a.points[0].id);
    // Inject a dangling internal link. Normal requests cannot rewrite this column.
    assert_eq!(
        f.db.execute(
            "UPDATE dapi_evidence SET delivery_id='missing' WHERE id=?1",
            [&id]
        )
        .unwrap(),
        1
    );
    let before = f.db.total_changes();
    let err = decide(&mut f, "take", &point, "accept", vec![id], "").unwrap_err();
    assert_eq!(code_of(&err), code::TEMPORARILY_UNAVAILABLE);
    assert_eq!(f.db.total_changes(), before);
}

#[test]
fn equal_scopes_can_reuse_evidence_across_reports() {
    for (tasks, other) in [
        (&[][..], &[][..]),
        (&["task-1"][..], &["task-1"][..]),
        (&["task-1", "task-2"][..], &["task-2", "task-1"][..]),
    ] {
        let mut f = fx();
        seed_delivery(&mut f, "seed", "input", "C", "seed");
        let a = another(&mut f, "a", tasks);
        let b = another(&mut f, "b", other);
        let id = link(&mut f, "link", &a.delivery, "input", "C", "trial", "pass")
            .unwrap()
            .evidence
            .id;
        let pa = current_point(&mut f, &a.points[0].id);
        for (request, point) in [("first", &pa), ("second", &b.points[0])] {
            let ok = decide(&mut f, request, point, "accept", vec![id.clone()], "").unwrap();
            assert_eq!(ok.decisions[0].evidence_ids, vec![id.clone()]);
        }
    }
}

#[test]
fn partial_overlap_and_mixed_empty_sets_never_match() {
    for (source, target) in [
        (&[][..], &["a"][..]),
        (&["a"][..], &[][..]),
        (&["a", "b"][..], &["a"][..]),
        (&["a"][..], &["b", "a"][..]),
        (&["a", "b"][..], &["b", "c"][..]),
    ] {
        let mut f = fx();
        seed_delivery(&mut f, "seed", "input", "C", "seed");
        let a = another(&mut f, "a", source);
        let b = another(&mut f, "b", target);
        let id = link(&mut f, "link", &a.delivery, "input", "C", "trial", "pass")
            .unwrap()
            .evidence
            .id;
        let before = f.db.total_changes();
        let err = decide(&mut f, "take", &b.points[0], "accept", vec![id], "").unwrap_err();
        assert_eq!(code_of(&err), code::REVISION_MISMATCH);
        assert_eq!(f.db.total_changes(), before);
    }
}

#[test]
fn one_foreign_item_rejects_a_mixed_pool_in_either_order() {
    let mut f = fx();
    let a = seed_delivery(&mut f, "a", "input", "C", "a");
    let b = another(&mut f, "b", &["task-2"]);
    let foreign = link(&mut f, "l-a", &a.delivery, "input", "C", "trial", "pass")
        .unwrap()
        .evidence
        .id;
    let own = link(&mut f, "l-b", &b.delivery, "input", "C", "trial", "pass")
        .unwrap()
        .evidence
        .id;
    let point = current_point(&mut f, &b.points[0].id);
    let snapshot = read_all(&mut f);
    let before = (f.db.total_changes(), f.source.calls.get());
    for pool in [
        vec![own.clone(), foreign.clone()],
        vec![foreign, own.clone()],
    ] {
        let err = decide(&mut f, "take", &point, "accept", pool, "").unwrap_err();
        assert_eq!(code_of(&err), code::REVISION_MISMATCH);
        assert_eq!(read_all(&mut f), snapshot);
        assert_eq!((f.db.total_changes(), f.source.calls.get()), before);
    }
    // Rejection did not consume the request ID or advance the point.
    decide(&mut f, "take", &point, "accept", vec![own], "").unwrap();
}

#[test]
fn unverifiable_origin_tasks_do_not_default_to_empty() {
    let mut f = fx();
    seed_delivery(&mut f, "seed", "input", "C", "seed");
    let a = another(&mut f, "a", &[]);
    let b = another(&mut f, "b", &[]);
    let id = link(&mut f, "link", &a.delivery, "input", "C", "trial", "pass")
        .unwrap()
        .evidence
        .id;
    for tasks in ["null", r#"[" "]"#, "["] {
        assert_eq!(
            f.db.execute(
                "UPDATE dapi_deliveries SET task_ids=?1 WHERE id=?2",
                [tasks, &a.delivery.id],
            )
            .unwrap(),
            1
        );
        let before = f.db.total_changes();
        let err = decide(&mut f, "take", &b.points[0], "accept", vec![id.clone()], "").unwrap_err();
        assert_eq!(code_of(&err), code::TEMPORARILY_UNAVAILABLE);
        assert_eq!(f.db.total_changes(), before);
    }
}
