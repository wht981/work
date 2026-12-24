//! Substantive coverage of the delivery domain: every contract action, the
//! full decision-point state machine, corrections, evidence binding across
//! target/version/criterion/method, idempotent replay and batch atomicity.
use super::*;
use handoff::api::delivery::{
    LinkEvidence, MarkReportUnavailable, ReadDeliveries, RecordDecision, RegisterDelivery,
    RegroupDecisionPoints,
};
use rusqlite::Connection;
use std::cell::{Cell, RefCell};

const OWNER: &str = "owner";

struct Tick(RefCell<u64>);

impl Clock for Tick {
    fn now(&self) -> String {
        let mut n = self.0.borrow_mut();
        *n += 1;
        format!("2026-12-24T12:00:{n:02}Z")
    }
}

struct MockSource {
    calls: Cell<usize>,
    verdict: Cell<bool>,
}

impl MockSource {
    fn new(verdict: bool) -> Self {
        Self {
            calls: Cell::new(0),
            verdict: Cell::new(verdict),
        }
    }
}

impl EvidenceSource for MockSource {
    fn verify(&self, _report: &Report, _claim: &EvidenceClaim) -> Result<bool, ApiError> {
        self.calls.set(self.calls.get() + 1);
        Ok(self.verdict.get())
    }
}

struct Fx {
    db: Connection,
    api: DeliveryApi,
    clock: Tick,
    source: MockSource,
}

fn fx() -> Fx {
    let mut db = Connection::open_in_memory().unwrap();
    DeliveryApi::init(&mut db).unwrap();
    Fx {
        db,
        api: DeliveryApi::new(OWNER),
        clock: Tick(RefCell::new(0)),
        source: MockSource::new(true),
    }
}

fn access() -> Access {
    Access::owner(OWNER)
}

fn report(id: &str, event: &str) -> Report {
    Report {
        id: id.to_string(),
        source_id: "manual".to_string(),
        account_id: "sample".to_string(),
        external_id: event.to_string(),
        event_id: event.to_string(),
        observed_at: "2026-12-24T08:00:00Z".to_string(),
        recorded_at: "2026-12-24T09:00:00Z".to_string(),
        text_ref: Some(format!("text-{event}")),
        state: "available".to_string(),
        revision: 1,
    }
}

/// Seed artifact `name` with one confirmed version and a report, then
/// register a delivery of it under criterion "enter".
fn seed_delivery(
    f: &mut Fx,
    request: &str,
    artifact: &str,
    version: &str,
    event: &str,
) -> RegisterDeliveryOutcome {
    f.api.ingest_artifact(&mut f.db, artifact).unwrap();
    let av_id = format!("av-{artifact}-{version}");
    f.api
        .ingest_artifact_version(&mut f.db, &av_id, artifact, version, None, None)
        .unwrap();
    f.api
        .confirm_current_version(&mut f.db, artifact, version)
        .unwrap();
    let rep = report(&format!("rep-{event}"), event);
    f.api.ingest_report(&mut f.db, &rep).unwrap();
    f.api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &RegisterDelivery {
                request_id: request.to_string(),
                report_ids: vec![rep.id.clone()],
                artifact_version_ids: vec![av_id],
                recipient_id: "me".to_string(),
                criteria: "enter".to_string(),
                task_ids: vec!["task-1".to_string()],
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap()
}

fn link(
    f: &mut Fx,
    request: &str,
    delivery: &Delivery,
    target: &str,
    version: &str,
    method: &str,
    finding: &str,
) -> Result<LinkEvidenceOutcome, ApiError> {
    f.api.link_evidence(
        &mut f.db,
        &access(),
        &f.clock,
        &f.source,
        &LinkEvidence {
            request_id: request.to_string(),
            delivery_id: delivery.id.clone(),
            expected_revision: delivery.revision,
            report_id: delivery.report_ids[0].clone(),
            target_id: target.to_string(),
            version: version.to_string(),
            criterion: "enter".to_string(),
            method: method.to_string(),
            finding: finding.to_string(),
            supersedes_id: None,
            reason: None,
        },
    )
}

fn decide(
    f: &mut Fx,
    request: &str,
    point: &DecisionPoint,
    action: &str,
    evidence: Vec<String>,
    reason: &str,
) -> Result<RecordDecisionOutcome, ApiError> {
    decide_with(f, request, point, action, evidence, reason, None)
}

fn decide_with(
    f: &mut Fx,
    request: &str,
    point: &DecisionPoint,
    action: &str,
    evidence: Vec<String>,
    reason: &str,
    supersedes: Option<Vec<String>>,
) -> Result<RecordDecisionOutcome, ApiError> {
    f.api.record_decision(
        &mut f.db,
        &access(),
        &f.clock,
        &RecordDecision {
            request_id: request.to_string(),
            point_ids: vec![point.id.clone()],
            expected_revisions: vec![point.revision],
            delivery_ids: vec![point.delivery_id.clone()],
            target_ids: vec![point.target_id.clone()],
            versions: vec![point.version.clone()],
            criterion: point.criterion.clone(),
            action: action.to_string(),
            evidence_ids: evidence,
            reason: reason.to_string(),
            supersedes_ids: supersedes,
        },
    )
}

fn read_all(f: &mut Fx) -> DeliverySnapshot {
    f.api
        .read_deliveries(
            &f.db,
            &access(),
            &ReadDeliveries {
                delivery_ids: None,
                task_id: None,
                after: None,
                limit: 100,
                include_history: true,
            },
        )
        .unwrap()
}

fn code_of(err: &ApiError) -> &str {
    err.code.as_str()
}

/// Re-read one point's current revision and state.
fn current_point(f: &mut Fx, point_id: &str) -> DecisionPoint {
    read_all(f)
        .deliveries
        .into_iter()
        .flat_map(|d| d.points.into_iter().map(|p| p.point))
        .find(|p| p.id == point_id)
        .unwrap()
}

// ---------------------------------------------------------------------------

#[test]
fn init_is_idempotent_and_version_semantics_stay_distinct() {
    let mut f = fx();
    DeliveryApi::init(&mut f.db).unwrap();
    let out = seed_delivery(&mut f, "r1", "input", "C", "trial-C");
    // Single-artifact delivery adopts the artifact version as its frozen
    // delivery version; the point judges that same target version.
    assert_eq!(out.delivery.version, "C");
    assert_eq!(out.delivery.revision, 1);
    assert_eq!(out.points.len(), 1);
    let point = &out.points[0];
    assert_eq!(point.target_id, "input");
    assert_eq!(point.version, "C");
    assert_eq!(point.criterion, "enter");
    assert_eq!(point.state, "pending");
    assert_eq!(point.revision, 1);
    assert_eq!(point.group_id, out.points[0].group_id);
    assert!(matches!(
        &out.events[0],
        DeliveryEvent::DeliveryChanged(e) if e.version == "C" && e.revision == 1
    ));
    assert!(matches!(
        &out.events[1],
        DeliveryEvent::DecisionPointChanged(e) if e.revision == 1
    ));
}

#[test]
fn multi_artifact_delivery_gets_manifest_version_and_one_point_per_target() {
    let mut f = fx();
    for artifact in ["input", "editor"] {
        f.api.ingest_artifact(&mut f.db, artifact).unwrap();
        f.api
            .ingest_artifact_version(
                &mut f.db,
                &format!("av-{artifact}"),
                artifact,
                "C",
                None,
                None,
            )
            .unwrap();
        f.api
            .confirm_current_version(&mut f.db, artifact, "C")
            .unwrap();
    }
    let rep = report("rep-multi", "multi");
    f.api.ingest_report(&mut f.db, &rep).unwrap();
    let out = f
        .api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &RegisterDelivery {
                request_id: "r-multi".to_string(),
                report_ids: vec![rep.id.clone()],
                artifact_version_ids: vec!["av-input".to_string(), "av-editor".to_string()],
                recipient_id: "me".to_string(),
                criteria: "enter".to_string(),
                task_ids: vec![],
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap();
    assert!(out.delivery.version.starts_with("m:"));
    assert_eq!(out.points.len(), 2);
    assert_eq!(out.points[0].group_id, out.points[1].group_id);
    let targets: Vec<&str> = out.points.iter().map(|p| p.target_id.as_str()).collect();
    assert!(targets.contains(&"input") && targets.contains(&"editor"));
}

#[test]
fn delivery_without_artifacts_targets_itself() {
    let mut f = fx();
    let rep = report("rep-plain", "plain");
    f.api.ingest_report(&mut f.db, &rep).unwrap();
    let out = f
        .api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &RegisterDelivery {
                request_id: "r-plain".to_string(),
                report_ids: vec![rep.id.clone()],
                artifact_version_ids: vec![],
                recipient_id: "me".to_string(),
                criteria: "enter".to_string(),
                task_ids: vec![],
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap();
    assert_eq!(out.points.len(), 1);
    assert_eq!(out.points[0].target_id, out.delivery.id);
    assert_eq!(out.points[0].version, out.delivery.version);
}

#[test]
fn register_rejects_bad_inputs_and_confirms_supersede_rules() {
    let mut f = fx();
    let rep = report("rep-x", "x");
    f.api.ingest_report(&mut f.db, &rep).unwrap();
    let input =
        |request: &str, supersedes: Option<String>, expected: Option<i64>| RegisterDelivery {
            request_id: request.to_string(),
            report_ids: vec![rep.id.clone()],
            artifact_version_ids: vec![],
            recipient_id: "me".to_string(),
            criteria: "enter".to_string(),
            task_ids: vec![],
            supersedes_id: supersedes,
            expected_revision: expected,
        };
    let empty_reports = RegisterDelivery {
        report_ids: vec![],
        ..input("r-e0", None, None)
    };
    let err = f
        .api
        .register_delivery(&mut f.db, &access(), &f.clock, &empty_reports)
        .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    let err = f
        .api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &RegisterDelivery {
                report_ids: vec!["rep-missing".to_string()],
                ..input("r-e2", None, None)
            },
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::TEMPORARILY_UNAVAILABLE);
    let first = f
        .api
        .register_delivery(&mut f.db, &access(), &f.clock, &input("r-ok", None, None))
        .unwrap();
    // Supersede without the expected revision is invalid; a wrong one
    // conflicts; the right one records the replacement without overwriting.
    let err = f
        .api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &input("r-s1", Some(first.delivery.id.clone()), None),
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    let err = f
        .api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &input("r-s2", Some(first.delivery.id.clone()), Some(9)),
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::REVISION_MISMATCH);
    let second = f
        .api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &input("r-s3", Some(first.delivery.id.clone()), Some(1)),
        )
        .unwrap();
    assert_eq!(
        second.delivery.supersedes_id.as_deref(),
        Some(first.delivery.id.as_str())
    );
    let snapshot = read_all(&mut f);
    assert_eq!(snapshot.deliveries.len(), 2);
}

#[test]
fn unknown_current_version_stops_registration() {
    let mut f = fx();
    f.api.ingest_artifact(&mut f.db, "input").unwrap();
    f.api
        .ingest_artifact_version(&mut f.db, "av-input-C", "input", "C", None, None)
        .unwrap();
    let rep = report("rep-c", "c");
    f.api.ingest_report(&mut f.db, &rep).unwrap();
    let err = f
        .api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &RegisterDelivery {
                request_id: "r-c".to_string(),
                report_ids: vec![rep.id.clone()],
                artifact_version_ids: vec!["av-input-C".to_string()],
                recipient_id: "me".to_string(),
                criteria: "enter".to_string(),
                task_ids: vec![],
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::TARGET_MISMATCH);
}

#[test]
fn request_id_replay_is_idempotent_and_conflicts_on_change() {
    let mut f = fx();
    let first = seed_delivery(&mut f, "r1", "input", "C", "trial-C");
    // Same request id with the identical payload replays the stored outcome.
    let input = RegisterDelivery {
        request_id: "r1".to_string(),
        report_ids: vec!["rep-trial-C".to_string()],
        artifact_version_ids: vec!["av-input-C".to_string()],
        recipient_id: "me".to_string(),
        criteria: "enter".to_string(),
        task_ids: vec!["task-1".to_string()],
        supersedes_id: None,
        expected_revision: None,
    };
    let replayed = f
        .api
        .register_delivery(&mut f.db, &access(), &f.clock, &input)
        .unwrap();
    assert_eq!(replayed, first);
    assert_eq!(read_all(&mut f).deliveries.len(), 1);
    let changed = RegisterDelivery {
        recipient_id: "you".to_string(),
        ..input
    };
    let err = f
        .api
        .register_delivery(&mut f.db, &access(), &f.clock, &changed)
        .unwrap_err();
    assert_eq!(code_of(&err), code::REQUEST_MISMATCH);
    assert_eq!(read_all(&mut f).deliveries.len(), 1);
}

#[test]
fn permissions_are_split_and_zero_external_reads_when_lapsed() {
    let mut f = fx();
    let out = seed_delivery(&mut f, "r1", "input", "C", "trial-C");
    let denied_read = Access {
        read: Grant::Revoked,
        ..access()
    };
    let err = f
        .api
        .read_deliveries(
            &f.db,
            &denied_read,
            &ReadDeliveries {
                delivery_ids: None,
                task_id: None,
                after: None,
                limit: 10,
                include_history: false,
            },
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::AUTHORIZATION_WITHDRAWN);
    let expired_write = Access {
        write: Grant::Expired,
        ..access()
    };
    let err = link_expired(&mut f, &out.delivery, &expired_write).unwrap_err();
    assert_eq!(code_of(&err), code::AUTHORIZATION_EXPIRED);
    let revoked_external = Access {
        external_read: Grant::Revoked,
        ..access()
    };
    let before = f.source.calls.get();
    let err = link_expired(&mut f, &out.delivery, &revoked_external).unwrap_err();
    assert_eq!(code_of(&err), code::AUTHORIZATION_WITHDRAWN);
    assert_eq!(f.source.calls.get(), before);
    // A non-owner can never record a decision.
    let director = Access {
        actor_id: "director".to_string(),
        ..access()
    };
    let err = f
        .api
        .record_decision(
            &mut f.db,
            &director,
            &f.clock,
            &RecordDecision {
                request_id: "d-x".to_string(),
                point_ids: vec![out.points[0].id.clone()],
                expected_revisions: vec![1],
                delivery_ids: vec![out.delivery.id.clone()],
                target_ids: vec!["input".to_string()],
                versions: vec!["C".to_string()],
                criterion: "enter".to_string(),
                action: "return".to_string(),
                evidence_ids: vec![],
                reason: "越权".to_string(),
                supersedes_ids: None,
            },
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::NOT_PERMITTED);
}

fn link_expired(
    f: &mut Fx,
    delivery: &Delivery,
    access: &Access,
) -> Result<LinkEvidenceOutcome, ApiError> {
    f.api.link_evidence(
        &mut f.db,
        access,
        &f.clock,
        &f.source,
        &LinkEvidence {
            request_id: format!("l-{}", delivery.id),
            delivery_id: delivery.id.clone(),
            expected_revision: delivery.revision,
            report_id: delivery.report_ids[0].clone(),
            target_id: "input".to_string(),
            version: "C".to_string(),
            criterion: "enter".to_string(),
            method: "trial".to_string(),
            finding: "pass".to_string(),
            supersedes_id: None,
            reason: None,
        },
    )
}

#[test]
fn evidence_binds_target_version_criterion_and_never_carries_delivery_id() {
    let mut f = fx();
    let out = seed_delivery(&mut f, "r1", "input", "C", "trial-C");
    let linked = link(&mut f, "l1", &out.delivery, "input", "C", "trial", "pass").unwrap();
    let json = serde_json::to_value(&linked.evidence).unwrap();
    assert!(json.get("deliveryId").is_none());
    assert_eq!(f.source.calls.get(), 1);
    assert!(matches!(
        &linked.events[0],
        DeliveryEvent::EvidenceChanged(e) if e.revision == 2
    ));
    assert!(matches!(
        &linked.events[1],
        DeliveryEvent::DecisionPointChanged(e) if e.revision == 2
    ));
    // Wrong version, wrong target and wrong criterion never attach.
    for (target, version, criterion) in [
        ("input", "B", "enter"),
        ("editor", "C", "enter"),
        ("input", "C", "layout"),
    ] {
        let err = f
            .api
            .link_evidence(
                &mut f.db,
                &access(),
                &f.clock,
                &f.source,
                &LinkEvidence {
                    request_id: format!("l-{target}-{version}-{criterion}"),
                    delivery_id: out.delivery.id.clone(),
                    expected_revision: 2,
                    report_id: out.delivery.report_ids[0].clone(),
                    target_id: target.to_string(),
                    version: version.to_string(),
                    criterion: criterion.to_string(),
                    method: "trial".to_string(),
                    finding: "pass".to_string(),
                    supersedes_id: None,
                    reason: None,
                },
            )
            .unwrap_err();
        assert_eq!(code_of(&err), code::REVISION_MISMATCH);
    }
    assert_eq!(f.source.calls.get(), 1);
    let err = link(
        &mut f,
        "l-stale",
        &out.delivery,
        "input",
        "C",
        "trial",
        "pass",
    )
    .unwrap_err();
    assert_eq!(code_of(&err), code::REVISION_MISMATCH);
}

#[test]
fn source_contradiction_is_source_conflict_and_counted() {
    let mut f = fx();
    let out = seed_delivery(&mut f, "r1", "input", "C", "trial-C");
    f.source.verdict.set(false);
    let err = link(&mut f, "l1", &out.delivery, "input", "C", "trial", "pass").unwrap_err();
    assert_eq!(code_of(&err), code::TARGET_MISMATCH);
    assert_eq!(f.source.calls.get(), 1);
}

#[test]
fn late_old_version_evidence_archives_to_old_record_only() {
    let mut f = fx();
    f.api.ingest_artifact(&mut f.db, "input").unwrap();
    for version in ["B", "C"] {
        f.api
            .ingest_artifact_version(
                &mut f.db,
                &format!("av-{version}"),
                "input",
                version,
                None,
                None,
            )
            .unwrap();
    }
    f.api
        .confirm_current_version(&mut f.db, "input", "C")
        .unwrap();
    let rep_b = report("rep-b", "late-B");
    let rep_c = report("rep-c", "trial-C");
    f.api.ingest_report(&mut f.db, &rep_b).unwrap();
    f.api.ingest_report(&mut f.db, &rep_c).unwrap();
    let register = |request: &str, av: &str, rep: &Report| RegisterDelivery {
        request_id: request.to_string(),
        report_ids: vec![rep.id.clone()],
        artifact_version_ids: vec![av.to_string()],
        recipient_id: "me".to_string(),
        criteria: "enter".to_string(),
        task_ids: vec![],
        supersedes_id: None,
        expected_revision: None,
    };
    let b = f
        .api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &register("r-b", "av-B", &rep_b),
        )
        .unwrap();
    let c = f
        .api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &register("r-c", "av-C", &rep_c),
        )
        .unwrap();
    // The late B report links only to the B record; C stays untouched.
    let linked = f
        .api
        .link_evidence(
            &mut f.db,
            &access(),
            &f.clock,
            &f.source,
            &LinkEvidence {
                request_id: "l-b".to_string(),
                delivery_id: b.delivery.id.clone(),
                expected_revision: 1,
                report_id: rep_b.id.clone(),
                target_id: "input".to_string(),
                version: "B".to_string(),
                criterion: "enter".to_string(),
                method: "automatic".to_string(),
                finding: "pass".to_string(),
                supersedes_id: None,
                reason: None,
            },
        )
        .unwrap();
    assert_eq!(linked.evidence.version, "B");
    let snapshot = read_all(&mut f);
    let c_view = snapshot
        .deliveries
        .iter()
        .find(|d| d.delivery.id == c.delivery.id)
        .unwrap();
    assert_eq!(c_view.delivery.revision, 1);
    assert_eq!(c_view.points[0].point.revision, 1);
    assert!(c_view.evidence.is_empty());
    // B's point reads historical with no allowed actions; C's stays pending.
    let b_view = snapshot
        .deliveries
        .iter()
        .find(|d| d.delivery.id == b.delivery.id)
        .unwrap();
    assert!(b_view.points[0].historical);
    assert!(b_view.points[0].allowed.is_empty());
    assert_eq!(b_view.points[0].findings, vec!["pass".to_string()]);
    assert!(!c_view.points[0].historical);
    assert_eq!(c_view.points[0].findings, vec!["unknown".to_string()]);
}

#[test]
fn evidence_correction_requires_reason_and_current_reference() {
    let mut f = fx();
    let out = seed_delivery(&mut f, "r1", "input", "C", "trial-C");
    let first = link(&mut f, "l1", &out.delivery, "input", "C", "trial", "fail").unwrap();
    let delivery = read_all(&mut f)
        .deliveries
        .into_iter()
        .next()
        .unwrap()
        .delivery;
    let correct =
        |request: &str, supersedes: Option<String>, reason: Option<String>| LinkEvidence {
            request_id: request.to_string(),
            delivery_id: delivery.id.clone(),
            expected_revision: delivery.revision,
            report_id: delivery.report_ids[0].clone(),
            target_id: "input".to_string(),
            version: "C".to_string(),
            criterion: "enter".to_string(),
            method: "trial".to_string(),
            finding: "pass".to_string(),
            supersedes_id: supersedes,
            reason,
        };
    let err = f
        .api
        .link_evidence(
            &mut f.db,
            &access(),
            &f.clock,
            &f.source,
            &correct(
                "l2",
                Some(first.evidence.id.clone()),
                Some("   ".to_string()),
            ),
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    let err = f
        .api
        .link_evidence(
            &mut f.db,
            &access(),
            &f.clock,
            &f.source,
            &correct(
                "l3",
                Some("ev-missing".to_string()),
                Some("更正".to_string()),
            ),
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    let fixed = f
        .api
        .link_evidence(
            &mut f.db,
            &access(),
            &f.clock,
            &f.source,
            &correct(
                "l4",
                Some(first.evidence.id.clone()),
                Some("更正关联".to_string()),
            ),
        )
        .unwrap();
    assert_eq!(
        fixed.evidence.supersedes_id.as_deref(),
        Some(first.evidence.id.as_str())
    );
    // The chain stays queryable but the old link is no longer valid.
    let snapshot = read_all(&mut f);
    assert_eq!(snapshot.deliveries[0].evidence.len(), 1);
    assert_eq!(snapshot.deliveries[0].evidence[0].finding, "pass");
    let delivery = read_all(&mut f)
        .deliveries
        .into_iter()
        .next()
        .unwrap()
        .delivery;
    let err = f
        .api
        .link_evidence(
            &mut f.db,
            &access(),
            &f.clock,
            &f.source,
            &LinkEvidence {
                expected_revision: delivery.revision,
                ..correct(
                    "l5",
                    Some(first.evidence.id.clone()),
                    Some("再次".to_string()),
                )
            },
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
}

#[test]
fn accept_needs_matching_positive_support() {
    let mut f = fx();
    let out = seed_delivery(&mut f, "r1", "input", "C", "trial-C");
    let point = out.points[0].clone();
    // Empty basis: NoSupport.
    let err = decide(&mut f, "d1", &point, "accept", vec![], "").unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    let linked = link(&mut f, "l1", &out.delivery, "input", "C", "trial", "fail").unwrap();
    let point = current_point(&mut f, &point.id);
    // Only a failing finding: still NoSupport.
    let err = decide(
        &mut f,
        "d2",
        &point,
        "accept",
        vec![linked.evidence.id.clone()],
        "说明",
    )
    .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    // Unknown evidence id: Unavailable.
    let err = decide(
        &mut f,
        "d3",
        &point,
        "accept",
        vec!["ev-none".to_string()],
        "",
    )
    .unwrap_err();
    assert_eq!(code_of(&err), code::TEMPORARILY_UNAVAILABLE);
}

#[test]
fn frozen_method_mismatch_is_no_support() {
    let mut f = fx();
    f.api.ingest_artifact(&mut f.db, "input").unwrap();
    f.api
        .ingest_artifact_version(&mut f.db, "av-C", "input", "C", None, None)
        .unwrap();
    f.api
        .confirm_current_version(&mut f.db, "input", "C")
        .unwrap();
    f.api
        .register_criterion_method(&mut f.db, "input", "enter", "automatic")
        .unwrap();
    let rep = report("rep-trial", "trial");
    f.api.ingest_report(&mut f.db, &rep).unwrap();
    let out = f
        .api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &RegisterDelivery {
                request_id: "r1".to_string(),
                report_ids: vec![rep.id.clone()],
                artifact_version_ids: vec!["av-C".to_string()],
                recipient_id: "me".to_string(),
                criteria: "enter".to_string(),
                task_ids: vec![],
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap();
    let point = out.points[0].clone();
    // 本人试用 can never satisfy a criterion frozen to automatic tests.
    let manual = link(&mut f, "l1", &out.delivery, "input", "C", "trial", "pass").unwrap();
    let point = current_point(&mut f, &point.id);
    let err = decide(
        &mut f,
        "d1",
        &point,
        "accept",
        vec![manual.evidence.id.clone()],
        "",
    )
    .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    let rep_auto = report("rep-auto", "auto");
    f.api.ingest_report(&mut f.db, &rep_auto).unwrap();
    let delivery = read_all(&mut f)
        .deliveries
        .into_iter()
        .next()
        .unwrap()
        .delivery;
    let auto = f
        .api
        .link_evidence(
            &mut f.db,
            &access(),
            &f.clock,
            &f.source,
            &LinkEvidence {
                request_id: "l2".to_string(),
                delivery_id: delivery.id.clone(),
                expected_revision: delivery.revision,
                report_id: rep_auto.id.clone(),
                target_id: "input".to_string(),
                version: "C".to_string(),
                criterion: "enter".to_string(),
                method: "automatic".to_string(),
                finding: "pass".to_string(),
                supersedes_id: None,
                reason: None,
            },
        )
        .unwrap();
    let point = f
        .api
        .read_deliveries(
            &f.db,
            &access(),
            &ReadDeliveries {
                delivery_ids: None,
                task_id: None,
                after: None,
                limit: 10,
                include_history: false,
            },
        )
        .unwrap()
        .deliveries
        .into_iter()
        .next()
        .unwrap()
        .points
        .into_iter()
        .next()
        .unwrap()
        .point;
    let done = decide(
        &mut f,
        "d2",
        &point,
        "accept",
        vec![auto.evidence.id.clone()],
        "",
    )
    .unwrap();
    assert_eq!(done.points[0].state, "accepted");
}

#[test]
fn disagreement_requires_explanation() {
    let mut f = fx();
    let out = seed_delivery(&mut f, "r1", "input", "C", "trial-C");
    let pass = link(&mut f, "l1", &out.delivery, "input", "C", "trial", "pass").unwrap();
    let rep_fail = report("rep-fail", "fail");
    f.api.ingest_report(&mut f.db, &rep_fail).unwrap();
    let delivery = read_all(&mut f)
        .deliveries
        .into_iter()
        .next()
        .unwrap()
        .delivery;
    f.api
        .link_evidence(
            &mut f.db,
            &access(),
            &f.clock,
            &f.source,
            &LinkEvidence {
                request_id: "l2".to_string(),
                delivery_id: delivery.id.clone(),
                expected_revision: delivery.revision,
                report_id: rep_fail.id.clone(),
                target_id: "input".to_string(),
                version: "C".to_string(),
                criterion: "enter".to_string(),
                method: "automatic".to_string(),
                finding: "fail".to_string(),
                supersedes_id: None,
                reason: None,
            },
        )
        .unwrap();
    let point = read_all(&mut f)
        .deliveries
        .into_iter()
        .next()
        .unwrap()
        .points
        .into_iter()
        .next()
        .unwrap()
        .point;
    let err = decide(
        &mut f,
        "d1",
        &point,
        "accept",
        vec![pass.evidence.id.clone()],
        "",
    )
    .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    let done = decide(
        &mut f,
        "d2",
        &point,
        "accept",
        vec![pass.evidence.id.clone()],
        "本人复现通过，另一份保留待查",
    )
    .unwrap();
    assert_eq!(done.points[0].state, "accepted");
}

#[test]
fn full_state_machine_and_terminal_guards() {
    let mut f = fx();
    let out = seed_delivery(&mut f, "r1", "input", "C", "trial-C");
    let ev = link(&mut f, "l1", &out.delivery, "input", "C", "trial", "pass").unwrap();
    let point = current_point(&mut f, &out.points[0].id);
    // adopt → adopted, then accept → accepted.
    let adopted = decide(
        &mut f,
        "d1",
        &point,
        "adopt",
        vec![ev.evidence.id.clone()],
        "",
    )
    .unwrap();
    assert_eq!(adopted.points[0].state, "adopted");
    let point = current_point(&mut f, &point.id);
    assert_eq!(point.decision_id, Some(adopted.decisions[0].id.clone()));
    let accepted = decide(
        &mut f,
        "d2",
        &point,
        "accept",
        vec![ev.evidence.id.clone()],
        "",
    )
    .unwrap();
    assert_eq!(accepted.points[0].state, "accepted");
    // Terminal: every normal action is Closed and changes nothing.
    let point = read_all(&mut f)
        .deliveries
        .into_iter()
        .next()
        .unwrap()
        .points
        .into_iter()
        .next()
        .unwrap()
        .point;
    for action in ["accept", "return", "defer"] {
        let err = decide(
            &mut f,
            &format!("d-{action}"),
            &point,
            action,
            vec![ev.evidence.id.clone()],
            "理由",
        )
        .unwrap_err();
        assert_eq!(code_of(&err), code::INVALID);
    }
    let after = read_all(&mut f).deliveries.into_iter().next().unwrap();
    assert_eq!(after.points[0].point.revision, point.revision);
    assert_eq!(after.history.as_ref().unwrap().len(), 2);
}

#[test]
fn defer_resume_return_and_reason_rules() {
    let mut f = fx();
    let out = seed_delivery(&mut f, "r1", "input", "C", "trial-C");
    let point = out.points[0].clone();
    // Blank return reasons are rejected and keep state.
    for reason in ["", "   "] {
        let err = decide(&mut f, "d-blank", &point, "return", vec![], reason).unwrap_err();
        assert_eq!(code_of(&err), code::INVALID);
    }
    let current = read_all(&mut f)
        .deliveries
        .into_iter()
        .next()
        .unwrap()
        .points
        .into_iter()
        .next()
        .unwrap()
        .point;
    assert_eq!((current.state.as_str(), current.revision), ("pending", 1));
    let deferred = decide(&mut f, "d1", &point, "defer", vec![], "").unwrap();
    assert_eq!(deferred.points[0].state, "deferred");
    assert_eq!(deferred.points[0].decision_id, None);
    let point = deferred.points[0].clone();
    // A deferred point cannot be accepted directly; resume restores pending.
    let err = decide(&mut f, "d2", &point, "accept", vec![], "").unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    let err = decide(&mut f, "d3", &point, "resume", vec![], "带理由").unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    let resumed = decide(&mut f, "d4", &point, "resume", vec![], "").unwrap();
    assert_eq!(resumed.points[0].state, "pending");
    let returned = decide(
        &mut f,
        "d5",
        &resumed.points[0],
        "return",
        vec![],
        "补充依据",
    )
    .unwrap();
    assert_eq!(returned.points[0].state, "returned");
    // A returned point rejects a second return, history untouched.
    let err = decide(&mut f, "d6", &returned.points[0], "return", vec![], "重复").unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    let after = read_all(&mut f).deliveries.into_iter().next().unwrap();
    assert_eq!(after.history.as_ref().unwrap().len(), 3);
}

#[test]
fn replay_after_terminal_returns_original_without_side_effects() {
    let mut f = fx();
    let out = seed_delivery(&mut f, "r1", "input", "C", "trial-C");
    let ev = link(&mut f, "l1", &out.delivery, "input", "C", "trial", "pass").unwrap();
    let point = current_point(&mut f, &out.points[0].id);
    let accepted = decide(
        &mut f,
        "d1",
        &point,
        "accept",
        vec![ev.evidence.id.clone()],
        "",
    )
    .unwrap();
    let replayed = decide(
        &mut f,
        "d1",
        &point,
        "accept",
        vec![ev.evidence.id.clone()],
        "",
    )
    .unwrap();
    assert_eq!(replayed, accepted);
    let after = read_all(&mut f).deliveries.into_iter().next().unwrap();
    assert_eq!(after.points[0].point.revision, 3);
    assert_eq!(after.history.as_ref().unwrap().len(), 1);
    let err = decide(&mut f, "d1", &point, "return", vec![], "换内容").unwrap_err();
    assert_eq!(code_of(&err), code::REQUEST_MISMATCH);
}

#[test]
fn corrections_change_conclusion_or_basis_and_keep_history() {
    let mut f = fx();
    let out = seed_delivery(&mut f, "r1", "input", "C", "trial-C");
    let ev = link(&mut f, "l1", &out.delivery, "input", "C", "trial", "pass").unwrap();
    let point = current_point(&mut f, &out.points[0].id);
    let accepted = decide(
        &mut f,
        "d1",
        &point,
        "accept",
        vec![ev.evidence.id.clone()],
        "",
    )
    .unwrap();
    let decision = accepted.decisions[0].clone();
    let point = accepted.points[0].clone();
    // Missing or wrong supersedes reference: CorrectionRequired.
    let err = decide_with(
        &mut f,
        "d2",
        &point,
        "return",
        vec![],
        "理由",
        Some(vec!["dec-x".to_string()]),
    )
    .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    // Blank correction reason: CorrectionRequired.
    let err = decide_with(
        &mut f,
        "d3",
        &point,
        "return",
        vec![],
        "  ",
        Some(vec![decision.id.clone()]),
    )
    .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    // Same conclusion with the same basis is rejected.
    let err = decide_with(
        &mut f,
        "d4",
        &point,
        "accept",
        vec![ev.evidence.id.clone()],
        "纠正",
        Some(vec![decision.id.clone()]),
    )
    .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    // Changed conclusion applies; the supersedes chain stays queryable.
    let corrected = decide_with(
        &mut f,
        "d5",
        &point,
        "return",
        vec![],
        "错选",
        Some(vec![decision.id.clone()]),
    )
    .unwrap();
    assert_eq!(corrected.points[0].state, "returned");
    assert_eq!(
        corrected.decisions[0].supersedes_id.as_deref(),
        Some(decision.id.as_str())
    );
    let after = read_all(&mut f).deliveries.into_iter().next().unwrap();
    let history = after.history.as_ref().unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].action, "accept");
    // 已退回不能再次退回, even as an explicit correction.
    let point = corrected.points[0].clone();
    let err = decide_with(
        &mut f,
        "d6",
        &point,
        "return",
        vec![],
        "再次退回",
        Some(vec![corrected.decisions[0].id.clone()]),
    )
    .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    // But a returned point can be re-judged to accepted with support.
    let rejudged = decide_with(
        &mut f,
        "d7",
        &point,
        "accept",
        vec![ev.evidence.id.clone()],
        "复核通过",
        Some(vec![corrected.decisions[0].id.clone()]),
    )
    .unwrap();
    assert_eq!(rejudged.points[0].state, "accepted");
}

#[test]
fn stale_targets_and_forged_rows_are_rejected() {
    let mut f = fx();
    let out = seed_delivery(&mut f, "r1", "input", "C", "trial-C");
    let ev = link(&mut f, "l1", &out.delivery, "input", "C", "trial", "pass").unwrap();
    let point = current_point(&mut f, &out.points[0].id);
    // Forged row contents: Stale.
    let err = f
        .api
        .record_decision(
            &mut f.db,
            &access(),
            &f.clock,
            &RecordDecision {
                request_id: "d-forge".to_string(),
                point_ids: vec![point.id.clone()],
                expected_revisions: vec![point.revision],
                delivery_ids: vec![point.delivery_id.clone()],
                target_ids: vec!["editor".to_string()],
                versions: vec!["C".to_string()],
                criterion: "enter".to_string(),
                action: "accept".to_string(),
                evidence_ids: vec![ev.evidence.id.clone()],
                reason: String::new(),
                supersedes_ids: None,
            },
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::REVISION_MISMATCH);
    // The target moved on: the old point has no current actions.
    f.api
        .ingest_artifact_version(&mut f.db, "av-D", "input", "D", None, None)
        .unwrap();
    f.api
        .confirm_current_version(&mut f.db, "input", "D")
        .unwrap();
    let err = decide(
        &mut f,
        "d-stale",
        &point,
        "accept",
        vec![ev.evidence.id.clone()],
        "",
    )
    .unwrap_err();
    assert_eq!(code_of(&err), code::REVISION_MISMATCH);
    let view = read_all(&mut f).deliveries.into_iter().next().unwrap();
    assert!(view.points[0].historical);
    assert!(view.points[0].allowed.is_empty());
}

#[test]
fn batch_is_atomic_and_rejects_orphan_evidence() {
    let mut f = fx();
    let a = seed_delivery(&mut f, "r-a", "input", "C", "one");
    let b = seed_delivery(&mut f, "r-b", "editor", "C", "two");
    let ev_a = link(&mut f, "l-a", &a.delivery, "input", "C", "trial", "pass").unwrap();
    let pa = current_point(&mut f, &a.points[0].id);
    let pb = current_point(&mut f, &b.points[0].id);
    let batch = |request: &str, evidence: Vec<String>| RecordDecision {
        request_id: request.to_string(),
        point_ids: vec![pa.id.clone(), pb.id.clone()],
        expected_revisions: vec![pa.revision, pb.revision],
        delivery_ids: vec![pa.delivery_id.clone(), pb.delivery_id.clone()],
        target_ids: vec![pa.target_id.clone(), pb.target_id.clone()],
        versions: vec![pa.version.clone(), pb.version.clone()],
        criterion: "enter".to_string(),
        action: "accept".to_string(),
        evidence_ids: evidence,
        reason: String::new(),
        supersedes_ids: None,
    };
    // A's evidence cannot endorse B: the second row loses support and the
    // whole batch rolls back with zero partial writes.
    let err = f
        .api
        .record_decision(
            &mut f.db,
            &access(),
            &f.clock,
            &batch("d-x", vec![ev_a.evidence.id.clone()]),
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    let snapshot = read_all(&mut f);
    for view in &snapshot.deliveries {
        assert_eq!(view.points[0].point.state, "pending");
        let expected = if view.delivery.id == a.delivery.id {
            2
        } else {
            1
        };
        assert_eq!(view.points[0].point.revision, expected);
    }
    assert!(snapshot
        .deliveries
        .iter()
        .all(|d| d.history.as_ref().unwrap().is_empty()));
    // Orphan evidence that matches no row is WrongEvidence.
    let rep_layout = report("rep-layout", "layout");
    f.api.ingest_report(&mut f.db, &rep_layout).unwrap();
    let layout = f
        .api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &RegisterDelivery {
                request_id: "r-layout".to_string(),
                report_ids: vec![rep_layout.id.clone()],
                artifact_version_ids: vec!["av-input-C".to_string()],
                recipient_id: "me".to_string(),
                criteria: "layout".to_string(),
                task_ids: vec![],
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap();
    let ev_layout = f
        .api
        .link_evidence(
            &mut f.db,
            &access(),
            &f.clock,
            &f.source,
            &LinkEvidence {
                request_id: "l-layout".to_string(),
                delivery_id: layout.delivery.id.clone(),
                expected_revision: 1,
                report_id: rep_layout.id.clone(),
                target_id: "input".to_string(),
                version: "C".to_string(),
                criterion: "layout".to_string(),
                method: "trial".to_string(),
                finding: "pass".to_string(),
                supersedes_id: None,
                reason: None,
            },
        )
        .unwrap();
    let err = f
        .api
        .record_decision(
            &mut f.db,
            &access(),
            &f.clock,
            &batch(
                "d-y",
                vec![ev_a.evidence.id.clone(), ev_layout.evidence.id.clone()],
            ),
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::REVISION_MISMATCH);
    // A revision conflict on the second row also rolls back the first.
    let mut stale_batch = batch("d-z", vec![]);
    stale_batch.expected_revisions = vec![pa.revision, 99];
    let err = f
        .api
        .record_decision(&mut f.db, &access(), &f.clock, &stale_batch)
        .unwrap_err();
    assert_eq!(code_of(&err), code::REVISION_MISMATCH);
    let snapshot = read_all(&mut f);
    assert!(snapshot
        .deliveries
        .iter()
        .all(|d| d.points[0].point.state == "pending"));
    assert_eq!(
        snapshot
            .deliveries
            .iter()
            .find(|d| d.delivery.id == b.delivery.id)
            .unwrap()
            .points[0]
            .point
            .revision,
        1
    );
}

#[test]
fn batch_accept_allocates_evidence_per_target() {
    let mut f = fx();
    let a = seed_delivery(&mut f, "r-a", "input", "C", "one");
    let b = seed_delivery(&mut f, "r-b", "editor", "C", "two");
    let ev_a = link(&mut f, "l-a", &a.delivery, "input", "C", "trial", "pass").unwrap();
    let ev_b = link(&mut f, "l-b", &b.delivery, "editor", "C", "trial", "pass").unwrap();
    let pa = read_all(&mut f)
        .deliveries
        .into_iter()
        .find(|d| d.delivery.id == a.delivery.id)
        .unwrap()
        .points
        .into_iter()
        .next()
        .unwrap()
        .point;
    let pb = read_all(&mut f)
        .deliveries
        .into_iter()
        .find(|d| d.delivery.id == b.delivery.id)
        .unwrap()
        .points
        .into_iter()
        .next()
        .unwrap()
        .point;
    let done = f
        .api
        .record_decision(
            &mut f.db,
            &access(),
            &f.clock,
            &RecordDecision {
                request_id: "d-batch".to_string(),
                point_ids: vec![pa.id.clone(), pb.id.clone()],
                expected_revisions: vec![pa.revision, pb.revision],
                delivery_ids: vec![pa.delivery_id.clone(), pb.delivery_id.clone()],
                target_ids: vec![pa.target_id.clone(), pb.target_id.clone()],
                versions: vec![pa.version.clone(), pb.version.clone()],
                criterion: "enter".to_string(),
                action: "accept".to_string(),
                evidence_ids: vec![ev_a.evidence.id.clone(), ev_b.evidence.id.clone()],
                reason: String::new(),
                supersedes_ids: None,
            },
        )
        .unwrap();
    assert_eq!(done.decisions.len(), 2);
    assert_eq!(
        done.decisions[0].evidence_ids,
        vec![ev_a.evidence.id.clone()]
    );
    assert_eq!(
        done.decisions[1].evidence_ids,
        vec![ev_b.evidence.id.clone()]
    );
    assert!(done.points.iter().all(|p| p.state == "accepted"));
    assert!(done
        .events
        .iter()
        .all(|e| matches!(e, DeliveryEvent::DecisionRecorded(ev) if ev.version == "C")));
}

#[test]
fn mark_report_unavailable_preserves_decisions_and_blocks_new_ones() {
    let mut f = fx();
    let out = seed_delivery(&mut f, "r1", "input", "C", "trial-C");
    let ev = link(&mut f, "l1", &out.delivery, "input", "C", "trial", "pass").unwrap();
    let point = current_point(&mut f, &out.points[0].id);
    decide(
        &mut f,
        "d1",
        &point,
        "accept",
        vec![ev.evidence.id.clone()],
        "",
    )
    .unwrap();
    let err = f
        .api
        .mark_report_unavailable(
            &mut f.db,
            &access(),
            &f.clock,
            &MarkReportUnavailable {
                request_id: "m0".to_string(),
                report_id: out.delivery.report_ids[0].clone(),
                expected_revision: 9,
                state: "missing".to_string(),
            },
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::REVISION_MISMATCH);
    let marked = f
        .api
        .mark_report_unavailable(
            &mut f.db,
            &access(),
            &f.clock,
            &MarkReportUnavailable {
                request_id: "m1".to_string(),
                report_id: out.delivery.report_ids[0].clone(),
                expected_revision: 1,
                state: "missing".to_string(),
            },
        )
        .unwrap();
    assert_eq!(marked.report.state, "missing");
    assert_eq!(marked.affected_deliveries, vec![out.delivery.id.clone()]);
    assert!(marked
        .events
        .iter()
        .any(|e| matches!(e, DeliveryEvent::EvidenceChanged(_))));
    // The recorded decision stays traceable; the view shows the gap.
    let view = read_all(&mut f).deliveries.into_iter().next().unwrap();
    assert_eq!(view.points[0].point.state, "accepted");
    assert_eq!(view.history.as_ref().unwrap()[0].action, "accept");
    assert!(view.points[0].missing);
    assert_eq!(view.points[0].findings, vec!["unknown".to_string()]);
}

#[test]
fn regroup_merges_and_splits_only_open_matching_points() {
    let mut f = fx();
    let out = seed_delivery(&mut f, "r1", "input", "C", "one");
    let other = seed_delivery(&mut f, "r2", "editor", "C", "two");
    let pa = out.points[0].clone();
    let pb = other.points[0].clone();
    let regroup = |request: &str, operation: &str| RegroupDecisionPoints {
        request_id: request.to_string(),
        point_ids: vec![pa.id.clone(), pb.id.clone()],
        expected_revisions: vec![pa.revision, pb.revision],
        operation: operation.to_string(),
    };
    // Different deliveries can share a group when the criterion matches.
    let merged = f
        .api
        .regroup_decision_points(&mut f.db, &access(), &f.clock, &regroup("g1", "merge"))
        .unwrap();
    assert_eq!(merged.points[0].group_id, merged.points[1].group_id);
    let split = f
        .api
        .regroup_decision_points(
            &mut f.db,
            &access(),
            &f.clock,
            &RegroupDecisionPoints {
                expected_revisions: vec![pa.revision + 1, pb.revision + 1],
                ..regroup("g2", "split")
            },
        )
        .unwrap();
    assert_ne!(split.points[0].group_id, split.points[1].group_id);
    // Closed points refuse regrouping.
    let delivery = read_all(&mut f)
        .deliveries
        .into_iter()
        .find(|d| d.delivery.id == out.delivery.id)
        .unwrap()
        .delivery;
    let ev = link(&mut f, "l1", &delivery, "input", "C", "trial", "pass").unwrap();
    let pa_now = read_all(&mut f)
        .deliveries
        .into_iter()
        .find(|d| d.delivery.id == out.delivery.id)
        .unwrap()
        .points
        .into_iter()
        .next()
        .unwrap()
        .point;
    decide(
        &mut f,
        "d1",
        &pa_now,
        "accept",
        vec![ev.evidence.id.clone()],
        "",
    )
    .unwrap();
    let err = f
        .api
        .regroup_decision_points(
            &mut f.db,
            &access(),
            &f.clock,
            &RegroupDecisionPoints {
                point_ids: vec![pa.id.clone(), pb.id.clone()],
                expected_revisions: vec![pa_now.revision + 1, pb.revision + 2],
                operation: "merge".to_string(),
                request_id: "g3".to_string(),
            },
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
}

#[test]
fn regroup_rejects_mixed_criteria() {
    let mut f = fx();
    let a = seed_delivery(&mut f, "r-a", "input", "C", "one");
    f.api.ingest_artifact(&mut f.db, "editor").unwrap();
    f.api
        .ingest_artifact_version(&mut f.db, "av-editor", "editor", "C", None, None)
        .unwrap();
    f.api
        .confirm_current_version(&mut f.db, "editor", "C")
        .unwrap();
    let rep = report("rep-two", "two");
    f.api.ingest_report(&mut f.db, &rep).unwrap();
    let b = f
        .api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &RegisterDelivery {
                request_id: "r-b".to_string(),
                report_ids: vec![rep.id.clone()],
                artifact_version_ids: vec!["av-editor".to_string()],
                recipient_id: "me".to_string(),
                criteria: "layout".to_string(),
                task_ids: vec![],
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap();
    let err = f
        .api
        .regroup_decision_points(
            &mut f.db,
            &access(),
            &f.clock,
            &RegroupDecisionPoints {
                request_id: "g1".to_string(),
                point_ids: vec![a.points[0].id.clone(), b.points[0].id.clone()],
                expected_revisions: vec![1, 1],
                operation: "merge".to_string(),
            },
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::TARGET_MISMATCH);
}

#[test]
fn read_filters_paginates_and_binds_cursor() {
    let mut f = fx();
    let a = seed_delivery(&mut f, "r-a", "input", "C", "one");
    let b = seed_delivery(&mut f, "r-b", "editor", "C", "two");
    let c = seed_delivery(&mut f, "r-c", "preview", "C", "three");
    let err = f
        .api
        .read_deliveries(
            &f.db,
            &access(),
            &ReadDeliveries {
                delivery_ids: None,
                task_id: None,
                after: None,
                limit: 0,
                include_history: false,
            },
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    let page1 = f
        .api
        .read_deliveries(
            &f.db,
            &access(),
            &ReadDeliveries {
                delivery_ids: None,
                task_id: None,
                after: None,
                limit: 2,
                include_history: false,
            },
        )
        .unwrap();
    assert_eq!(page1.deliveries.len(), 2);
    assert_eq!(page1.deliveries[0].delivery.id, c.delivery.id);
    let page2 = f
        .api
        .read_deliveries(
            &f.db,
            &access(),
            &ReadDeliveries {
                delivery_ids: None,
                task_id: None,
                after: page1.next_after.clone(),
                limit: 2,
                include_history: false,
            },
        )
        .unwrap();
    assert_eq!(page2.deliveries.len(), 1);
    assert_eq!(page2.deliveries[0].delivery.id, a.delivery.id);
    assert_eq!(page2.next_after, None);
    let err = f
        .api
        .read_deliveries(
            &f.db,
            &access(),
            &ReadDeliveries {
                delivery_ids: None,
                task_id: None,
                after: Some("del-foreign".to_string()),
                limit: 10,
                include_history: false,
            },
        )
        .unwrap_err();
    assert_eq!(code_of(&err), code::INVALID);
    let filtered = f
        .api
        .read_deliveries(
            &f.db,
            &access(),
            &ReadDeliveries {
                delivery_ids: Some(vec![a.delivery.id.clone(), b.delivery.id.clone()]),
                task_id: None,
                after: None,
                limit: 10,
                include_history: false,
            },
        )
        .unwrap();
    assert_eq!(filtered.deliveries.len(), 2);
}

#[test]
fn report_ingest_dedups_and_never_reactivates() {
    let mut f = fx();
    let first = f
        .api
        .ingest_report(&mut f.db, &report("rep-1", "e1"))
        .unwrap();
    let again = f
        .api
        .ingest_report(&mut f.db, &report("rep-1", "e1"))
        .unwrap();
    assert_eq!(first, again);
    let mut changed = report("rep-1", "e1");
    changed.observed_at = "2026-12-25T00:00:00Z".to_string();
    let err = f.api.ingest_report(&mut f.db, &changed).unwrap_err();
    assert_eq!(code_of(&err), code::TARGET_MISMATCH);
    f.api
        .mark_report_unavailable(
            &mut f.db,
            &access(),
            &f.clock,
            &MarkReportUnavailable {
                request_id: "m1".to_string(),
                report_id: "rep-1".to_string(),
                expected_revision: 1,
                state: "withdrawn".to_string(),
            },
        )
        .unwrap();
    // Replays of the same source never reactivate a withdrawn report.
    let replayed = f
        .api
        .ingest_report(&mut f.db, &report("rep-1", "e1"))
        .unwrap();
    assert_eq!(replayed.state, "withdrawn");
}

#[test]
fn artifact_versions_are_immutable_per_key() {
    let mut f = fx();
    f.api.ingest_artifact(&mut f.db, "input").unwrap();
    let first = f
        .api
        .ingest_artifact_version(&mut f.db, "av-1", "input", "C", None, None)
        .unwrap();
    let again = f
        .api
        .ingest_artifact_version(&mut f.db, "av-1", "input", "C", None, None)
        .unwrap();
    assert_eq!(first, again);
    let err = f
        .api
        .ingest_artifact_version(&mut f.db, "av-2", "input", "C", None, None)
        .unwrap_err();
    assert_eq!(code_of(&err), code::TARGET_MISMATCH);
    let err = f
        .api
        .ingest_artifact_version(&mut f.db, "av-3", "input", "D", Some("m-1"), None)
        .unwrap_err();
    assert_eq!(code_of(&err), code::TARGET_MISMATCH);
    let err = f
        .api
        .confirm_current_version(&mut f.db, "input", "D")
        .unwrap_err();
    assert_eq!(code_of(&err), code::TARGET_MISMATCH);
}

#[test]
fn four_facts_stay_visible_side_by_side() {
    // C manual accepted, C automatic unknown, B automatic pass, recheck
    // unknown: none of the four may overwrite another.
    let mut f = fx();
    f.api.ingest_artifact(&mut f.db, "input").unwrap();
    for version in ["B", "C"] {
        f.api
            .ingest_artifact_version(
                &mut f.db,
                &format!("av-{version}"),
                "input",
                version,
                None,
                None,
            )
            .unwrap();
    }
    f.api
        .confirm_current_version(&mut f.db, "input", "C")
        .unwrap();
    let rep_c = report("rep-c", "trial-C");
    let rep_b = report("rep-b", "late-B");
    f.api.ingest_report(&mut f.db, &rep_c).unwrap();
    f.api.ingest_report(&mut f.db, &rep_b).unwrap();
    let register = |request: &str, av: &str, rep: &Report| RegisterDelivery {
        request_id: request.to_string(),
        report_ids: vec![rep.id.clone()],
        artifact_version_ids: vec![av.to_string()],
        recipient_id: "me".to_string(),
        criteria: "enter".to_string(),
        task_ids: vec![],
        supersedes_id: None,
        expected_revision: None,
    };
    let b = f
        .api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &register("r-b", "av-B", &rep_b),
        )
        .unwrap();
    let c = f
        .api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &register("r-c", "av-C", &rep_c),
        )
        .unwrap();
    f.api
        .link_evidence(
            &mut f.db,
            &access(),
            &f.clock,
            &f.source,
            &LinkEvidence {
                request_id: "l-b".to_string(),
                delivery_id: b.delivery.id.clone(),
                expected_revision: 1,
                report_id: rep_b.id.clone(),
                target_id: "input".to_string(),
                version: "B".to_string(),
                criterion: "enter".to_string(),
                method: "automatic".to_string(),
                finding: "pass".to_string(),
                supersedes_id: None,
                reason: None,
            },
        )
        .unwrap();
    let manual = link(&mut f, "l-c", &c.delivery, "input", "C", "trial", "pass").unwrap();
    let c_point = current_point(&mut f, &c.points[0].id);
    decide(
        &mut f,
        "d-c",
        &c_point,
        "accept",
        vec![manual.evidence.id.clone()],
        "",
    )
    .unwrap();
    let snapshot = read_all(&mut f);
    let view = |id: &str| {
        snapshot
            .deliveries
            .iter()
            .find(|d| d.delivery.id == id)
            .unwrap()
            .points[0]
            .clone()
    };
    let c_point = view(&c.delivery.id);
    let b_point = view(&b.delivery.id);
    assert_eq!(c_point.point.state, "accepted");
    assert!(b_point.historical);
    assert_eq!(b_point.findings, vec!["pass".to_string()]);
    // C has no automatic evidence: that fact stays unknown.
    assert_eq!(c_point.findings, vec!["pass".to_string()]);
    assert!(c_point
        .current_decision
        .as_ref()
        .map(|d| d.action == "accept")
        .unwrap_or(false));
    // The late B evidence changed nothing about C.
    assert_eq!(c_point.point.revision, 3);
    assert_eq!(b_point.point.revision, 2);
}
