use super::super::{store, DispatchCaller, StopAck, RUN_ACCEPTED};
use super::{
    accepted_setup, caller, granted_scope, manager, submit_lost, submit_req, MockExec, NOW,
};
use crate::Core;
use handoff::api::code;
use handoff::api::execution::{ReadRun, RevokeExecutionGrant, StopRun};

#[test]
fn v5_j10_expired_stop_cannot_call_or_register() {
    check_stop_expiry(false);
}

#[test]
fn v5_j10_expired_stop_replay_cannot_disclose_effects() {
    check_stop_expiry(true);
}

fn check_stop_expiry(replay: bool) {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let run = accepted_setup(&mut core, &c, "s1", "route-1");
    let req = StopRun {
        request_id: "timed-stop".into(),
        expected_revision: run.revision,
        run_id: run.id.clone(),
    };
    let mut port = MockExec::ready();
    port.stop_ack = Some(StopAck::Confirmed {
        effects_ref: Some("effects-ref".into()),
    });
    if replay {
        let before = "2026-12-25T00:59:59.999Z";
        let first = core
            .execution_stop_run(&c, before, &req, &mut port)
            .unwrap();
        assert_eq!(first.stop.effects_ref.as_deref(), Some("effects-ref"));
        assert!(
            core.execution_stop_run(&c, before, &req, &mut port)
                .unwrap()
                .replayed
        );
        assert_eq!(port.stop_calls, 1);
    }
    let events = core.execution_events().unwrap();
    let stored = store::run(&core.db, &run.id).unwrap();
    for now in [super::EXP, "2026-12-25T01:00:00.001Z"] {
        let result = core.execution_stop_run(&c, now, &req, &mut port);
        assert_eq!(result.unwrap_err().code, code::AUTHORIZATION_EXPIRED);
        assert_eq!(port.stop_calls, usize::from(replay));
        assert_eq!(core.execution_events().unwrap(), events);
        assert_eq!(store::run(&core.db, &run.id).unwrap(), stored);
        assert_eq!(
            store::stop_for_run(&core.db, &run.id).unwrap().is_some(),
            replay
        );
        assert_eq!(
            store::request(&core.db, &req.request_id).unwrap().is_some(),
            replay
        );
    }
}

#[test]
fn stop_run_targeted_once_and_rejections() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let run = accepted_setup(&mut core, &c, "s1", "route-1");
    let mut port = MockExec::ready();
    port.stop_ack = Some(StopAck::Confirmed {
        effects_ref: Some("effects-1".into()),
    });
    let req = StopRun {
        request_id: "stop-1".into(),
        expected_revision: run.revision,
        run_id: run.id.clone(),
    };
    let view = core.execution_stop_run(&c, NOW, &req, &mut port).unwrap();
    assert_eq!(view.stop.state, "confirmed");
    assert_eq!(view.stop.revision, 2);
    assert_eq!(view.stop.effects_ref.as_deref(), Some("effects-1"));
    assert_eq!(port.stop_calls, 1);
    assert_eq!(port.stops[0].route_id, "route-1");
    assert_eq!(port.stops[0].generation, 1);
    // Stop never changes the run state or releases the writer.
    let stored = store::run(&core.db, &run.id).unwrap().unwrap();
    assert_eq!(stored.state, RUN_ACCEPTED);
    assert_eq!(stored.revision, run.revision);
    assert!(stored.writer_held);
    // Replay same request no new send; new request blocked.
    let mut port2 = MockExec::ready();
    let replay = core.execution_stop_run(&c, NOW, &req, &mut port2).unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.stop.state, "confirmed");
    assert_eq!(port2.stop_calls, 0);
    let err = core
        .execution_stop_run(
            &c,
            NOW,
            &StopRun {
                request_id: "stop-2".into(),
                expected_revision: run.revision,
                run_id: run.id.clone(),
            },
            &mut port2,
        )
        .unwrap_err();
    assert_eq!(err.code, code::TARGET_MISMATCH);
    assert_eq!(port2.stop_calls, 0);

    // Unknown and rejected stop acknowledgements are recorded and final.
    let mut core2 = Core::memory().unwrap();
    let r2 = accepted_setup(&mut core2, &c, "s1", "route-1");
    let mut p2 = MockExec::ready();
    p2.stop_ack = Some(StopAck::Unknown);
    let unknown = core2
        .execution_stop_run(
            &c,
            NOW,
            &StopRun {
                request_id: "su".into(),
                expected_revision: r2.revision,
                run_id: r2.id.clone(),
            },
            &mut p2,
        )
        .unwrap();
    assert_eq!(unknown.stop.state, "unknown");
    let mut p3 = MockExec::ready();
    assert_eq!(
        core2
            .execution_stop_run(
                &c,
                NOW,
                &StopRun {
                    request_id: "su2".into(),
                    expected_revision: r2.revision,
                    run_id: r2.id.clone(),
                },
                &mut p3,
            )
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(p3.stop_calls, 0);

    // Unknown run, terminal run, old generation and missing permission all
    // zero-send and write nothing.
    let mut core3 = Core::memory().unwrap();
    granted_scope(&mut core3, &c, "s1", "edit", "route-1");
    let r3 = submit_lost(&mut core3, &c, "s1", "sub-3");
    let mut p4 = MockExec::ready();
    assert_eq!(
        core3
            .execution_stop_run(
                &c,
                NOW,
                &StopRun {
                    request_id: "s-unknown".into(),
                    expected_revision: r3.revision,
                    run_id: r3.id.clone(),
                },
                &mut p4,
            )
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(p4.stop_calls, 0);

    let mut core4 = Core::memory().unwrap();
    let r4 = accepted_setup(&mut core4, &c, "s1", "route-1");
    let no_exec = DispatchCaller::new("srcA", "user", "acct", "prof", &["read"]);
    let mut p5 = MockExec::ready();
    assert_eq!(
        core4
            .execution_stop_run(
                &no_exec,
                NOW,
                &StopRun {
                    request_id: "s-noexec".into(),
                    expected_revision: r4.revision,
                    run_id: r4.id.clone(),
                },
                &mut p5,
            )
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    core4.execution_advance_route_generation("route-1").unwrap();
    assert_eq!(
        core4
            .execution_stop_run(
                &c,
                NOW,
                &StopRun {
                    request_id: "s-oldgen".into(),
                    expected_revision: r4.revision,
                    run_id: r4.id.clone(),
                },
                &mut p5,
            )
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(p5.stop_calls, 0);
}

#[test]
fn stop_run_rejects_manager_cross_subject_manager_still_reads_and_revokes() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let run = accepted_setup(&mut core, &c, "s1", "route-1");
    let mgr_exec = DispatchCaller::new(
        "srcA",
        "boss",
        "acct",
        "prof",
        &["read", "write", "execute", "approve", "disclose"],
    )
    .as_manager();
    let mut port = MockExec::ready();
    let err = core
        .execution_stop_run(
            &mgr_exec,
            NOW,
            &StopRun {
                request_id: "stop-boss".into(),
                expected_revision: run.revision,
                run_id: run.id.clone(),
            },
            &mut port,
        )
        .unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    assert_eq!(port.stop_calls, 0);
    assert!(store::stop_for_run(&core.db, &run.id).unwrap().is_none());
    assert!(store::request(&core.db, "stop-boss").unwrap().is_none());

    // The owner can still stop the run.
    let mut owner_port = MockExec::ready();
    let stopped = core
        .execution_stop_run(
            &c,
            NOW,
            &StopRun {
                request_id: "stop-owner".into(),
                expected_revision: run.revision,
                run_id: run.id.clone(),
            },
            &mut owner_port,
        )
        .unwrap();
    assert_eq!(stopped.stop.state, "confirmed");
    assert_eq!(owner_port.stop_calls, 1);

    // Manager keeps read and revoke scope within the same profile.
    let seen = core
        .execution_read_run(
            &manager(),
            &ReadRun {
                request_id: None,
                run_id: Some(run.id.clone()),
                message_id: None,
            },
        )
        .unwrap();
    assert_eq!(seen.runs.len(), 1);
    let grant = store::grant(&core.db, &run.grant_id).unwrap().unwrap();
    let revoked = core
        .execution_revoke_grant(
            &manager(),
            NOW,
            &RevokeExecutionGrant {
                request_id: "revoke-by-manager".into(),
                expected_revision: grant.revision,
                grant_id: grant.id,
            },
        )
        .unwrap();
    assert!(revoked.grant.revoked);
    assert_eq!(revoked.grant.spent_by.as_deref(), Some(run.id.as_str()));
}

#[test]
fn stop_preserves_a_second_active_run_and_its_writer() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    let a = accepted_setup(&mut core, &c, "s1", "route-1");
    granted_scope(&mut core, &c, "s2", "review", "route-2");
    let mut port = MockExec::ready();
    port.send_accept = true;
    let b = core
        .execution_submit_run(&c, NOW, &submit_req("s2", "b"), &mut port)
        .unwrap()
        .run;
    assert_eq!(b.state, RUN_ACCEPTED);
    let before = store::run(&core.db, &b.id).unwrap().unwrap();
    assert!(before.writer_held);
    port.stop_ack = Some(StopAck::Confirmed { effects_ref: None });
    let req = StopRun {
        request_id: "stop-a".into(),
        expected_revision: a.revision,
        run_id: a.id.clone(),
    };
    core.execution_stop_run(&c, NOW, &req, &mut port).unwrap();
    assert_eq!(port.stop_calls, 1);
    assert_eq!(port.stops[0].run_id, a.id);
    assert_eq!(port.stops[0].route_id, "route-1");
    assert_eq!(store::run(&core.db, &b.id).unwrap().unwrap(), before);
    assert!(store::stop_for_run(&core.db, &b.id).unwrap().is_none());
}

#[test]
fn v5_j07_missing_native_turn_cannot_target_controls() {
    use super::super::RunApprovalObservation;
    use handoff::api::execution::AnswerRunApproval;

    let mut core = Core::memory().unwrap();
    let c = caller();
    granted_scope(&mut core, &c, "s1", "edit", "route-1");
    let run = submit_lost(&mut core, &c, "s1", "send");
    let mut accepted = super::obs_for(&run, "old-adapter", "accepted");
    accepted.native_run_id = None;
    let run = core
        .execution_observe_receipt(NOW, &accepted)
        .unwrap()
        .run
        .unwrap();
    let approval = core
        .execution_record_run_approval(
            NOW,
            &RunApprovalObservation {
                run_id: run.id.clone(),
                scope_id: run.scope_id,
                route_id: "route-1".into(),
                generation: 1,
                item_id: "tool".into(),
                native_approval_id: "7".into(),
                expires_at: super::EXP.into(),
            },
        )
        .unwrap();
    let mut port = MockExec::ready();
    let answer = AnswerRunApproval {
        request_id: "answer".into(),
        approval_id: approval.id,
        expected_revision: approval.revision,
        decision: "allow".into(),
    };
    let stop = StopRun {
        request_id: "stop".into(),
        run_id: run.id.clone(),
        expected_revision: run.revision,
    };
    let before = core.execution_events().unwrap();
    let answered = core.execution_answer_approval(&c, NOW, &answer, &mut port);
    let stopped = core.execution_stop_run(&c, NOW, &stop, &mut port);
    assert_eq!(port.external_calls(), 0);
    assert_eq!(answered.unwrap_err().code, code::TARGET_MISMATCH);
    assert_eq!(stopped.unwrap_err().code, code::TARGET_MISMATCH);
    assert_eq!(before, core.execution_events().unwrap());
    assert!(store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
}
