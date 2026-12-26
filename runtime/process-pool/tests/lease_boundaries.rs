//! Only in-memory process doubles. Never invoke a program, timer or service.
use handoff::Lease;
use mock_pool::{
    Health, LaunchError, LeaseKey, ManualClock, Policy, PoolError, PoolEvent, ProcessFactory,
    ProcessHandle, ProcessPool,
};
use std::io;
use std::sync::{Arc, Barrier, Mutex};
use std::thread;

#[derive(Default)]
struct State {
    exited: bool,
    poll_error: bool,
    kills: usize,
    reaps: usize,
}

#[derive(Clone, Default)]
struct Fleet {
    children: Arc<Mutex<Vec<Arc<Mutex<State>>>>>,
    broken: bool,
}

impl Fleet {
    fn child(&self, n: usize) -> Arc<Mutex<State>> {
        self.children.lock().unwrap()[n].clone()
    }
    fn calls(&self, n: usize) -> (usize, usize) {
        let handle = self.child(n);
        let state = handle.lock().unwrap();
        (state.kills, state.reaps)
    }
}

struct Handle(u32, Arc<Mutex<State>>);
impl ProcessHandle for Handle {
    fn id(&self) -> u32 {
        self.0
    }
    fn poll_exit(&mut self) -> io::Result<Option<String>> {
        let state = self.1.lock().unwrap();
        if state.poll_error {
            return Err(io::Error::other("no exit signal"));
        }
        Ok(state.exited.then(|| "simulated crash".to_owned()))
    }
    fn kill(&mut self) -> io::Result<()> {
        self.1.lock().unwrap().kills += 1;
        Ok(())
    }
    fn reap(&mut self) -> io::Result<()> {
        self.1.lock().unwrap().reaps += 1;
        Ok(())
    }
}

impl ProcessFactory for Fleet {
    fn spawn(&mut self, _: &LeaseKey) -> Result<Box<dyn ProcessHandle>, LaunchError> {
        let state = Arc::new(Mutex::new(State {
            poll_error: self.broken,
            ..State::default()
        }));
        let mut children = self.children.lock().unwrap();
        children.push(state.clone());
        Ok(Box::new(Handle(children.len() as u32, state)))
    }
}
fn key() -> LeaseKey {
    LeaseKey::shareable("mock", "one", "fake")
}
fn fixture() -> (ProcessPool<Fleet, ManualClock>, Fleet, ManualClock) {
    let fleet = Fleet::default();
    let clock = ManualClock::new();
    let pool = ProcessPool::new(
        fleet.clone(),
        clock.clone(),
        Policy {
            max_instances: 1,
            idle_timeout_ms: 10,
        },
    );
    (pool, fleet, clock)
}

#[test]
fn wrong_generation_release_preserves_the_real_lease_and_capacity() {
    let (pool, fleet, clock) = fixture();
    let a = pool.acquire(&key()).unwrap();
    let b = pool.acquire(&key()).unwrap();
    let wrong = Lease {
        generation: a.generation + 1,
        ..a.clone()
    };
    assert_eq!(pool.release(&wrong), Err(PoolError::InvalidLease));
    pool.release(&b).unwrap();
    let valid = pool.release(&a);
    clock.advance(10);
    pool.maintain();
    let other = pool.acquire(&LeaseKey::isolated("mock", "two", "fake"));
    assert_eq!(
        (valid, pool.stats().starts, fleet.calls(0), other.is_ok()),
        (Ok(()), 2, (1, 1), true)
    );
}

#[test]
fn unrelated_lease_cannot_retire_a_live_generation() {
    let (pool, _, _) = fixture();
    let a = pool.acquire(&key()).unwrap();
    let bogus = Lease {
        id: 9999,
        ..a.clone()
    };
    assert_eq!(
        (pool.retire(&bogus), pool.health(&a)),
        (Err(PoolError::InvalidLease), Health::Ready)
    );
}

#[test]
fn unrelated_lease_cannot_clear_pending_approval_after_release() {
    let (pool, fleet, clock) = fixture();
    let a = pool.acquire(&key()).unwrap();
    pool.update_load(&a, 0, 1).unwrap();
    pool.release(&a).unwrap();
    let bogus = Lease {
        id: 9999,
        ..a.clone()
    };
    let clear = pool.update_load(&bogus, 0, 0);
    clock.advance(100);
    pool.maintain();
    assert_eq!(
        (clear, fleet.calls(0)),
        (Err(PoolError::InvalidLease), (0, 0))
    );
    pool.update_load(&a, 0, 0).unwrap();
    clock.advance(10);
    pool.maintain();
    assert_eq!(fleet.calls(0), (1, 1));
}

#[test]
fn dead_generation_allows_cleanup_but_no_new_commands() {
    let (pool, fleet, _) = fixture();
    let a = pool.acquire(&key()).unwrap();
    fleet.child(0).lock().unwrap().exited = true;
    pool.maintain();
    assert_eq!(pool.health(&a), Health::Invalid);
    assert_eq!(
        (pool.update_load(&a, 1, 1), pool.retire(&a)),
        (Err(PoolError::InvalidLease), Err(PoolError::InvalidLease))
    );
    pool.release(&a).unwrap();
    assert_eq!(fleet.calls(0), (0, 1));
}

#[test]
fn exited_process_cannot_be_reused_between_maintenance_ticks() {
    let (pool, fleet, _) = fixture();
    let a = pool.acquire(&key()).unwrap();
    fleet.child(0).lock().unwrap().exited = true;
    let next = pool.acquire(&key()).unwrap();
    assert_ne!(a.generation, next.generation);
    assert_eq!(pool.take_exit().unwrap().affected, std::slice::from_ref(&a));
    pool.maintain();
    assert!(pool.take_exit().is_none());
    assert_eq!(pool.stats().starts, 2);
    pool.release(&a).unwrap();
    pool.release(&next).unwrap();
}

#[test]
fn failed_liveness_check_never_mints_a_ready_lease() {
    let fleet = Fleet {
        broken: true,
        ..Fleet::default()
    };
    let pool = ProcessPool::new(fleet.clone(), ManualClock::new(), Policy::default());
    let outcome = pool.acquire(&key());
    assert!(
        matches!(outcome, Err(PoolError::StartFailed(_))),
        "{outcome:?}"
    );
    assert_eq!(fleet.calls(0), (1, 1));
    assert_eq!(pool.stats().instances, 0);
}

#[test]
fn concurrent_reuse_then_single_fault_wave_keeps_released_slots_out() {
    let (pool, fleet, _) = fixture();
    let barrier = Barrier::new(8);
    let leases = thread::scope(|s| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                s.spawn(|| {
                    barrier.wait();
                    pool.acquire(&key()).unwrap()
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(pool.stats().starts, 1);
    for a in &leases[..3] {
        pool.release(a).unwrap();
    }
    fleet.child(0).lock().unwrap().exited = true;
    pool.maintain();
    pool.maintain();
    let mut ids = Vec::new();
    while let Some(event) = pool.take_event() {
        if let PoolEvent::LeaseFaulted { lease, .. } = event {
            ids.push(lease.id);
        }
    }
    ids.sort();
    let mut expected: Vec<_> = leases[3..].iter().map(|l| l.id).collect();
    expected.sort();
    assert_eq!(ids, expected);
    assert_eq!(pool.take_exit().unwrap().affected.len(), 5);
    assert!(pool.take_exit().is_none());
    assert_eq!(pool.stats().starts, 1);
    for l in &leases[3..] {
        pool.release(l).unwrap();
    }
    assert_eq!(fleet.calls(0), (0, 1));
}

#[test]
fn crash_then_drop_does_not_destroy_a_reaped_handle_twice() {
    let (pool, fleet, _) = fixture();
    let _a = pool.acquire(&key()).unwrap();
    fleet.child(0).lock().unwrap().exited = true;
    pool.maintain();
    assert_eq!(fleet.calls(0), (0, 1));
    drop(pool);
    assert_eq!(fleet.calls(0), (0, 1));
}

#[test]
fn another_request_cannot_join_while_liveness_is_unknown() {
    let (pool, fleet, _) = fixture();
    let a = pool.acquire(&key()).unwrap();
    fleet.child(0).lock().unwrap().poll_error = true;
    let failed = pool.acquire(&key());
    assert!(failed.is_err(), "{failed:?}");
    assert_eq!(pool.stats().starts, 1);
    assert_eq!(fleet.calls(0), (0, 0));
    assert!(pool.take_exit().is_none());
    fleet.child(0).lock().unwrap().poll_error = false;
    let b = pool.acquire(&key()).unwrap();
    assert_eq!(a.instance, b.instance);
    pool.release(&a).unwrap();
    pool.release(&b).unwrap();
}

#[test]
fn released_owner_can_still_clear_its_own_load_after_retirement() {
    let (pool, fleet, clock) = fixture();
    let lease = pool.acquire(&key()).unwrap();
    pool.update_load(&lease, 1, 1).unwrap();
    pool.retire(&lease).unwrap();
    pool.release(&lease).unwrap();
    pool.update_load(&lease, 0, 1).unwrap();
    clock.advance(10_000);
    pool.maintain();
    assert_eq!(fleet.calls(0), (0, 0));
    pool.update_load(&lease, 0, 0).unwrap();
    assert_eq!(fleet.calls(0), (1, 1));
}

#[test]
fn old_reporter_cannot_clear_a_new_owners_pending_work() {
    let (pool, fleet, clock) = fixture();
    let a = pool.acquire(&key()).unwrap();
    pool.update_load(&a, 1, 1).unwrap();
    pool.release(&a).unwrap();
    let b = pool.acquire(&key()).unwrap();
    pool.update_load(&b, 0, 1).unwrap();
    pool.release(&b).unwrap();
    assert_eq!(pool.update_load(&a, 0, 0), Err(PoolError::InvalidLease));
    clock.advance(100);
    pool.maintain();
    assert_eq!(fleet.calls(0), (0, 0));
    pool.update_load(&b, 0, 0).unwrap();
    assert_eq!(pool.update_load(&b, 1, 1), Err(PoolError::InvalidLease));
    clock.advance(10);
    pool.maintain();
    assert_eq!(fleet.calls(0), (1, 1));
}

#[test]
fn failed_maintenance_probe_does_not_advertise_ready_or_invent_a_crash() {
    let (pool, fleet, _) = fixture();
    let lease = pool.acquire(&key()).unwrap();
    fleet.child(0).lock().unwrap().poll_error = true;
    pool.maintain();
    assert_eq!(pool.health(&lease), Health::Invalid);
    assert!(pool.take_exit().is_none());
    assert_eq!(fleet.calls(0), (0, 0));
    fleet.child(0).lock().unwrap().poll_error = false;
    pool.maintain();
    assert_eq!(pool.health(&lease), Health::Ready);
    pool.release(&lease).unwrap();
}

#[test]
fn crash_between_ticks_notifies_each_active_lease_before_replacement() {
    let (pool, fleet, _) = fixture();
    let a = pool.acquire(&key()).unwrap();
    let b = pool.acquire(&key()).unwrap();
    let done = pool.acquire(&key()).unwrap();
    pool.release(&done).unwrap();
    fleet.child(0).lock().unwrap().exited = true;
    let replacement = pool.acquire(&key()).unwrap();
    let mut affected = pool.take_exit().unwrap().affected;
    affected.sort_by_key(|lease| lease.id);
    assert_eq!(affected, [a.clone(), b.clone()]);
    assert_ne!(replacement.generation, a.generation);
    pool.maintain();
    assert!(pool.take_exit().is_none());
    pool.release(&a).unwrap();
    pool.release(&b).unwrap();
    assert_eq!(pool.health(&replacement), Health::Ready);
    pool.release(&replacement).unwrap();
}

#[test]
fn wrong_instance_and_released_lease_cannot_alter_a_live_owner() {
    let fleet = Fleet::default();
    let pool = ProcessPool::new(fleet, ManualClock::new(), Policy::default());
    let a = pool.acquire(&key()).unwrap();
    let b = pool
        .acquire(&LeaseKey::isolated("mock", "b", "fake"))
        .unwrap();
    let mixed = Lease {
        id: b.id,
        ..a.clone()
    };
    assert_eq!(pool.release(&mixed), Err(PoolError::InvalidLease));
    assert_eq!(pool.health(&mixed), Health::Invalid);
    assert_eq!(pool.instance_pid(&mixed), None);
    assert_eq!(pool.retire(&mixed), Err(PoolError::InvalidLease));
    let old = pool.acquire(&key()).unwrap();
    pool.release(&old).unwrap();
    assert_eq!(pool.update_load(&old, 0, 0), Err(PoolError::InvalidLease));
    assert_eq!(pool.retire(&old), Err(PoolError::InvalidLease));
    assert_eq!(pool.health(&a), Health::Ready);
    pool.release(&a).unwrap();
    pool.release(&b).unwrap();
}
