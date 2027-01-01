#[path = "wave_b5/fixture.rs"]
mod fixture;
use fixture::*;
use handoff::api::code;
use records::{
    delivery::*,
    project::{Failure, PHASE_COMPLETED, PHASE_REVIEW},
};

#[test]
fn wave_b5_reject() {
    let case = Case::new("reject");
    let mut core = case.open();
    let user = &case.user;
    let a = case.task(&core, "a");
    let b = case.task(&core, "b");
    let c = case.task(&core, "c");
    let active = core.compose_change_task(user, &start(&a)).unwrap();
    let original = case.register(&mut core, "original", &[&a, &b], "v1", None);
    let other = case.register(&mut core, "partial", &[&a, &c], "v1", None);
    let task = core
        .compose_change_task(user, &submit(&active, &original.delivery))
        .unwrap();
    let mut accept = decide(&original, "accept");
    let bot = user.clone().as_bot_actor("bot");
    assert_eq!(
        core.compose_delivery_decision(&bot, &case.source, &accept)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    accept.evidence_ids.push(other.evidence[0].id.clone());
    assert_eq!(
        core.compose_delivery_decision(user, &case.source, &accept)
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
    assert_eq!(case.view(&core, &original.delivery.id), original);
    let req = decide(&original, "return");
    let result = core
        .compose_delivery_decision(user, &case.source, &req)
        .unwrap();
    let returned = case.view(&core, &original.delivery.id);
    let duplicate = decide(&returned, "return");
    assert_eq!(
        core.compose_delivery_decision(user, &case.source, &duplicate)
            .unwrap_err()
            .code,
        code::INVALID
    );
    let mut stale = send_back(&task, &result.decisions[0]);
    stale.basis_revision = Some(result.decisions[0].revision - 1);
    assert!(
        matches!(
            core.compose_change_task(user, &stale),
            Err(Failure::Basis(_))
        ),
        "旧决定修订不得退回任务"
    );
    assert_eq!(case.current(&core, &a), task);
    let actual = core
        .compose_change_task(user, &send_back(&task, &result.decisions[0]))
        .unwrap();
    assert!(matches!(
        core.compose_change_task(user, &send_back(&actual, &result.decisions[0])),
        Err(Failure::Basis(_))
    ));
    assert_eq!(case.current(&core, &a), actual);
    assert_eq!(case.source.0.get(), 2);
}

#[test]
fn wave_b5_normal() {
    let case = Case::new("normal");
    let mut core = case.open();
    let user = &case.user;
    let a = case.task(&core, "a");
    let b = case.task(&core, "b");
    let active = core.compose_change_task(user, &start(&a)).unwrap();
    let first = case.register(&mut core, "initial", &[&a, &b], "v1", None);
    let submitted = core
        .compose_change_task(user, &submit(&active, &first.delivery))
        .unwrap();
    let peer = Access::owner("reviewer");
    let first_accept = decide(&first, "accept");
    let initial = case.review(ReviewInput {
        delivery: &first.delivery,
        point: &first.points[0].point,
        task_revisions: None,
        evidence_ids: &first_accept.evidence_ids,
        author_id: "author",
        reviewer: Some(&peer),
        reviewed: None,
    });
    let (old_key, state) = initial.items().next().unwrap();
    assert_eq!(state, ReviewState::NeedsReview);
    let refusal = decide(&first, "return");
    let receipt = core
        .compose_delivery_decision(user, &case.source, &refusal)
        .unwrap();
    let request = send_back(&submitted, &receipt.decisions[0]);
    let returned = core.compose_change_task(user, &request).unwrap();
    assert_eq!(returned.phase, PHASE_REVIEW);
    assert_eq!(returned.decision_id.as_ref(), request.basis_id.as_ref());
    assert_eq!(returned.delivery_id.as_ref(), Some(&first.delivery.id));
    assert_eq!(returned.reason, request.reason);
    assert!(matches!(
        core.compose_change_task(user, &change(&returned, "complete")),
        Err(Failure::Basis(_))
    ));
    drop(core);

    let core = case.open();
    assert_eq!(case.current(&core, &a), returned);
    let retaken = core.compose_change_task(user, &start(&returned)).unwrap();
    assert!(retaken.delivery_id.is_none() && retaken.decision_id.is_none());
    drop(core);
    case.observe("v2");
    let mut core = case.open();
    let next = case.register(&mut core, "rework", &[&b, &a], "v2", Some(&first.delivery));
    assert_eq!(
        next.delivery.supersedes_id.as_ref(),
        Some(&first.delivery.id)
    );
    let review = core
        .compose_change_task(user, &submit(&retaken, &next.delivery))
        .unwrap();

    // A lost reply can be recovered. The receipt only describes its original round.
    assert_eq!(
        core.compose_delivery_decision(user, &case.source, &refusal)
            .unwrap(),
        receipt
    );
    assert_eq!(core.compose_change_task(user, &request).unwrap(), returned);
    assert_eq!(case.current(&core, &a), review);
    assert!(matches!(
        core.compose_change_task(user, &send_back(&review, &receipt.decisions[0])),
        Err(Failure::Basis(_))
    ));
    let accept = decide(&next, "accept");
    check_rework(&case, &next, &peer, old_key, &first_accept.evidence_ids);
    assert!(matches!(
        core.compose_change_task(user, &change(&review, "complete")),
        Err(Failure::Basis(_))
    ));
    assert_eq!(case.view(&core, &next.delivery.id), next);
    let approved = core
        .compose_delivery_decision(user, &case.source, &accept)
        .unwrap();
    assert_eq!(approved.decisions[0].evidence_ids, accept.evidence_ids);
    let done = core
        .compose_change_task(user, &change(&review, "complete"))
        .unwrap();
    assert_eq!(done.phase, PHASE_COMPLETED);
    drop(core);
    let core = case.open();
    check_history(&case, &core, receipt, approved);
    assert_eq!(case.current(&core, &a), done);
    assert_eq!(case.current(&core, &b), b);
    assert_eq!(case.source.0.get(), 2);
}

fn check_history(
    case: &Case,
    core: &records::Core,
    returned: RecordDecisionOutcome,
    accepted: RecordDecisionOutcome,
) {
    let old = case.view(core, &returned.decisions[0].delivery_id);
    let new = case.view(core, &accepted.decisions[0].delivery_id);
    assert!(old.points[0].historical && old.points[0].superseded);
    assert!(old.points[0].allowed.is_empty());
    assert_eq!(old.history.unwrap(), returned.decisions);
    assert_eq!(new.history.unwrap(), accepted.decisions);
}

fn check_rework(
    case: &Case,
    next: &DeliveryView,
    peer: &Access,
    old_key: &ReviewKey,
    old_evidence: &[String],
) {
    let new_evidence = [next.evidence[0].id.clone()];
    let input = ReviewInput {
        delivery: &next.delivery,
        point: &next.points[0].point,
        task_revisions: None,
        evidence_ids: &new_evidence,
        author_id: "author",
        reviewer: Some(peer),
        reviewed: Some(PeerReview {
            key: old_key,
            actor_id: "reviewer",
            verdict: Verdict::Pass,
        }),
    };
    let stale = case.review(ReviewInput {
        evidence_ids: old_evidence,
        ..input
    });
    assert_eq!(stale.items().next().unwrap().1, ReviewState::NeedsEvidence);
    let pending = case.review(input);
    let (key, state) = pending.items().next().unwrap();
    assert_eq!(state, ReviewState::NeedsReview);
    assert_eq!(key.task_ids.len(), 2);
    let checked = case.review(ReviewInput {
        reviewed: Some(PeerReview {
            key,
            actor_id: "reviewer",
            verdict: Verdict::Pass,
        }),
        ..input
    });
    assert_eq!(
        checked.items().next().unwrap().1,
        ReviewState::AwaitingOwner
    );
}

#[test]
fn changed_artifact_invalidates_an_already_recorded_acceptance() {
    let case = Case::new("change");
    let mut core = case.open();
    let a = case.task(&core, "a");
    let active = core.compose_change_task(&case.user, &start(&a)).unwrap();
    let d = case.register(&mut core, "before", &[&a], "v1", None);
    let review = core
        .compose_change_task(&case.user, &submit(&active, &d.delivery))
        .unwrap();
    let accept = decide(&d, "accept");
    let result = core
        .compose_delivery_decision(&case.user, &case.source, &accept)
        .unwrap();
    drop(core);
    case.observe("v2");
    let mut core = case.open();
    assert_eq!(
        core.compose_delivery_decision(&case.user, &case.source, &accept)
            .unwrap(),
        result
    );
    assert!(matches!(
        core.compose_change_task(&case.user, &change(&review, "complete")),
        Err(Failure::Basis(_))
    ));
    assert_eq!(case.current(&core, &a), review);
    assert_eq!(case.source.0.get(), 1);
}

#[test]
fn a_review_receipt_cannot_confirm_a_different_report_or_rework_chain() {
    let case = Case::new("snapshot");
    let mut core = case.open();
    let a = case.task(&core, "a");
    let b = case.task(&core, "b");
    let view = case.register(&mut core, "only", &[&a, &b], "v1", None);
    let reviewer = Access::owner("peer");
    let basis = decide(&view, "accept");
    let input = ReviewInput {
        delivery: &view.delivery,
        point: &view.points[0].point,
        task_revisions: None,
        evidence_ids: &basis.evidence_ids,
        author_id: "author",
        reviewer: Some(&reviewer),
        reviewed: None,
    };
    let pending = case.review(input);
    let (key, state) = pending.items().next().unwrap();
    assert_eq!(state, ReviewState::NeedsReview);
    let verified = ReviewInput {
        reviewed: Some(PeerReview {
            key,
            actor_id: "peer",
            verdict: Verdict::Pass,
        }),
        ..input
    };
    let mut reordered = view.delivery.clone();
    reordered.task_ids.reverse();
    let matching = case.review(ReviewInput {
        delivery: &reordered,
        ..verified
    });
    assert_eq!(
        matching.items().next().unwrap().1,
        ReviewState::AwaitingOwner
    );

    let mut other_report = view.delivery.clone();
    other_report.report_ids = vec!["different-report".into()];
    let mut other_chain = view.delivery.clone();
    other_chain.supersedes_id = Some("unrelated".into());
    let mut other_target = view.delivery.clone();
    other_target.artifact_version_ids = vec!["other-v1".into()];
    let mut old_attempt = view.delivery.clone();
    old_attempt.run_id = Some("old-run".into());
    old_attempt.receipt_id = Some("old-receipt".into());
    for delivery in [old_attempt, other_report, other_chain, other_target] {
        let list = case.review(ReviewInput {
            delivery: &delivery,
            ..verified
        });
        assert_eq!(
            list.items().count(),
            0,
            "不一致的交付快照不能进入待验收清单"
        );
        assert_eq!(list.gaps().next().unwrap().1.code, code::REVISION_MISMATCH);
    }
    assert_eq!(case.view(&core, &view.delivery.id), view);
    assert_eq!(case.source.0.get(), 1);
}

#[test]
fn missing_owner_identity_cannot_sign_a_decision() {
    let case = Case::new("identity");
    let mut core = case.open();
    let a = case.task(&core, "a");
    let view = case.register(&mut core, "only", &[&a], "v1", None);
    let unknown = records::compose::SessionPrincipal::for_user(
        " ",
        "source",
        "account",
        "profile",
        "archive",
        "local",
        &["read", "write", "external_read"],
    );
    let accept = decide(&view, "accept");
    assert_eq!(
        core.compose_delivery_decision(&unknown, &case.source, &accept)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    assert_eq!(case.view(&core, &view.delivery.id), view);
}

#[path = "wave_b5/grants.rs"]
mod grants;
