use super::fixture::*;
use handoff::api::{
    code,
    delivery::{LinkEvidence, ReadDeliveries, RegisterDelivery},
};
use records::{delivery::Clock, project::Failure};

const NOW: i64 = 1_798_761_600;

struct At(&'static str);
impl Clock for At {
    fn now(&self) -> String {
        self.0.into()
    }
}

#[test]
fn expiry_at_the_decision_instant_leaves_no_acceptance() {
    let case = Case::new("deadline");
    let mut core = case.open();
    let task = case.task(&core, "a");
    let active = core.compose_change_task(&case.user, &start(&task)).unwrap();
    let view = case.register(&mut core, "deadline", &[&task], "v1", None);
    let review = core
        .compose_change_task(&case.user, &submit(&active, &view.delivery))
        .unwrap();
    let request = decide(&view, "accept");
    let expired = case.user.clone().with_grant_expiry(1, NOW);

    let result = core.compose_delivery_decision(&expired, &case.source, &request);
    let observed = case.view(&core, &view.delivery.id);
    let complete = core.compose_change_task(&case.user, &change(&review, "complete"));
    assert_eq!(
        (
            result.is_ok(),
            observed.history.as_ref().unwrap().len(),
            complete.is_ok()
        ),
        (false, 0, false)
    );
    assert_eq!(result.unwrap_err().code, code::AUTHORIZATION_EXPIRED);
    assert!(matches!(complete, Err(Failure::Basis(_))));
    assert_eq!(observed, view);
    assert_eq!(case.current(&core, &task), review);

    // The refused request did not consume its ID. One second remains on this grant.
    let live = case.user.clone().with_grant_expiry(2, NOW + 1);
    let written = core
        .compose_delivery_decision(&live, &case.source, &request)
        .unwrap();
    drop(core);
    let mut core = case.open();
    assert_eq!(
        core.compose_delivery_decision(&expired, &case.source, &request)
            .unwrap_err()
            .code,
        code::AUTHORIZATION_EXPIRED
    );
    assert_eq!(
        core.compose_delivery_decision(&live, &case.source, &request)
            .unwrap(),
        written
    );
    assert_eq!(
        case.view(&core, &view.delivery.id).history.unwrap(),
        written.decisions
    );
    assert_eq!(case.source.0.get(), 1);
}

#[test]
fn invalid_grant_revision_blocks_first_write_and_replay() {
    let case = Case::new("revision");
    let mut core = case.open();
    let task = case.task(&core, "a");
    let view = case.register(&mut core, "revision", &[&task], "v1", None);
    let request = decide(&view, "return");
    let invalid = case.user.clone().with_grant_expiry(0, NOW + 60);
    assert_eq!(
        core.compose_delivery_decision(&invalid, &case.source, &request)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    assert_eq!(case.view(&core, &view.delivery.id), view);
    let receipt = core
        .compose_delivery_decision(&case.user, &case.source, &request)
        .unwrap();
    assert_eq!(
        core.compose_delivery_decision(&invalid, &case.source, &request)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    assert_eq!(
        case.view(&core, &view.delivery.id).history.unwrap(),
        receipt.decisions
    );
}

#[test]
fn grant_guards_registration_evidence_and_history() {
    let case = Case::new("sources");
    let mut core = case.open();
    let task = case.task(&core, "a");
    let register = RegisterDelivery {
        request_id: "register".into(),
        report_ids: vec!["report-v1".into()],
        artifact_version_ids: vec!["av-v1".into()],
        recipient_id: "owner".into(),
        criteria: task.criteria.clone(),
        task_ids: vec![task.id],
        supersedes_id: None,
        expected_revision: None,
    };
    let expired = case.user.clone().with_grant_expiry(1, NOW);
    let invalid = case.user.clone().with_grant_expiry(0, NOW + 60);
    let read = ReadDeliveries {
        delivery_ids: None,
        task_id: None,
        after: None,
        limit: 10,
        include_history: true,
    };
    let denied = [
        (&expired, code::AUTHORIZATION_EXPIRED),
        (&invalid, code::NOT_PERMITTED),
    ];
    for (session, code) in denied {
        assert_eq!(
            core.compose_delivery_register(session, &case.source, &register)
                .unwrap_err()
                .code,
            code
        );
    }
    assert!(core
        .compose_delivery_read(&case.user, &read)
        .unwrap()
        .deliveries
        .is_empty());
    let out = core
        .compose_delivery_register(&case.user, &case.source, &register)
        .unwrap();
    let link = LinkEvidence {
        request_id: "link".into(),
        delivery_id: out.delivery.id.clone(),
        expected_revision: out.delivery.revision,
        report_id: register.report_ids[0].clone(),
        target_id: out.points[0].target_id.clone(),
        version: out.points[0].version.clone(),
        criterion: register.criteria.clone(),
        method: "ci".into(),
        finding: "pass".into(),
        supersedes_id: None,
        reason: None,
    };
    for (session, code) in denied {
        assert_eq!(
            core.compose_delivery_register(session, &case.source, &register)
                .unwrap_err()
                .code,
            code
        );
        assert_eq!(
            core.compose_delivery_link_evidence(session, &case.source, &case.source, &link)
                .unwrap_err()
                .code,
            code
        );
    }
    assert_eq!(case.source.0.get(), 0);
    assert!(case.view(&core, &out.delivery.id).evidence.is_empty());
    core.compose_delivery_link_evidence(&case.user, &case.source, &case.source, &link)
        .unwrap();
    for (session, code) in denied {
        assert_eq!(
            core.compose_delivery_link_evidence(session, &case.source, &case.source, &link)
                .unwrap_err()
                .code,
            code
        );
    }
    let past = case.user.clone().with_grant_expiry(1, 1);
    assert_eq!(
        core.compose_delivery_read(&past, &read).unwrap_err().code,
        code::AUTHORIZATION_EXPIRED
    );
    assert_eq!(
        core.compose_delivery_read(&invalid, &read)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    assert_eq!(case.source.0.get(), 1);
}

#[test]
fn decision_clock_requires_absolute_time_and_respects_offsets() {
    let case = Case::new("clock");
    let mut core = case.open();
    let task = case.task(&core, "a");
    let view = case.register(&mut core, "clock", &[&task], "v1", None);
    let request = decide(&view, "accept");
    let session = case.user.clone().with_grant_expiry(1, NOW);
    for time in ["now", "2026-12-31T23:59:59", "2026-02-30T00:00:00Z"] {
        assert!(core
            .compose_delivery_decision(&session, &At(time), &request)
            .is_err());
    }
    assert_eq!(
        core.compose_delivery_decision(&session, &At("2026-12-31T19:00:00-05:00"), &request)
            .unwrap_err()
            .code,
        code::AUTHORIZATION_EXPIRED
    );
    assert_eq!(case.view(&core, &view.delivery.id), view);
    let before = "2027-01-01T07:59:59.9999+08:00";
    let outcome = core
        .compose_delivery_decision(&session, &At(before), &request)
        .unwrap();
    assert_eq!(outcome.decisions[0].recorded_at, before);
}
