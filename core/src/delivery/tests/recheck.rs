use super::{
    access, count_rows, current_point, decide, fx, link, read_all, report, seed_delivery, Access,
    Fx, Grant, MarkReportUnavailable, RegisterDelivery, RegisterDeliveryOutcome,
};
use crate::delivery::{PeerReview, ReviewChecklist, ReviewInput, ReviewKey, ReviewState, Verdict};
use handoff::api::code;
use handoff::api::delivery::Delivery;
use std::collections::BTreeMap;

fn register(f: &mut Fx, id: &str, tasks: &[&str], version: &str) -> RegisterDeliveryOutcome {
    register_replacing(f, id, tasks, version, None)
}

fn register_replacing(
    f: &mut Fx,
    id: &str,
    tasks: &[&str],
    version: &str,
    prior: Option<&Delivery>,
) -> RegisterDeliveryOutcome {
    f.api.ingest_report(&mut f.db, &report(id, id)).unwrap();
    f.api
        .register_delivery(
            &mut f.db,
            &access(),
            &f.clock,
            &RegisterDelivery {
                request_id: id.into(),
                report_ids: vec![id.into()],
                artifact_version_ids: vec![format!("av-input-{version}")],
                recipient_id: "me".into(),
                criteria: "enter".into(),
                task_ids: tasks.iter().map(|t| t.to_string()).collect(),
                supersedes_id: prior.map(|d| d.id.clone()),
                expected_revision: prior.map(|d| d.revision),
            },
        )
        .unwrap()
}

fn pair(f: &mut Fx, tasks: &[&str]) -> (RegisterDeliveryOutcome, Vec<String>) {
    f.api.ingest_artifact(&mut f.db, "input").unwrap();
    advance(f, "input", "C");
    let source = register(f, "source", &["A", "B"], "C");
    let ev = link(f, "link", &source.delivery, "input", "C", "ci", "pass").unwrap();
    (register(f, "target", tasks, "C"), vec![ev.evidence.id])
}

fn replace_source(f: &mut Fx) -> RegisterDeliveryOutcome {
    let source = read_all(f)
        .deliveries
        .into_iter()
        .find(|row| row.delivery.report_ids == ["source"])
        .unwrap();
    register_replacing(f, "corrected", &["A", "B"], "C", Some(&source.delivery))
}

fn input<'a>(
    target: &'a RegisterDeliveryOutcome,
    evidence_ids: &'a [String],
    reviewer: &'a Access,
) -> ReviewInput<'a> {
    ReviewInput {
        delivery: &target.delivery,
        task_revisions: None,
        point: &target.points[0],
        evidence_ids,
        author_id: "author",
        reviewer: Some(reviewer),
        reviewed: None,
    }
}

fn check(f: &Fx, input: ReviewInput<'_>) -> ReviewChecklist {
    let before = (f.db.total_changes(), f.source.calls.get());
    let result = f.api.review_checklist(&f.db, &access(), &[input]).unwrap();
    assert_eq!((f.db.total_changes(), f.source.calls.get()), before);
    result
}

fn one(list: &ReviewChecklist) -> (&ReviewKey, ReviewState) {
    let mut items = list.items();
    let item = items.next().unwrap();
    assert!(items.next().is_none());
    item
}

#[test]
fn two_deliveries_reuse_only_complete_sets_and_only_a_verified_peer_can_pass_review() {
    for (tasks, matches) in [(["B", "A"], true), (["B", "C"], false), (["D", "E"], false)] {
        let mut f = fx();
        let (target, ids) = pair(&mut f, &tasks);
        let peer = Access::owner("peer");
        let request = input(&target, &ids, &peer);
        let first = check(&f, request);
        let (key, state) = one(&first);
        if !matches {
            assert_eq!(state, ReviewState::NeedsEvidence);
            assert!(key.evidence_ids.is_empty());
            assert_eq!(first.gaps().next().unwrap().1.code, code::REVISION_MISMATCH);
            assert_eq!(count_rows(&f, "dapi_decisions"), 0);
            continue;
        }
        assert_eq!(state, ReviewState::NeedsReview);
        assert_eq!(key.evidence_ids.iter().collect::<Vec<_>>(), [&ids[0]]);
        let pass = PeerReview {
            key,
            actor_id: "peer",
            verdict: Verdict::Pass,
        };
        let reviewed = ReviewInput {
            reviewed: Some(pass),
            ..request
        };
        assert_eq!(one(&check(&f, reviewed)).1, ReviewState::AwaitingOwner);
        let author = Access::owner("author");
        let self_review = ReviewInput {
            reviewer: Some(&author),
            ..reviewed
        };
        assert_eq!(one(&check(&f, self_review)).1, ReviewState::NeedsReviewer);
        let impersonation = ReviewInput {
            reviewed: Some(PeerReview {
                actor_id: "author",
                ..pass
            }),
            ..request
        };
        assert_eq!(one(&check(&f, impersonation)).1, ReviewState::NeedsReview);
        let rework = ReviewInput {
            reviewed: Some(PeerReview {
                verdict: Verdict::ChangesRequested,
                ..pass
            }),
            ..request
        };
        assert_eq!(one(&check(&f, rework)).1, ReviewState::ChangesRequested);
        assert_eq!(count_rows(&f, "dapi_decisions"), 0);
    }
}

#[test]
fn same_version_source_replacement_blocks_new_decisions_without_writes() {
    let mut f = fx();
    let (target, ids) = pair(&mut f, &["B", "A"]);
    let peer = Access::owner("peer");
    let request = input(&target, &ids, &peer);
    assert_eq!(one(&check(&f, request)).1, ReviewState::NeedsReview);
    replace_source(&mut f);
    let before = f.db.total_changes();
    let list = check(&f, request);
    assert_eq!(one(&list).1, ReviewState::NeedsEvidence);
    let gap = list.gaps().next().unwrap().1;
    for action in ["accept", "adopt"] {
        let err = decide(&mut f, action, request.point, action, ids.clone(), "").unwrap_err();
        assert_eq!(err.code, gap.code);
    }
    assert_eq!(count_rows(&f, "dapi_decisions"), 0);
    assert_eq!(f.db.total_changes(), before);
}

#[test]
fn same_version_source_replacement_keeps_the_decision_only_as_history() {
    let mut f = fx();
    let (target, ids) = pair(&mut f, &["B", "A"]);
    let point = &target.points[0];
    let signed = decide(&mut f, "prior", point, "accept", ids.clone(), "").unwrap();
    let current = |f: &Fx| {
        let tx = f.db.unchecked_transaction().unwrap();
        let decision = f
            .api
            .evidence_decision_by_id(&tx, &signed.decisions[0].id)
            .unwrap()
            .unwrap();
        let (count, rows) = f
            .api
            .evidence_points_for_criterion(&tx, &target.delivery.id, "enter")
            .unwrap();
        assert_eq!((count, rows.len()), (1, 1));
        assert_eq!(rows[0].decision_id, decision.decision_id);
        assert_eq!(rows[0].is_current, decision.is_current);
        decision.is_current
    };
    assert!(current(&f));
    replace_source(&mut f);
    let before = f.db.total_changes();
    assert!(!current(&f));
    let replay = decide(&mut f, "prior", point, "accept", ids.clone(), "").unwrap();
    assert_eq!(replay, signed);
    let snapshot = read_all(&mut f);
    let original = snapshot
        .deliveries
        .iter()
        .find(|row| row.delivery.id == target.delivery.id)
        .unwrap();
    assert_eq!(original.history.as_ref().unwrap(), &signed.decisions);
    assert!(snapshot
        .deliveries
        .iter()
        .any(|row| row.points[0].superseded && row.evidence.iter().any(|e| e.id == ids[0])));
    assert_eq!(f.db.total_changes(), before);
}

#[test]
fn same_version_source_replacement_allows_fresh_evidence_only_for_the_complete_set() {
    let mut f = fx();
    let (target, mut mixed) = pair(&mut f, &["B", "A"]);
    let source = replace_source(&mut f).delivery;
    let ev = link(&mut f, "fresh", &source, "input", "C", "ci", "pass").unwrap();
    let fresh = vec![ev.evidence.id];
    let partial = register(&mut f, "partial", &["B", "C"], "C");
    let wrong = &partial.points[0];
    let point = &target.points[0];
    let before = f.db.total_changes();
    let err = decide(&mut f, "overlap", wrong, "accept", fresh.clone(), "").unwrap_err();
    assert_eq!(err.code, code::REVISION_MISMATCH);
    mixed.extend_from_slice(&fresh);
    for request in ["old-first", "new-first"] {
        assert!(decide(&mut f, request, point, "accept", mixed.clone(), "").is_err());
        mixed.reverse();
    }
    assert_eq!(f.db.total_changes(), before);
    let ok = decide(&mut f, "valid", point, "accept", fresh.clone(), "").unwrap();
    assert_eq!(ok.decisions[0].evidence_ids, fresh);
}

#[test]
fn new_sha_needs_fresh_evidence_and_review_and_keeps_old_basis_readable() {
    let mut f = fx();
    let (target, ids) = pair(&mut f, &["B", "A"]);
    let peer = Access::owner("peer");
    let before = BTreeMap::from([("A".to_string(), 1), ("B".to_string(), 1)]);
    let after = BTreeMap::from([("A".to_string(), 1), ("B".to_string(), 2)]);
    let request = ReviewInput {
        task_revisions: Some(&before),
        ..input(&target, &ids, &peer)
    };
    let first = check(&f, request);
    let old = PeerReview {
        key: one(&first).0,
        actor_id: "peer",
        verdict: Verdict::Pass,
    };
    advance(&mut f, "input", "D");
    let stale = check(
        &f,
        ReviewInput {
            reviewed: Some(old),
            ..request
        },
    );
    assert_eq!(stale.items().count(), 0);
    assert_eq!(stale.gaps().next().unwrap().1.code, code::REVISION_MISMATCH);
    let mut new = register(&mut f, "new", &["A", "B"], "D");
    assert_eq!(
        one(&check(&f, input(&new, &ids, &peer))).1,
        ReviewState::NeedsEvidence
    );
    let basis = link(&mut f, "fresh", &new.delivery, "input", "D", "ci", "pass").unwrap();
    let snapshot = read_all(&mut f);
    new.delivery = snapshot.deliveries[0].delivery.clone();
    new.points[0] = snapshot.deliveries[0].points[0].point.clone();
    let fresh = [basis.evidence.id];
    let updated = ReviewInput {
        reviewed: Some(old),
        task_revisions: Some(&after),
        ..input(&new, &fresh, &peer)
    };
    let pending = check(&f, updated);
    assert_eq!(one(&pending).1, ReviewState::NeedsReview);
    assert_eq!(pending.recheck_tasks().collect::<Vec<_>>(), ["B"]);
    assert_eq!(one(&pending).0.task_ids.len(), 2);
    let missing = BTreeMap::from([("B".into(), 2)]);
    let partial = check(
        &f,
        ReviewInput {
            task_revisions: Some(&missing),
            ..updated
        },
    );
    assert_eq!(partial.items().count(), 0);
    assert_eq!(
        partial.gaps().next().unwrap().1.code,
        code::REVISION_MISMATCH
    );
    let actual = PeerReview {
        key: one(&pending).0,
        ..old
    };
    let changed = BTreeMap::from([("A".into(), 2), ("B".into(), 2)]);
    let same_sha = check(
        &f,
        ReviewInput {
            task_revisions: Some(&changed),
            reviewed: Some(actual),
            ..updated
        },
    );
    assert_eq!(one(&same_sha).1, ReviewState::NeedsReview);
    assert_eq!(same_sha.recheck_tasks().collect::<Vec<_>>(), ["A"]);
    assert_eq!(
        one(&check(
            &f,
            ReviewInput {
                reviewed: Some(actual),
                ..updated
            }
        ))
        .1,
        ReviewState::AwaitingOwner
    );
    assert!(snapshot
        .deliveries
        .iter()
        .any(|d| d.points[0].historical && d.evidence.iter().any(|e| e.id == ids[0])));
    assert_eq!(count_rows(&f, "dapi_decisions"), 0);
}

#[test]
fn revoked_access_wrong_method_and_withdrawn_cross_report_never_reuse() {
    let mut f = fx();
    let (target, ids) = pair(&mut f, &["A", "B"]);
    let mut peer = Access::owner("peer");
    peer.read = Grant::Expired;
    assert_eq!(
        one(&check(&f, input(&target, &ids, &peer))).1,
        ReviewState::NeedsReviewer
    );
    peer.read = Grant::Live;
    let request = input(&target, &ids, &peer);
    let mut caller = access();
    caller.read = Grant::Revoked;
    assert_eq!(
        f.api
            .review_checklist(&f.db, &caller, &[request])
            .unwrap_err()
            .code,
        code::AUTHORIZATION_WITHDRAWN
    );
    caller.read = Grant::Live;
    caller.external_read = Grant::Expired;
    let expired = f.api.review_checklist(&f.db, &caller, &[request]).unwrap();
    assert_eq!(expired.items().count(), 0);
    assert_eq!(
        expired.gaps().next().unwrap().1.code,
        code::AUTHORIZATION_EXPIRED
    );
    f.api
        .register_criterion_method(&mut f.db, "input", "enter", "trial")
        .unwrap();
    let trial = register(&mut f, "trial", &["A", "B"], "C");
    assert_eq!(
        one(&check(&f, input(&trial, &ids, &peer))).1,
        ReviewState::NeedsEvidence
    );
    let accepted = decide(&mut f, "manual", request.point, "accept", ids.clone(), "").unwrap();
    let id = &accepted.decisions[0].id;
    let current = |f: &Fx| {
        f.api
            .evidence_decision_by_id(&f.db, id)
            .unwrap()
            .unwrap()
            .is_current
    };
    assert!(current(&f));
    f.api
        .mark_report_unavailable(
            &mut f.db,
            &access(),
            &f.clock,
            &MarkReportUnavailable {
                request_id: "withdraw".into(),
                report_id: "source".into(),
                expected_revision: 1,
                state: "withdrawn".into(),
            },
        )
        .unwrap();
    assert!(!current(&f));
    let stale = check(
        &f,
        ReviewInput {
            point: &accepted.points[0],
            ..request
        },
    );
    assert_eq!(stale.items().count(), 0);
    assert_eq!(
        stale.gaps().next().unwrap().1.code,
        code::TEMPORARILY_UNAVAILABLE
    );
    assert_eq!(count_rows(&f, "dapi_decisions"), 1);
}

fn advance(f: &mut Fx, target: &str, version: &str) {
    f.api
        .ingest_artifact_version(
            &mut f.db,
            &format!("av-{target}-{version}"),
            target,
            version,
            None,
            None,
        )
        .unwrap();
    f.api
        .confirm_current_version(&mut f.db, target, version)
        .unwrap();
}

#[test]
fn deferred_suppresses_invitations_and_manual_return_never_records_a_second_decision() {
    let mut f = fx();
    let (target, ids) = pair(&mut f, &["B", "A"]);
    let peer = Access::owner("peer");
    let request = input(&target, &ids, &peer);
    let before = check(&f, request);
    let reviewed = Some(PeerReview {
        key: one(&before).0,
        actor_id: "peer",
        verdict: Verdict::Pass,
    });
    let deferred = decide(&mut f, "hold", request.point, "defer", vec![], "").unwrap();
    let paused = check(
        &f,
        ReviewInput {
            point: &deferred.points[0],
            reviewed,
            ..request
        },
    );
    assert_eq!(paused.items().count(), 0);
    assert_eq!(paused.gaps().count(), 0);
    let stale = check(
        &f,
        ReviewInput {
            reviewed,
            ..request
        },
    );
    assert_eq!(stale.items().count(), 0);
    assert_eq!(stale.gaps().next().unwrap().1.code, code::REVISION_MISMATCH);
    let returned = decide(
        &mut f,
        "back",
        &deferred.points[0],
        "return",
        vec![],
        "wrong result",
    )
    .unwrap();
    let after = ReviewInput {
        point: &returned.points[0],
        reviewed,
        ..request
    };
    for _ in 0..2 {
        assert_eq!(one(&check(&f, after)).1, ReviewState::ChangesRequested);
    }
    assert_eq!(count_rows(&f, "dapi_decisions"), 2);
    assert_eq!(current_point(&mut f, &request.point.id), returned.points[0]);
}

#[test]
fn old_acceptance_is_history_even_before_a_replacement_delivery_exists() {
    let mut f = fx();
    let d = seed_delivery(&mut f, "d", "input", "C", "report");
    let ev = link(&mut f, "basis", &d.delivery, "input", "C", "ci", "pass").unwrap();
    let p = current_point(&mut f, &d.points[0].id);
    let signed = decide(&mut f, "owner", &p, "accept", vec![ev.evidence.id], "").unwrap();
    let current = |f: &Fx| {
        let tx = f.db.unchecked_transaction().unwrap();
        let (count, rows) = f
            .api
            .evidence_points_for_criterion(&tx, &d.delivery.id, "enter")
            .unwrap();
        assert_eq!(count, 1);
        rows[0].is_current
    };
    assert!(current(&f));
    advance(&mut f, "input", "D");
    let before = f.db.total_changes();
    assert!(
        !current(&f),
        "C is still eligible for completion after D became current"
    );
    let old = &read_all(&mut f).deliveries[0];
    assert!(old.points[0].historical);
    assert_eq!(old.history.as_ref().unwrap(), &signed.decisions);
    assert_eq!(f.db.total_changes(), before);
}
