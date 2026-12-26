use super::{
    access, count_rows, current_point, decide, fixture, fx, link, read_all, report, seed_delivery,
    Fx,
};
use crate::delivery::DeliverySnapshot;
use handoff::api::code;
use handoff::api::delivery::{MarkReportUnavailable, RecordDecision, RegisterDelivery};
use rusqlite::Connection;
use std::path::PathBuf;

// Public snapshot includes point revisions, basis, decisions and history.
// Also catch leaked events, replay entries and id allocation on rejection.
fn saved(f: &mut Fx) -> (DeliverySnapshot, i64, i64, String) {
    (
        read_all(f),
        count_rows(f, "dapi_events"),
        count_rows(f, "dapi_requests"),
        f.db.query_row("SELECT value FROM dapi_meta WHERE key='seq'", [], |r| {
            r.get(0)
        })
        .unwrap(),
    )
}

#[test]
fn frozen_version_rejects_old_link_before_source_and_old_basis_at_acceptance() {
    let mut f = fx();
    let b = seed_delivery(&mut f, "b", "editor", "B", "old");
    let c = seed_delivery(&mut f, "c", "editor", "C", "new");
    let before = saved(&mut f);
    let err = link(&mut f, "late", &c.delivery, "editor", "B", "trial", "pass").unwrap_err();
    assert_eq!(err.code, code::REVISION_MISMATCH);
    assert_eq!(f.source.calls.get(), 0);
    assert_eq!(saved(&mut f), before);
    let late = link(&mut f, "late", &b.delivery, "editor", "B", "trial", "pass").unwrap();
    assert_eq!(late.affected_points, [b.points[0].id.clone()]);
    let before = saved(&mut f);
    let err = decide(
        &mut f,
        "accept",
        &c.points[0],
        "accept",
        vec![late.evidence.id],
        "",
    )
    .unwrap_err();
    assert_eq!(err.code, code::REVISION_MISMATCH);
    assert_eq!(saved(&mut f), before);
    let current = link(
        &mut f,
        "current",
        &c.delivery,
        "editor",
        "C",
        "trial",
        "pass",
    )
    .unwrap();
    let point = current_point(&mut f, &c.points[0].id);
    let err = decide(
        &mut f,
        "accept",
        &c.points[0],
        "accept",
        vec![current.evidence.id.clone()],
        "",
    )
    .unwrap_err();
    assert_eq!(err.code, code::REVISION_MISMATCH);
    let accepted = decide(
        &mut f,
        "accept",
        &point,
        "accept",
        vec![current.evidence.id],
        "",
    )
    .unwrap();
    let before = saved(&mut f);
    let err = decide(
        &mut f,
        "repeat",
        &accepted.points[0],
        "accept",
        accepted.decisions[0].evidence_ids.clone(),
        "",
    )
    .unwrap_err();
    assert_eq!(err.code, code::INVALID);
    assert_eq!(saved(&mut f), before);
    assert_eq!(f.source.calls.get(), 2);
}

#[test]
fn different_task_and_target_cannot_borrow_the_same_version_label() {
    let mut f = fx();
    let a = seed_delivery(&mut f, "a", "editor", "C", "a");
    let ev = link(&mut f, "link", &a.delivery, "editor", "C", "trial", "pass").unwrap();
    seed_delivery(&mut f, "seed", "reader", "C", "reader");
    f.api.ingest_report(&mut f.db, &report("rb", "b")).unwrap();
    let b = f
        .api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &RegisterDelivery {
                request_id: "b".into(),
                report_ids: vec!["rb".into()],
                artifact_version_ids: vec!["av-reader-C".into()],
                recipient_id: "me".into(),
                criteria: "enter".into(),
                task_ids: vec!["task-2".into()],
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap();
    let before = saved(&mut f);
    let err = decide(
        &mut f,
        "accept",
        &b.points[0],
        "accept",
        vec![ev.evidence.id],
        "",
    )
    .unwrap_err();
    assert_eq!(err.code, code::REVISION_MISMATCH);
    assert_eq!(saved(&mut f), before);
}

#[test]
fn unavailable_delivery_report_blocks_resume_without_extra_evidence() {
    for state in ["missing", "withdrawn"] {
        let mut f = fx();
        let a = seed_delivery(&mut f, "a", "editor", "C", "a");
        let b = seed_delivery(&mut f, "b", "reader", "C", "b");
        let deferred = decide(&mut f, "hold", &a.points[0], "defer", vec![], "").unwrap();
        f.api
            .mark_report_unavailable(
                &mut f.db,
                &access(),
                &f.clock,
                &MarkReportUnavailable {
                    request_id: "mark".into(),
                    report_id: a.delivery.report_ids[0].clone(),
                    expected_revision: 1,
                    state: state.into(),
                },
            )
            .unwrap();
        let before = saved(&mut f);
        let p = current_point(&mut f, &a.points[0].id);
        assert_eq!(p, deferred.points[0]);
        let err = decide(&mut f, "resume", &p, "resume", vec![], "").unwrap_err();
        assert_eq!(err.code, code::TEMPORARILY_UNAVAILABLE);
        assert!(err.reason.contains("rep-a"));
        assert_eq!(saved(&mut f), before);
        assert_eq!(
            decide(&mut f, "resume", &a.points[0], "defer", vec![], "")
                .unwrap_err()
                .code,
            code::REVISION_MISMATCH
        );
        assert_eq!(
            decide(&mut f, "hold", &a.points[0], "defer", vec![], "").unwrap(),
            deferred
        );
        assert_eq!(saved(&mut f), before);
        assert_eq!(
            decide(&mut f, "other", &b.points[0], "defer", vec![], "")
                .unwrap()
                .points[0]
                .state,
            "deferred"
        );
    }
}

struct Archive(PathBuf);

impl Archive {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "work-delivery-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn open(&self) -> Fx {
        fixture(Connection::open(self.0.join("review.db")).unwrap())
    }
}

impl Drop for Archive {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn second_decision_event_failure_rolls_back_reopens_and_replays_once() {
    let archive = Archive::new();
    let mut f = archive.open();
    let a = seed_delivery(&mut f, "a", "editor", "C", "a");
    let b = seed_delivery(&mut f, "b", "reader", "C", "b");
    let points = [&a.points[0], &b.points[0]];
    let batch = RecordDecision {
        request_id: "hold".into(),
        point_ids: points.iter().map(|p| p.id.clone()).collect(),
        expected_revisions: points.iter().map(|p| p.revision).collect(),
        delivery_ids: points.iter().map(|p| p.delivery_id.clone()).collect(),
        target_ids: points.iter().map(|p| p.target_id.clone()).collect(),
        versions: points.iter().map(|p| p.version.clone()).collect(),
        criterion: "enter".into(),
        action: "defer".into(),
        evidence_ids: vec![],
        reason: String::new(),
        supersedes_ids: None,
    };
    let before = saved(&mut f);
    f.db.execute_batch(
        "CREATE TEMP TRIGGER stop_second BEFORE INSERT ON dapi_events
        WHEN NEW.kind='DecisionRecorded'
          AND (SELECT count(*) FROM dapi_events WHERE kind='DecisionRecorded')=1
          AND (SELECT count(*) FROM dapi_decisions)=2
          AND (SELECT count(*) FROM dapi_points WHERE state='deferred')=2
        BEGIN SELECT RAISE(ABORT, 'second event stopped'); END;",
    )
    .unwrap();
    let submit = |f: &mut Fx| {
        f.api
            .record_decision(&mut f.db, &access(), &f.clock, &batch)
    };
    let err = submit(&mut f).unwrap_err();
    assert_eq!(err.code, code::TEMPORARILY_UNAVAILABLE);
    assert!(err.reason.contains("second event stopped"));
    assert_eq!(saved(&mut f), before);
    drop(f);
    let mut f = archive.open();
    assert_eq!(saved(&mut f), before);
    assert_eq!(count_rows(&f, "dapi_decisions"), 0);
    let held = submit(&mut f).unwrap();
    assert_eq!(held.events.len(), 2);
    assert_eq!(held.decisions.len(), 2);
    let committed = saved(&mut f);
    drop(f);
    let mut f = archive.open();
    assert_eq!(saved(&mut f), committed);
    assert_eq!(submit(&mut f).unwrap(), held);
    assert_eq!(saved(&mut f), committed);
    let resumed = decide(&mut f, "resume", &held.points[0], "resume", vec![], "").unwrap();
    assert_eq!(resumed.points[0].state, "pending");
    assert_eq!(current_point(&mut f, &held.points[1].id).state, "deferred");
}

#[test]
fn failed_point_event_reopens_without_link_and_retry_verifies_again() {
    let archive = Archive::new();
    let mut f = archive.open();
    let a = seed_delivery(&mut f, "a", "editor", "C", "a");
    let before = saved(&mut f);
    f.db.execute_batch(
        "CREATE TEMP TRIGGER stop_link BEFORE INSERT ON dapi_events
        WHEN NEW.kind='DecisionPointChanged'
          AND EXISTS(SELECT 1 FROM dapi_events WHERE kind='EvidenceChanged')
          AND (SELECT revision FROM dapi_points)=2
        BEGIN SELECT RAISE(ABORT, 'link event stopped'); END;",
    )
    .unwrap();
    let submit = |f: &mut Fx| link(f, "link", &a.delivery, "editor", "C", "trial", "pass");
    let err = submit(&mut f).unwrap_err();
    assert_eq!(err.code, code::TEMPORARILY_UNAVAILABLE);
    assert!(err.reason.contains("link event stopped"));
    assert_eq!(f.source.calls.get(), 1);
    assert_eq!(saved(&mut f), before);
    drop(f);
    let mut f = archive.open();
    assert_eq!(saved(&mut f), before);
    assert_eq!(count_rows(&f, "dapi_evidence"), 0);
    let linked = submit(&mut f).unwrap();
    assert_eq!(linked.events.len(), 2);
    assert_eq!(f.source.calls.get(), 1);
    let committed = saved(&mut f);
    drop(f);
    let mut f = archive.open();
    assert_eq!(submit(&mut f).unwrap(), linked);
    assert_eq!(f.source.calls.get(), 0);
    assert_eq!(saved(&mut f), committed);
}
