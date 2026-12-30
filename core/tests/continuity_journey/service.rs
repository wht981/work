use super::{
    fixture::*,
    ports::{Lookup, Wire},
};
use handoff::api::{
    code,
    execution::{AnswerRunApproval, ReconcileRun, StopRun},
};
use mock_pool::{
    Health, LaunchError, LeaseKey, ManualClock, Policy, ProcessFactory, ProcessHandle, ProcessPool,
};
use records::{
    chat::{AttemptState, SendVerdict},
    dispatch::RunApprovalObservation,
};
use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

#[derive(Clone, Default)]
struct Process(Arc<AtomicBool>);
impl ProcessHandle for Process {
    fn id(&self) -> u32 {
        71
    }
    fn poll_exit(&mut self) -> io::Result<Option<String>> {
        Ok(self
            .0
            .load(Ordering::SeqCst)
            .then(|| "fixture exited".into()))
    }
    fn kill(&mut self) -> io::Result<()> {
        self.0.store(true, Ordering::SeqCst);
        Ok(())
    }
    fn reap(&mut self) -> io::Result<()> {
        Ok(())
    }
}
struct Factory(Process);
impl ProcessFactory for Factory {
    fn spawn(&mut self, _: &LeaseKey) -> Result<Box<dyn ProcessHandle>, LaunchError> {
        Ok(Box::new(std::mem::take(&mut self.0)))
    }
}

// The pool observes a synthetic PID. Only Core knows which route can still be queried.
#[test]
fn w8_s08_normal() {
    let db = Scratch::new();
    let s = user("local");
    let mut wire = Wire::default();
    let mut core = db.open();
    let t = ready(&mut core, &s, &mut wire);
    let first = Process::default();
    let pool = ProcessPool::new(
        Factory(first.clone()),
        ManualClock::new(),
        Policy::default(),
    );
    let key = LeaseKey::shareable(s.account_id(), s.profile_id(), "synthetic");
    let old = pool.acquire(&key).unwrap();
    assert_eq!(pool.instance_pid(&old), Some(71));
    let unknown = send(&core, &s, &mut wire, &t.req).unwrap();
    assert_eq!(unknown, SendVerdict::Attempt(AttemptState::Unknown));
    let original = run(&core, &s, &t);
    drop(core);
    first.0.store(true, Ordering::SeqCst);
    pool.maintain();
    assert!(pool.take_exit().is_some());
    let next = pool.acquire(&key).unwrap();
    assert_ne!(old, next);
    assert_eq!(pool.instance_pid(&next), Some(71));
    assert_eq!(pool.health(&old), Health::Invalid);
    assert!(pool.retire(&old).is_err());
    assert_eq!(pool.health(&next), Health::Ready);
    let core = db.open();
    let mut lookup = Lookup::default();
    let q = ReconcileRun {
        request_id: "check".into(),
        run_id: original.id.clone(),
        expected_revision: original.revision,
    };
    for queried in [true, false] {
        let view = core
            .execution_reconcile_run(&caller(&s), NOW, &q, &mut lookup)
            .unwrap();
        assert_eq!(view.queried, queried);
        assert_eq!(view.run, original);
    }
    assert_eq!(lookup.calls.len(), 1);
    let call = &lookup.calls[0];
    assert_eq!(call.run_id, original.id);
    assert_eq!(call.grant_id, original.grant_id);
    assert_eq!(call.route_ref, t.route.id);
    assert_eq!(send(&core, &s, &mut wire, &t.req).unwrap(), unknown);
    assert_eq!(wire.counts(), [1; 4]);
    assert_eq!(
        db.count("SELECT count(*) FROM dispatch_run WHERE writer_held=1"),
        1
    );
    pool.release(&next).unwrap();
}

#[test]
fn w8_s08_reject() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire::default();
    let s = user("old");
    let t = ready(&mut core, &s, &mut wire);
    send(&core, &s, &mut wire, &t.req).unwrap();
    let unknown = run(&core, &s, &t);
    let other = user("pending");
    let u = ready(&mut core, &other, &mut wire);
    wire.acknowledge = true;
    send(&core, &other, &mut wire, &u.req).unwrap();
    let accepted = run(&core, &other, &u);
    let pending = core
        .execution_record_run_approval(
            NOW,
            &RunApprovalObservation {
                run_id: accepted.id.clone(),
                scope_id: accepted.scope_id.clone(),
                route_id: u.route.id.clone(),
                generation: u.obs.generation,
                item_id: "i".into(),
                native_approval_id: "7".into(),
                expires_at: EXP.into(),
            },
        )
        .unwrap();
    for target in [&u, &t] {
        assert_eq!(
            core.execution_advance_route_generation(&target.route.id)
                .unwrap(),
            target.obs.generation + 1
        );
    }
    drop(core);
    let core = db.open();
    let answer = AnswerRunApproval {
        approval_id: pending.id,
        expected_revision: pending.revision,
        decision: "deny".into(),
        request_id: "old-answer".into(),
    };
    let stop = StopRun {
        run_id: accepted.id.clone(),
        request_id: "old-stop".into(),
        expected_revision: accepted.revision,
    };
    let who = caller(&other);
    assert_eq!(
        core.execution_answer_approval(&who, NOW, &answer, &mut wire)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(
        core.execution_stop_run(&who, NOW, &stop, &mut wire)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    let mut lookup = Lookup {
        reply: Some(wire.receipt(0, "accepted")),
        ..Default::default()
    };
    let check = ReconcileRun {
        request_id: "old-route".into(),
        run_id: unknown.id.clone(),
        expected_revision: unknown.revision,
    };
    assert_eq!(
        core.execution_reconcile_run(&caller(&s), NOW, &check, &mut lookup)
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
    assert!(lookup.calls.is_empty() && wire.answers.is_empty() && wire.stops.is_empty());
    assert_eq!(wire.counts(), [2; 4]);
    assert_eq!(run(&core, &s, &t), unknown);
    assert_eq!(run(&core, &other, &u), accepted);
    assert_eq!(
        db.count("SELECT count(*) FROM dispatch_run WHERE writer_held=1"),
        2
    );

    let first = Process::default();
    let key = LeaseKey::shareable(s.account_id(), s.profile_id(), "synthetic");
    let pool = ProcessPool::new(
        Factory(first.clone()),
        ManualClock::new(),
        Policy::default(),
    );
    let old = pool.acquire(&key).unwrap();
    assert_eq!(pool.health(&old), Health::Ready);
    first.0.store(true, Ordering::SeqCst);
    // No maintenance tick yet. The lease can no longer authorize access.
    assert_eq!(pool.health(&old), Health::Invalid);
    let new_pool = ProcessPool::new(
        Factory(Process::default()),
        ManualClock::new(),
        Policy::default(),
    );
    let new = new_pool.acquire(&key).unwrap();
    assert_eq!(new_pool.health(&old), Health::Invalid);
    assert!(new_pool.release(&old).is_err());
    assert_eq!(new_pool.health(&new), Health::Ready);
    new_pool.release(&new).unwrap();
}
