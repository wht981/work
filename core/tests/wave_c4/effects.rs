use crate::{
    fixture::{caller, user, Scratch, EXP, NOW},
    ports::Wire,
};
use handoff::api::{
    code,
    delivery::{ReadDeliveries, RecordDecision, RegisterDelivery, Report},
    execution::{DecideExecutionGrant, ExecutionScope, RequestExecutionApproval, SubmitRun},
};
use records::delivery::{Clock, DeliveryApi};

pub fn dispatch(changed: bool) {
    let scratch = Scratch::new();
    let core = scratch.open();
    let who = caller(&user("local"));
    let scope = ExecutionScope {
        id: "scope".into(),
        revision: 1,
        actor_id: who.actor_id.clone(),
        origin_id: "selected".into(),
        action: "execute".into(),
        account_id: who.account_id.clone(),
        profile_id: who.profile_id.clone(),
        target_id: "task-c4".into(),
        target_version: "v1".into(),
        content_ref: "synthetic".into(),
        route_ref: "local".into(),
        capability_revision: 1,
        limits_ref: "one".into(),
        expires_at: EXP.into(),
    };
    core.execution_set_target_version(&scope.target_id, "v1")
        .unwrap();
    core.execution_freeze_scope(&who, &scope, 1).unwrap();
    core.execution_request_approval(
        &who,
        NOW,
        &RequestExecutionApproval {
            request_id: "ask".into(),
            scope_id: scope.id.clone(),
            expected_revision: 1,
        },
    )
    .unwrap();
    let grant = core
        .execution_decide_grant(
            &who,
            NOW,
            &DecideExecutionGrant {
                request_id: "allow".into(),
                scope_id: scope.id.clone(),
                expected_revision: 1,
                decision: "allow".into(),
            },
        )
        .unwrap()
        .grant
        .unwrap();
    if changed {
        core.execution_set_target_version(&scope.target_id, "v2")
            .unwrap();
    }
    let request = SubmitRun {
        request_id: "submit".into(),
        scope_id: scope.id,
        expected_revision: 1,
    };
    let mut wire = Wire::default();
    let first = core.execution_submit_run(&who, NOW, &request, &mut wire);
    drop(core);
    let replay = scratch
        .open()
        .execution_submit_run(&who, NOW, &request, &mut wire);
    if changed {
        for result in [first, replay] {
            assert_eq!(result.unwrap_err().code, code::REVISION_MISMATCH);
        }
        assert_eq!(wire.counts(), [0; 4]);
    } else {
        let (first, replay) = (first.unwrap(), replay.unwrap());
        assert!(!first.replayed && replay.replayed);
        assert_eq!(first.run.grant_id, grant.id);
        assert_eq!(first.run.state, "unknown");
        assert_eq!(first.run, replay.run);
        assert_eq!(wire.counts(), [1; 4]);
    }
}

struct Fixed;
impl Clock for Fixed {
    fn now(&self) -> String {
        NOW.into()
    }
}

pub fn decision(changed: bool) {
    let scratch = Scratch::new();
    let owner = user("local");
    drop(scratch.open());
    // Only the public ingest API supplies the report. Never seed a decision.
    let mut db = rusqlite::Connection::open(&scratch.0).unwrap();
    DeliveryApi::new(owner.actor_id())
        .ingest_report(
            &mut db,
            &Report {
                id: "report".into(),
                source_id: "manual".into(),
                account_id: "sample".into(),
                external_id: "event".into(),
                event_id: "event".into(),
                observed_at: NOW.into(),
                recorded_at: NOW.into(),
                text_ref: None,
                state: "available".into(),
                revision: 1,
            },
        )
        .unwrap();
    drop(db);
    let mut core = scratch.open();
    let registered = core
        .compose_delivery_register(
            &owner,
            &Fixed,
            &RegisterDelivery {
                request_id: "register".into(),
                report_ids: vec!["report".into()],
                artifact_version_ids: vec![],
                recipient_id: "owner".into(),
                criteria: "review".into(),
                task_ids: vec!["task-c4".into()],
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap();
    let p = &registered.points[0];
    let mut request = RecordDecision {
        request_id: "return".into(),
        point_ids: vec![p.id.clone()],
        expected_revisions: vec![p.revision],
        delivery_ids: vec![p.delivery_id.clone()],
        target_ids: vec![p.target_id.clone()],
        versions: vec![p.version.clone()],
        criterion: p.criterion.clone(),
        action: "return".into(),
        evidence_ids: vec![],
        reason: "missing evidence".into(),
        supersedes_ids: None,
    };
    if changed {
        request.versions[0].push_str("-stale");
    }
    let read = ReadDeliveries {
        delivery_ids: Some(vec![p.delivery_id.clone()]),
        task_id: None,
        after: None,
        limit: 10,
        include_history: true,
    };
    let before = core.compose_delivery_read(&owner, &read).unwrap();
    let first = core.compose_delivery_decision(&owner, &Fixed, &request);
    drop(core);
    let mut reopened = scratch.open();
    let replay = reopened.compose_delivery_decision(&owner, &Fixed, &request);
    let after = reopened.compose_delivery_read(&owner, &read).unwrap();
    if changed {
        for result in [first, replay] {
            assert_eq!(result.unwrap_err().code, code::REVISION_MISMATCH);
        }
        assert_eq!(before, after);
    } else {
        let first = first.unwrap();
        assert_eq!(first.decisions.len(), 1);
        assert_eq!(first.decisions, replay.unwrap().decisions);
        let view = &after.deliveries[0];
        assert_eq!(view.points[0].point.state, "returned");
        assert_eq!(view.history.as_ref().unwrap(), &first.decisions);
    }
}
