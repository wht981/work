//! Only the test harness restarts. Every simulated service has the same PID.
use handoff::Lease;
use mock_pool::{
    Health, LaunchError, LeaseKey, ManualClock, Policy, PoolError, ProcessFactory, ProcessHandle,
    ProcessPool,
};
use std::{
    env, io,
    process::Command,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
struct Child(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    exited: bool,
    uncertain: bool,
    polls: usize,
    kills: usize,
    reaps: usize,
}

impl ProcessHandle for Child {
    fn id(&self) -> u32 {
        42
    }
    fn poll_exit(&mut self) -> io::Result<Option<String>> {
        let mut state = self.0.lock().unwrap();
        state.polls += 1;
        if state.uncertain {
            return Err(io::Error::other("no status"));
        }
        Ok(state.exited.then(|| "exit".into()))
    }
    fn kill(&mut self) -> io::Result<()> {
        self.0.lock().unwrap().kills += 1;
        Ok(())
    }
    fn reap(&mut self) -> io::Result<()> {
        self.0.lock().unwrap().reaps += 1;
        Ok(())
    }
}

struct Factory(Child);

impl ProcessFactory for Factory {
    fn spawn(&mut self, _: &LeaseKey) -> Result<Box<dyn ProcessHandle>, LaunchError> {
        Ok(Box::new(std::mem::take(&mut self.0)))
    }
}

fn service() -> (ProcessPool<Factory, ManualClock>, Child, Lease) {
    let child = Child::default();
    let pool = ProcessPool::new(
        Factory(child.clone()),
        ManualClock::new(),
        Policy::default(),
    );
    let lease = pool
        .acquire(&LeaseKey::shareable("local", "a", "fixture"))
        .unwrap();
    (pool, child, lease)
}

#[test]
fn exit_between_ticks_invalidates_each_lease_entry_point() {
    for first in ["health", "pid", "retire", "load"] {
        let (pool, child, old) = service();
        pool.update_load(&old, 1, 1).unwrap();
        child.0.lock().unwrap().exited = true;
        match first {
            "health" => assert_eq!(pool.health(&old), Health::Invalid),
            "pid" => assert_eq!(pool.instance_pid(&old), None),
            "retire" => assert_eq!(pool.retire(&old), Err(PoolError::InvalidLease)),
            _ => assert_eq!(pool.update_load(&old, 0, 0), Err(PoolError::InvalidLease)),
        }
        let exit = pool.take_exit().unwrap();
        assert_eq!(
            (exit.instance, exit.generation),
            (old.instance, old.generation)
        );
        assert_eq!(exit.affected, std::slice::from_ref(&old));
        pool.maintain();
        pool.release(&old).unwrap();
        assert!(pool.take_exit().is_none());
        let state = child.0.lock().unwrap();
        assert_eq!((state.kills, state.reaps), (0, 1));
    }
}

#[test]
fn uncertain_probe_does_not_publish_a_pid_or_claim_an_exit() {
    let (pool, child, lease) = service();
    child.0.lock().unwrap().uncertain = true;
    assert_eq!(pool.instance_pid(&lease), None);
    assert_eq!(pool.health(&lease), Health::Invalid);
    assert!(pool.retire(&lease).is_err());
    assert!(pool.take_exit().is_none());
    child.0.lock().unwrap().uncertain = false;
    assert_eq!(pool.health(&lease), Health::Ready);
    assert_eq!(pool.instance_pid(&lease), Some(42));
    assert_eq!(pool.stats().starts, 1);
    pool.release(&lease).unwrap();
}

#[test]
fn host_restart_does_not_restore_the_previous_hosts_lease() {
    const MODE: &str = "WORK_W6_CHILD";
    if let Ok(mode) = env::var(MODE) {
        let (pool, child, live) = service();
        assert_eq!(
            (live.instance, live.id, pool.instance_pid(&live)),
            (1, 1, Some(42))
        );
        if mode == "first" {
            child.0.lock().unwrap().exited = true;
            pool.maintain();
            let old = pool.take_exit().unwrap().affected.pop().unwrap();
            println!("old-generation {}", old.generation);
        } else {
            let old = Lease {
                generation: mode.parse().unwrap(),
                ..live.clone()
            };
            let before = child.0.lock().unwrap().polls;
            assert_eq!(pool.health(&old), Health::Invalid);
            assert_eq!(pool.instance_pid(&old), None);
            assert_eq!(pool.retire(&old), Err(PoolError::InvalidLease));
            assert_eq!(pool.update_load(&old, 1, 1), Err(PoolError::InvalidLease));
            assert_eq!(pool.release(&old), Err(PoolError::InvalidLease));
            assert_eq!(child.0.lock().unwrap().polls, before);
            assert_eq!(pool.health(&live), Health::Ready);
            assert!(pool.take_exit().is_none());
        }
        pool.release(&live).unwrap();
        return;
    }

    // Two separate hosts both start with empty slot and lease counters.
    let run = |mode: &str| {
        let out = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "host_restart_does_not_restore_the_previous_hosts_lease",
                "--nocapture",
            ])
            .env(MODE, mode)
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        stdout
    };
    let first = run("first");
    run(first
        .lines()
        .find_map(|s| s.strip_prefix("old-generation "))
        .unwrap());
}

#[test]
fn failed_probe_does_not_recycle_an_idle_unconfirmed_handle() {
    let child = Child::default();
    let clock = ManualClock::new();
    let pool = ProcessPool::new(Factory(child.clone()), clock.clone(), Policy::default());
    let lease = pool
        .acquire(&LeaseKey::shareable("local", "a", "fixture"))
        .unwrap();
    pool.release(&lease).unwrap();
    clock.advance(pool.policy().idle_timeout_ms);
    child.0.lock().unwrap().uncertain = true;
    pool.maintain();
    assert_eq!(pool.stats().instances, 1);
    assert_eq!(child.0.lock().unwrap().kills, 0);
    assert!(pool.take_exit().is_none());
    child.0.lock().unwrap().uncertain = false;
    pool.maintain();
    assert_eq!(pool.stats().instances, 0);
    let state = child.0.lock().unwrap();
    assert_eq!((state.kills, state.reaps), (1, 1));
}
