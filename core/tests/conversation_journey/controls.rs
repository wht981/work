use super::{fixture::*, ports::Wire};
use handoff::api::execution::*;
use records::{compose::SessionPrincipal, dispatch::RunApprovalObservation, Core};

struct Live {
    user: SessionPrincipal,
    turn: Turn,
    run: Run,
}

fn live(core: &mut Core, wire: &mut Wire, name: &str) -> Live {
    let user = user(name);
    let turn = ready(core, &user, wire);
    send(core, &user, wire, &turn.req).unwrap();
    let receipt = wire.receipt(wire.sends.len() - 1, "accepted");
    assert!(
        core.execution_observe_receipt(NOW, &receipt)
            .unwrap()
            .recorded
    );
    let run = run(core, &user, &turn);
    assert_eq!(run.state, "accepted");
    Live { user, turn, run }
}
impl Live {
    fn pending(&self) -> RunApprovalObservation {
        RunApprovalObservation {
            run_id: self.run.id.clone(),
            scope_id: self.run.scope_id.clone(),
            route_id: self.turn.route.id.clone(),
            generation: self.turn.obs.generation,
            item_id: "item".into(),
            native_approval_id: "7".into(),
            expires_at: EXP.into(),
        }
    }
    fn answer(&self, core: &Core) -> AnswerRunApproval {
        let approval = core
            .execution_record_run_approval(NOW, &self.pending())
            .unwrap();
        AnswerRunApproval {
            request_id: format!("answer-{}", approval.id),
            approval_id: approval.id,
            expected_revision: approval.revision,
            decision: "deny".into(),
        }
    }
    fn stop(&self) -> StopRun {
        StopRun {
            request_id: format!("stop-{}", self.run.id),
            expected_revision: self.run.revision,
            run_id: self.run.id.clone(),
        }
    }
    fn state(&self, core: &Core) -> String {
        run(core, &self.user, &self.turn).state
    }
    fn revoke(&self, core: &Core) {
        let who = caller(&self.user);
        let view = core
            .execution_read_scope(
                &who,
                NOW,
                &ReadExecutionScope {
                    scope_id: self.run.scope_id.clone(),
                },
            )
            .unwrap();
        let grant = view
            .grants
            .iter()
            .find(|g| g.id == self.run.grant_id)
            .unwrap();
        core.execution_revoke_grant(
            &who,
            NOW,
            &RevokeExecutionGrant {
                request_id: format!("revoke-{}", grant.id),
                grant_id: grant.id.clone(),
                expected_revision: grant.revision,
            },
        )
        .unwrap();
    }
}

#[test]
fn v7_j06_normal() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire::default();
    let a = live(&mut core, &mut wire, "a");
    let answer = a.answer(&core);
    let b = live(&mut core, &mut wire, "b");
    let pending_b = b.answer(&core);
    assert_ne!(answer.approval_id, pending_b.approval_id);
    assert!(
        core.execution_observe_receipt(NOW, &wire.receipt(1, "progress"))
            .unwrap()
            .recorded
    );
    let who = caller(&a.user);
    let result = core
        .execution_answer_approval(&who, NOW, &answer, &mut wire)
        .unwrap();
    assert_eq!(result.approval.state, "resolved");
    assert!(
        core.execution_answer_approval(&who, NOW, &answer, &mut wire)
            .unwrap()
            .replayed
    );
    assert_eq!(wire.answers.len(), 1);
    let sent = &wire.answers[0];
    assert_eq!(sent.approval_id, answer.approval_id);
    assert_eq!(sent.run_id, a.run.id);
    assert_eq!(sent.route_id, a.turn.route.id);
    assert_eq!(sent.generation, a.turn.obs.generation);
    assert_eq!(sent.native_approval_id, "7");
    assert_eq!(sent.item_id, "item");
    assert_eq!(sent.decision, "deny");
    assert_eq!(b.state(&core), "accepted");
    assert_eq!(
        db.count("SELECT count(*) FROM dispatch_approval WHERE state='pending'"),
        1
    );
    assert_eq!(wire.counts(), [2; 4]);
}

#[test]
fn v7_j06_reject() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire::default();
    let a = live(&mut core, &mut wire, "a");
    let b = live(&mut core, &mut wire, "b");
    let answer = a.answer(&core);
    let mut wrong = a.pending();
    wrong.run_id = b.run.id.clone();
    assert!(core.execution_record_run_approval(NOW, &wrong).is_err());
    assert!(core
        .execution_answer_approval(&caller(&b.user), NOW, &answer, &mut wire)
        .is_err());
    let mut actor = caller(&a.user);
    actor.actor_id = "other".into();
    assert!(core
        .execution_answer_approval(&actor, NOW, &answer, &mut wire)
        .is_err());
    core.compose_advance_harness_generation(&a.turn.route.harness_id, &a.turn.route.id, NOW)
        .unwrap();
    assert!(core
        .execution_answer_approval(&caller(&a.user), NOW, &answer, &mut wire)
        .is_err());
    assert!(core
        .execution_record_run_approval(NOW, &a.pending())
        .is_err());
    assert!(wire.answers.is_empty());
    assert_eq!(wire.counts(), [2; 4]);
    missing_native_turn();
}

#[test]
fn v7_j07_normal() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire::default();
    let a = live(&mut core, &mut wire, "a");
    let b = live(&mut core, &mut wire, "b");
    let stop = b.stop();
    let who = caller(&b.user);
    let control = core
        .execution_stop_run(&who, NOW, &stop, &mut wire)
        .unwrap();
    assert_eq!(control.stop.state, "confirmed");
    assert!(
        core.execution_stop_run(&who, NOW, &stop, &mut wire)
            .unwrap()
            .replayed
    );
    assert_eq!(wire.stops.len(), 1);
    assert_eq!(wire.stops[0].run_id, b.run.id);
    assert_eq!(wire.stops[0].route_id, b.turn.route.id);
    assert_eq!(wire.stops[0].generation, b.turn.obs.generation);
    assert_eq!(b.state(&core), "accepted");
    assert_eq!(
        db.count("SELECT count(*) FROM dispatch_run WHERE writer_held=1"),
        2
    );
    for (index, kind) in [(1, "interrupted"), (0, "progress")] {
        assert!(
            core.execution_observe_receipt(NOW, &wire.receipt(index, kind))
                .unwrap()
                .recorded
        );
    }
    assert_eq!(a.state(&core), "accepted");
    assert_eq!(b.state(&core), "interrupted");
    assert_eq!(
        db.count("SELECT count(*) FROM dispatch_run WHERE writer_held=1"),
        1
    );
    assert_eq!(wire.counts(), [2; 4]);
    assert_ne!(wire.releases[0], wire.releases[1]);
}

#[test]
fn v7_j07_reject() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire::default();
    let a = live(&mut core, &mut wire, "a");
    let b = live(&mut core, &mut wire, "b");
    let who = caller(&b.user);
    assert!(core
        .execution_stop_run(&who, NOW, &a.stop(), &mut wire)
        .is_err());
    let completion = wire.receipt(1, "succeeded");
    let observer = db.open();
    wire.on_stop = Some(Box::new(move || {
        assert!(
            observer
                .execution_observe_receipt(NOW, &completion)
                .unwrap()
                .recorded
        );
    }));
    let result = core
        .execution_stop_run(&who, NOW, &b.stop(), &mut wire)
        .unwrap();
    let completed = run(&core, &b.user, &b.turn);
    assert_eq!(completed.state, "succeeded");
    assert!(completed.revision > b.run.revision);
    assert_eq!(result.stop.state, "rejected");
    assert!(
        !core
            .execution_observe_receipt(NOW, &wire.receipt(1, "interrupted"))
            .unwrap()
            .recorded
    );
    assert_eq!(run(&core, &b.user, &b.turn), completed);
    assert_eq!(a.state(&core), "accepted");
    let again = StopRun {
        request_id: "again".into(),
        expected_revision: completed.revision,
        ..b.stop()
    };
    assert_eq!(
        core.execution_stop_run(&who, NOW, &again, &mut wire)
            .unwrap_err()
            .code,
        handoff::api::code::TARGET_MISMATCH
    );
    assert_eq!(run(&core, &b.user, &b.turn), completed);
    assert_eq!(wire.stops.len(), 1);
    assert_eq!(wire.counts(), [2; 4]);
    assert_ne!(wire.releases[0], wire.releases[1]);
}

pub fn revoked_controls() {
    let mut violations = vec![];
    for replay in [false, true] {
        let db = Scratch::new();
        let mut core = db.open();
        let mut wire = Wire::default();
        let a = live(&mut core, &mut wire, "a");
        let answer = a.answer(&core);
        let stop = a.stop();
        let who = caller(&a.user);
        if replay {
            core.execution_answer_approval(&who, NOW, &answer, &mut wire)
                .unwrap();
            core.execution_stop_run(&who, NOW, &stop, &mut wire)
                .unwrap();
            if core
                .execution_answer_approval(&who.clone().as_manager(), NOW, &answer, &mut wire)
                .is_ok()
            {
                violations.push("manager replay");
            }
        }
        a.revoke(&core);
        if core.execution_stop_run(&who, NOW, &stop, &mut wire).is_ok() {
            violations.push(if replay { "stop replay" } else { "new stop" });
        }
        if core
            .execution_answer_approval(&who, NOW, &answer, &mut wire)
            .is_ok()
        {
            violations.push(if replay {
                "answer replay"
            } else {
                "new answer"
            });
        }
        if (wire.stops.len(), wire.answers.len()) != (replay as usize, replay as usize) {
            violations.push("delivered after revocation");
        }
    }
    assert!(violations.is_empty(), "{violations:?}");
}

fn missing_native_turn() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire::default();
    let user = user("unbound");
    let turn = ready(&mut core, &user, &mut wire);
    send(&core, &user, &mut wire, &turn.req).unwrap();
    let mut receipt = wire.receipt(0, "accepted");
    receipt.native_run_id = None;
    assert!(
        core.execution_observe_receipt(NOW, &receipt)
            .unwrap()
            .recorded
    );
    let run = run(&core, &user, &turn);
    assert!(run.native_run_id.is_none());
    let a = Live { user, turn, run };
    let who = caller(&a.user);
    let answer = a.answer(&core);
    let sent = core.execution_answer_approval(&who, NOW, &answer, &mut wire);
    let stopped = core.execution_stop_run(&who, NOW, &a.stop(), &mut wire);
    assert_eq!((wire.answers.len(), wire.stops.len()), (0, 0));
    assert!(sent.is_err() && stopped.is_err());
}
