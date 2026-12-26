use super::super::{
    store, RunApprovalObservation, APPROVAL_PENDING, APPROVAL_RESOLVED, DECISION_ALLOW,
    KIND_ACCEPTED, KIND_FAILED, KIND_INTERRUPTED, KIND_NOT_SENT, KIND_PROGRESS, KIND_SUCCEEDED,
    RUN_ACCEPTED, RUN_FAILED, RUN_INTERRUPTED, RUN_NOT_SENT, RUN_SUCCEEDED, RUN_UNKNOWN,
};
use super::{
    accepted_setup, caller, granted_scope, obs_at, obs_for, submit_lost, submit_req, MockExec, EXP,
    NOW,
};
use crate::Core;
use handoff::api::code;
use handoff::api::execution::Run;

#[test]
fn receipt_validation_dedup_and_transitions() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    granted_scope(&mut core, &c, "s1", "edit", "route-1");
    let run = submit_lost(&mut core, &c, "s1", "sub-1");
    let mismatches = [
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.account_id = "other".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.profile_id = "other".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.route_id = "route-x".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.generation = 2;
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.target_version = "B".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.event_id = " ".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.evidence_id = " ".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.native_object_id = "".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.observed_at = "now".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", "mystery");
            o.kind = "mystery".into();
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.run_revision = Some(0);
            o
        },
        {
            let mut o = obs_for(&run, "e1", KIND_ACCEPTED);
            o.run_revision = Some(99);
            o
        },
        obs_for(
            &Run {
                id: "missing".into(),
                ..run.clone()
            },
            "e1",
            KIND_ACCEPTED,
        ),
    ];
    for bad in &mismatches {
        let outcome = core.execution_observe_receipt(NOW, bad).unwrap();
        assert!(!outcome.recorded, "必须隔离错配回执：{bad:?}");
    }
    assert!(core.execution_receipts(&run.id).unwrap().is_empty());
    assert_eq!(
        store::run(&core.db, &run.id).unwrap().unwrap().state,
        RUN_UNKNOWN
    );

    // Valid acceptance moves unknown -> accepted and records one receipt.
    let outcome = core
        .execution_observe_receipt(NOW, &obs_for(&run, "e1", KIND_ACCEPTED))
        .unwrap();
    assert!(outcome.recorded);
    assert_eq!(outcome.run.as_ref().unwrap().state, RUN_ACCEPTED);
    assert_eq!(outcome.run.as_ref().unwrap().revision, 2);
    assert_eq!(outcome.receipt.as_ref().unwrap().run_revision, 2);

    // Accepted cannot be accepted twice even under a new event id.
    let duplicate_accept = core
        .execution_observe_receipt(NOW, &obs_for(&run, "e2", KIND_ACCEPTED))
        .unwrap();
    assert!(!duplicate_accept.recorded);
    assert_eq!(core.execution_receipts(&run.id).unwrap().len(), 1);

    // Progress keeps accepted state, increments revision and records receipt.
    let progress_event = "progress-1";
    let progress = core
        .execution_observe_receipt(NOW, &obs_for(&run, progress_event, KIND_PROGRESS))
        .unwrap();
    assert!(progress.recorded);
    assert_eq!(progress.run.as_ref().unwrap().state, RUN_ACCEPTED);
    assert_eq!(progress.run.as_ref().unwrap().revision, 3);
    let receipts = core.execution_receipts(&run.id).unwrap();
    assert_eq!(receipts.len(), 2);
    assert_eq!(receipts[1].kind, KIND_PROGRESS);
    assert_eq!(receipts[1].run_revision, 3);

    // Same event id + same content is ignored; same event id different
    // content or another run is isolated.
    assert!(
        !core
            .execution_observe_receipt(NOW, &obs_for(&run, progress_event, KIND_PROGRESS))
            .unwrap()
            .recorded
    );
    let duplicate = core
        .execution_observe_receipt(NOW, &obs_for(&run, progress_event, KIND_PROGRESS))
        .unwrap();
    assert!(duplicate
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("忽略重复"));
    let mut conflicting = obs_for(&run, progress_event, KIND_PROGRESS);
    conflicting.evidence_id = "other-evidence".into();
    assert!(
        !core
            .execution_observe_receipt(NOW, &conflicting)
            .unwrap()
            .recorded
    );
    // Same event/evidence/kind but a different observedAt is a content
    // conflict (isolated), not an ignored duplicate.
    let mut other_time = obs_for(&run, progress_event, KIND_PROGRESS);
    other_time.observed_at = "2026-12-25T00:00:01Z".into();
    let conflict_time = core.execution_observe_receipt(NOW, &other_time).unwrap();
    assert!(!conflict_time.recorded);
    assert!(conflict_time
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("冲突隔离"));
    // Different nativeRunId is also a content conflict.
    let mut other_native = obs_for(&run, progress_event, KIND_PROGRESS);
    other_native.native_run_id = Some("native-run-other".into());
    let conflict_native = core.execution_observe_receipt(NOW, &other_native).unwrap();
    assert!(!conflict_native.recorded);
    assert!(conflict_native
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("冲突隔离"));
    assert_eq!(core.execution_receipts(&run.id).unwrap().len(), 2);

    // Old revision receipt cannot move the newer state.
    let mut old_rev = obs_for(&run, "e3", KIND_SUCCEEDED);
    old_rev.run_revision = Some(2);
    assert!(
        !core
            .execution_observe_receipt(NOW, &old_rev)
            .unwrap()
            .recorded
    );
    assert_eq!(
        store::run(&core.db, &run.id).unwrap().unwrap().state,
        RUN_ACCEPTED
    );
    // A matching terminal receipt succeeds and seals the run.
    let mut terminal = obs_for(&run, "e3", KIND_SUCCEEDED);
    terminal.run_revision = Some(3);
    let done = core.execution_observe_receipt(NOW, &terminal).unwrap();
    assert!(done.recorded);
    assert_eq!(done.run.as_ref().unwrap().state, RUN_SUCCEEDED);
    assert_eq!(done.run.as_ref().unwrap().revision, 4);
    assert!(!store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
    for (event, kind) in [("late-1", KIND_PROGRESS), ("late-2", KIND_FAILED)] {
        assert!(
            !core
                .execution_observe_receipt(NOW, &obs_for(&run, event, kind))
                .unwrap()
                .recorded
        );
    }
    assert_eq!(
        store::run(&core.db, &run.id).unwrap().unwrap().state,
        RUN_SUCCEEDED
    );
    assert_eq!(core.execution_receipts(&run.id).unwrap().len(), 3);

    // Direct reliable terminal from unknown and not_sent from unknown.
    granted_scope(&mut core, &c, "s2", "edit", "route-2");
    let run2 = submit_lost(&mut core, &c, "s2", "sub-2");
    let direct = core
        .execution_observe_receipt(NOW, &obs_at(&run2, "route-2", "term-1", KIND_INTERRUPTED))
        .unwrap();
    assert!(direct.recorded);
    assert_eq!(direct.run.as_ref().unwrap().state, RUN_INTERRUPTED);
    assert!(!store::run(&core.db, &run2.id).unwrap().unwrap().writer_held);

    granted_scope(&mut core, &c, "s3", "edit", "route-3");
    let run3 = submit_lost(&mut core, &c, "s3", "sub-3");
    let zero = core
        .execution_observe_receipt(NOW, &obs_at(&run3, "route-3", "proof-1", KIND_NOT_SENT))
        .unwrap();
    assert!(zero.recorded);
    assert_eq!(zero.run.as_ref().unwrap().state, RUN_NOT_SENT);
    assert!(!store::run(&core.db, &run3.id).unwrap().unwrap().writer_held);
    assert!(
        !core
            .execution_observe_receipt(NOW, &obs_at(&run3, "route-3", "late-ack", KIND_ACCEPTED),)
            .unwrap()
            .recorded
    );
}

#[test]
fn pending_approval_fences_writer_release_until_resolved() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let run = accepted_setup(&mut core, &c, "s1", "route-1");
    let approval = core
        .execution_record_run_approval(
            NOW,
            &RunApprovalObservation {
                run_id: run.id.clone(),
                route_id: "route-1".into(),
                generation: 1,
                item_id: "item-1".into(),
                native_approval_id: "native-7".into(),
                scope_id: "s1".into(),
                expires_at: EXP.into(),
            },
        )
        .unwrap();
    assert_eq!(approval.state, APPROVAL_PENDING);

    // Terminal receipt arrives while an approval is still pending.
    let terminal = core
        .execution_observe_receipt(NOW, &obs_for(&run, "end-1", KIND_FAILED))
        .unwrap();
    assert!(terminal.recorded);
    assert_eq!(terminal.run.as_ref().unwrap().state, RUN_FAILED);
    assert!(store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
    granted_scope(&mut core, &c, "s2", "edit", "route-1");
    let mut port = MockExec::ready();
    assert_eq!(
        core.execution_submit_run(&c, NOW, &submit_req("s2", "sub-2"), &mut port)
            .unwrap_err()
            .code,
        code::WRITE_LOCK_HELD
    );
    assert_eq!(port.external_calls(), 0);

    // External resolution of the approval releases the fenced writer.
    let resolved = core
        .execution_resolve_approval_externally(NOW, &approval.id, DECISION_ALLOW)
        .unwrap();
    assert_eq!(resolved.state, APPROVAL_RESOLVED);
    assert!(!store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
    let mut port2 = MockExec::ready();
    let next = core
        .execution_submit_run(&c, NOW, &submit_req("s2", "sub-2b"), &mut port2)
        .unwrap();
    assert_eq!(next.run.state, RUN_UNKNOWN);
    assert_eq!(port2.send_calls, 1);
}
