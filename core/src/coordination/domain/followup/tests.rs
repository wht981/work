use super::CoordinationDomain;
use crate::delivery::{
    Access, DeliveryApi, DeliverySnapshot, EvidenceClaim, EvidenceSource, PeerReview, ReviewInput,
    ReviewState, SystemClock, Verdict,
};
use handoff::api::delivery::{LinkEvidence, ReadDeliveries, RegisterDelivery, Report};
use handoff::api::ApiError;
use rusqlite::Connection;
use std::collections::BTreeSet;

struct Fixture;

impl EvidenceSource for Fixture {
    fn verify(&self, _: &Report, _: &EvidenceClaim) -> Result<bool, ApiError> {
        Ok(true)
    }
}

fn deliveries() -> (Connection, DeliveryApi, Access, DeliverySnapshot) {
    let mut db = Connection::open_in_memory().unwrap();
    DeliveryApi::init(&mut db).unwrap();
    let api = DeliveryApi::new("owner");
    let owner = Access::owner("owner");
    let at = "2026-12-24T12:00:00Z";
    api.ingest_report(
        &mut db,
        &Report {
            id: "report".into(),
            event_id: "evt".into(),
            source_id: "fixture".into(),
            account_id: "local".into(),
            external_id: "obj".into(),
            recorded_at: at.into(),
            observed_at: at.into(),
            text_ref: None,
            state: "available".into(),
            revision: 1,
        },
    )
    .unwrap();
    for id in ["A", "B"] {
        let out = api
            .register_delivery(
                &mut db,
                &owner,
                &SystemClock,
                &RegisterDelivery {
                    request_id: id.into(),
                    task_ids: vec![id.into()],
                    recipient_id: "owner".into(),
                    report_ids: vec!["report".into()],
                    artifact_version_ids: vec![],
                    criteria: "ci".into(),
                    supersedes_id: None,
                    expected_revision: None,
                },
            )
            .unwrap();
        api.link_evidence(
            &mut db,
            &owner,
            &SystemClock,
            &Fixture,
            &LinkEvidence {
                request_id: format!("ev-{id}"),
                delivery_id: out.delivery.id.clone(),
                expected_revision: 1,
                report_id: "report".into(),
                target_id: out.points[0].target_id.clone(),
                version: out.points[0].version.clone(),
                criterion: "ci".into(),
                method: "ci".into(),
                finding: "pass".into(),
                reason: None,
                supersedes_id: None,
            },
        )
        .unwrap();
    }
    let snapshot = api
        .read_deliveries(
            &db,
            &owner,
            &ReadDeliveries {
                delivery_ids: None,
                task_id: None,
                after: None,
                limit: 2,
                include_history: true,
            },
        )
        .unwrap();
    (db, api, owner, snapshot)
}

#[test]
fn repeated_review_request_is_one_reminder_and_only_unresolved_tasks_need_recheck() {
    let (db, api, owner, snapshot) = deliveries();
    let peer = Access::owner("peer");
    let rows = &snapshot.deliveries;
    let request = |i: usize| ReviewInput {
        delivery: &rows[i].delivery,
        task_revisions: None,
        point: &rows[i].points[0].point,
        author_id: "writer",
        reviewer: Some(&peer),
        evidence_ids: std::slice::from_ref(&rows[i].evidence[0].id),
        reviewed: None,
    };
    let before = db.total_changes();
    let author = Access::owner("writer");
    for blocked in [
        ReviewInput {
            reviewer: Some(&author),
            ..request(0)
        },
        ReviewInput {
            evidence_ids: &[],
            ..request(0)
        },
    ] {
        let checks = api.review_checklist(&db, &owner, &[blocked]).unwrap();
        let held = CoordinationDomain::review_followups(&checks, &BTreeSet::new());
        assert!(held.reminders.is_empty());
        assert!(held.review_requests.is_empty());
        assert!(held.awaiting_owner.is_empty());
        assert!(held.rework.is_empty());
        assert_eq!(checks.gaps().count(), 1);
    }
    let first = api
        .review_checklist(&db, &owner, &[request(0), request(0)])
        .unwrap();
    let plan = CoordinationDomain::review_followups(&first, &BTreeSet::new());
    assert_eq!(plan.reminders.len(), 1);
    assert_eq!(plan.review_requests.len(), 1);
    let key = plan.review_requests[0];
    assert_eq!(key.reviewer_id.as_deref(), Some("peer"));
    assert!(plan.awaiting_owner.is_empty());
    let replay = CoordinationDomain::review_followups(&first, &plan.reminders);
    assert!(replay.reminders.is_empty());
    assert_eq!(replay.review_requests, plan.review_requests);

    let reviewed = |verdict| ReviewInput {
        reviewed: Some(PeerReview {
            key,
            actor_id: "peer",
            verdict,
        }),
        ..request(0)
    };
    let changes = api
        .review_checklist(&db, &owner, &[reviewed(Verdict::ChangesRequested)])
        .unwrap();
    let redo = CoordinationDomain::review_followups(&changes, &plan.reminders);
    assert_eq!(redo.rework, [key]);
    assert_eq!(redo.reminders.len(), 1);
    assert!(redo.awaiting_owner.is_empty());
    let passed = reviewed(Verdict::Pass);
    let waiting = api
        .review_checklist(&db, &owner, &[passed, request(1), passed])
        .unwrap();
    let mixed = CoordinationDomain::review_followups(&waiting, &plan.reminders);
    assert_eq!(mixed.awaiting_owner, [key]);
    assert_eq!(mixed.review_requests.len(), 1);
    assert_eq!(
        mixed.recheck_tasks,
        BTreeSet::from([rows[1].delivery.task_ids[0].as_str()])
    );
    assert_eq!(mixed.reminders.len(), 2);
    assert!(mixed
        .reminders
        .contains(&(ReviewState::AwaitingOwner, key.clone())));
    assert!(api
        .review_checklist(&db, &owner, &[passed, reviewed(Verdict::ChangesRequested)])
        .is_err());
    assert_eq!(db.total_changes(), before);
}
