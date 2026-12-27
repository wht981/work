//! 统一进程池：实例分配、兼容复用、代次失效、健康与故障通知、安全回收。
//!
//! 边界：池独占自己创建的进程句柄与实例生命周期，不解析业务协议、
//! 不发送业务请求、不代审批、不恢复或重发任何任务。占用、在途任务与
//! 待审批计数由可信核心经 `update_load` 传入，池不自行判断业务内容。
mod acquire;
#[cfg(unix)]
mod duplex;
#[cfg(unix)]
pub use duplex::DuplexLease;
mod leases;
mod monitor;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use handoff::{Exit, Lease};

use crate::clock::Clock;
use crate::handle::{ProcessFactory, ProcessHandle};
use crate::key::LeaseKey;
use crate::policy::Policy;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PoolError {
    /// 启动或复用前的存活核对失败。新启动失败释放占用，存活未明的旧实例保留。
    StartFailed(String),
    /// 存活实例数达到策略上限。
    Capacity { limit: usize },
    /// 租约未知、实例不符或代次已失效。
    InvalidLease,
}

impl fmt::Display for PoolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PoolError::StartFailed(reason) => write!(f, "实例启动失败: {reason}"),
            PoolError::Capacity { limit } => write!(f, "实例数达到上限 {limit}"),
            PoolError::InvalidLease => f.write_str("租约无效或代次已失效"),
        }
    }
}

impl std::error::Error for PoolError {}

/// 租约对应实例代次的健康状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Ready,
    /// 已停止接收新任务，现有使用权可继续用到完成。
    Draining,
    /// 代次已失效（崩溃、退出、探测失败或租约未知）。
    Invalid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FaultReason {
    /// 实例进程意外退出，内容为人读退出状态。
    Exited(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecycleCause {
    /// 空闲超时回收。
    Idle,
    /// 退役实例在全部使用权结束后回收。
    Retired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PoolEvent {
    Started {
        instance: u64,
        generation: u64,
    },
    StartFailed {
        key: LeaseKey,
        reason: String,
    },
    /// 崩溃逐条通知：每个受影响租约一条。
    LeaseFaulted {
        lease: Lease,
        reason: FaultReason,
    },
    Recycled {
        instance: u64,
        generation: u64,
        cause: RecycleCause,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PoolStats {
    /// 成功启动次数。
    pub starts: u64,
    /// 存活实例数（不含已死与失败残骸）。
    pub instances: usize,
    /// 正在等待在途启动结果的申请数。
    pub waiting: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Live {
    Active,
    Draining,
    Dead,
}

struct Instance {
    generation: u64,
    handle: Box<dyn ProcessHandle>,
    state: Live,
    leases: HashSet<u64>,
    // 最后一份租约释放时仍有负载，保留其上报资格至清零或再次申请。
    draining_reporter: Option<u64>,
    probe_failed: bool,
    in_flight: u32,
    pending_approvals: u32,
    idle_since: Option<u64>,
}

enum Slot {
    Starting { waiters: usize },
    Running(Instance),
    Failed { reason: String, waiters_left: usize },
}

#[derive(Default)]
struct Inner {
    slots: HashMap<u64, Slot>,
    /// 仅 Shareable 键入索引，指向 Starting 或 Active 实例。
    index: HashMap<LeaseKey, u64>,
    events: VecDeque<PoolEvent>,
    exits: VecDeque<Exit>,
    next_instance: u64,
    next_lease: u64,
    starts: u64,
}

/// 实例在零使用者、零在途、零待审批时的去向。
fn idle_decision(inst: &mut Instance, now_ms: u64) -> Option<RecycleCause> {
    let idle = inst.leases.is_empty() && inst.in_flight == 0 && inst.pending_approvals == 0;
    match (idle, inst.state) {
        (true, Live::Draining) => Some(RecycleCause::Retired),
        (true, Live::Active) => {
            if inst.idle_since.is_none() {
                inst.idle_since = Some(now_ms);
            }
            None
        }
        (false, _) => {
            inst.idle_since = None;
            None
        }
        (true, Live::Dead) => None,
    }
}

pub struct ProcessPool<F, C> {
    inner: Arc<Mutex<Inner>>,
    changed: Condvar,
    factory: Mutex<F>,
    clock: C,
    policy: Policy,
}

impl<F: ProcessFactory, C: Clock> ProcessPool<F, C> {
    pub fn new(factory: F, clock: C, policy: Policy) -> Self {
        ProcessPool {
            inner: Arc::new(Mutex::new(Inner::default())),
            changed: Condvar::new(),
            factory: Mutex::new(factory),
            clock,
            policy,
        }
    }

    pub fn policy(&self) -> Policy {
        self.policy
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Clock, Health, Lease, LeaseKey, Policy, PoolError, PoolEvent, ProcessFactory,
        ProcessHandle, ProcessPool, RecycleCause,
    };
    use crate::clock::ManualClock;
    use crate::handle::LaunchError;
    use std::collections::{HashSet, VecDeque};
    use std::io;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};
    use std::sync::{Condvar, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    #[derive(Debug, Default)]
    struct MockProc {
        exited: Option<String>,
        killed: bool,
        reaped: bool,
    }

    struct MockHandle {
        pid: u32,
        proc: Arc<Mutex<MockProc>>,
    }

    impl ProcessHandle for MockHandle {
        fn id(&self) -> u32 {
            self.pid
        }
        fn poll_exit(&mut self) -> io::Result<Option<String>> {
            Ok(self.proc.lock().unwrap().exited.clone())
        }
        fn kill(&mut self) -> io::Result<()> {
            let mut proc = self.proc.lock().unwrap();
            proc.killed = true;
            if proc.exited.is_none() {
                proc.exited = Some("killed".to_string());
            }
            Ok(())
        }
        fn reap(&mut self) -> io::Result<()> {
            self.proc.lock().unwrap().reaped = true;
            Ok(())
        }
    }

    #[derive(Default)]
    struct SpawnGate {
        entered: AtomicUsize,
        open: Mutex<bool>,
        changed: Condvar,
    }

    impl SpawnGate {
        fn enter(&self) {
            self.entered.fetch_add(1, Ordering::SeqCst);
            let mut open = self.open.lock().unwrap();
            while !*open {
                open = self.changed.wait(open).unwrap();
            }
        }
        fn open(&self) {
            *self.open.lock().unwrap() = true;
            self.changed.notify_all();
        }
        fn entered(&self) -> usize {
            self.entered.load(Ordering::SeqCst)
        }
    }

    type Procs = Arc<Mutex<Vec<Arc<Mutex<MockProc>>>>>;

    #[derive(Clone, Default)]
    struct MockFactory {
        spawned: Arc<Mutex<Vec<LeaseKey>>>,
        procs: Procs,
        failures: Arc<Mutex<VecDeque<String>>>,
        gate: Option<Arc<SpawnGate>>,
        partial_on_failure: bool,
        exit_next: Arc<AtomicBool>,
        next_pid: Arc<AtomicU32>,
    }

    impl MockFactory {
        fn spawn_count(&self) -> usize {
            self.spawned.lock().unwrap().len()
        }
        fn fail_next(&self, reason: &str) {
            self.failures.lock().unwrap().push_back(reason.to_string());
        }
        fn exit_proc(&self, index: usize, status: &str) {
            self.procs.lock().unwrap()[index].lock().unwrap().exited = Some(status.to_string());
        }
        fn exit_proc_on_next(&self) {
            self.exit_next.store(true, Ordering::SeqCst);
        }
        fn proc_state(&self, index: usize) -> (bool, bool) {
            let proc = self.procs.lock().unwrap()[index].clone();
            let proc = proc.lock().unwrap();
            (proc.killed, proc.reaped)
        }
    }

    impl ProcessFactory for MockFactory {
        fn spawn(&mut self, key: &LeaseKey) -> Result<Box<dyn ProcessHandle>, LaunchError> {
            self.spawned.lock().unwrap().push(key.clone());
            if let Some(gate) = &self.gate {
                gate.enter();
            }
            let pid = self.next_pid.fetch_add(1, Ordering::SeqCst) + 1000;
            if let Some(reason) = self.failures.lock().unwrap().pop_front() {
                let partial = if self.partial_on_failure {
                    let proc = Arc::new(Mutex::new(MockProc::default()));
                    self.procs.lock().unwrap().push(proc.clone());
                    Some(Box::new(MockHandle { pid, proc }) as Box<dyn ProcessHandle>)
                } else {
                    None
                };
                return Err(LaunchError { reason, partial });
            }
            let proc = Arc::new(Mutex::new(MockProc::default()));
            if self.exit_next.swap(false, Ordering::SeqCst) {
                proc.lock().unwrap().exited = Some("exit code: 1".to_string());
            }
            self.procs.lock().unwrap().push(proc.clone());
            Ok(Box::new(MockHandle { pid, proc }))
        }
    }

    fn key(profile: &str) -> LeaseKey {
        LeaseKey::shareable("acct", profile, "/bin/false")
    }

    fn pool(factory: MockFactory) -> (ProcessPool<MockFactory, ManualClock>, ManualClock) {
        let clock = ManualClock::new();
        (
            ProcessPool::new(factory, clock.clone(), Policy::default()),
            clock,
        )
    }

    fn spin_until(deadline_ms: u64, mut f: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(deadline_ms) {
            if f() {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        f()
    }

    fn drain_events<F, C>(pool: &ProcessPool<F, C>) -> Vec<PoolEvent>
    where
        F: ProcessFactory,
        C: Clock,
    {
        let mut events = Vec::new();
        while let Some(event) = pool.take_event() {
            events.push(event);
        }
        events
    }

    #[test]
    fn concurrent_same_key_starts_once() {
        let gate = Arc::new(SpawnGate::default());
        let factory = MockFactory {
            gate: Some(gate.clone()),
            ..MockFactory::default()
        };
        let (pool, _clock) = pool(factory.clone());
        let key = key("p1");
        let barrier = Arc::new(Barrier::new(4));
        let leases = thread::scope(|scope| {
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    let barrier = barrier.clone();
                    let pool = &pool;
                    let key = &key;
                    scope.spawn(move || {
                        barrier.wait();
                        pool.acquire(key)
                    })
                })
                .collect();
            assert!(spin_until(2_000, || gate.entered() == 1));
            assert!(spin_until(2_000, || pool.stats().waiting == 3));
            assert_eq!(factory.spawn_count(), 1);
            gate.open();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(pool.stats().starts, 1);
        assert_eq!(pool.stats().instances, 1);
        let first = leases[0].as_ref().unwrap();
        for lease in &leases[1..] {
            let lease = lease.as_ref().unwrap();
            assert_eq!(lease.instance, first.instance);
            assert_eq!(lease.generation, first.generation);
        }
        let ids: HashSet<u64> = leases.iter().map(|l| l.as_ref().unwrap().id).collect();
        assert_eq!(ids.len(), 4);
        for lease in &leases {
            pool.release(lease.as_ref().unwrap()).unwrap();
        }
    }

    #[test]
    fn start_failure_releases_all_waiters_and_cleans_up() {
        let gate = Arc::new(SpawnGate::default());
        let factory = MockFactory {
            gate: Some(gate.clone()),
            ..MockFactory::default()
        };
        factory.fail_next("boom");
        let (pool, _clock) = pool(factory.clone());
        let key = key("p1");
        let barrier = Arc::new(Barrier::new(4));
        let results = thread::scope(|scope| {
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    let barrier = barrier.clone();
                    let pool = &pool;
                    let key = &key;
                    scope.spawn(move || {
                        barrier.wait();
                        pool.acquire(key)
                    })
                })
                .collect();
            assert!(spin_until(2_000, || gate.entered() == 1));
            assert!(spin_until(2_000, || pool.stats().waiting == 3));
            gate.open();
            handles
                .into_iter()
                .map(|h| h.join().unwrap())
                .collect::<Vec<_>>()
        });
        for result in &results {
            assert_eq!(
                result.as_ref().unwrap_err(),
                &PoolError::StartFailed("boom".to_string())
            );
        }
        assert_eq!(pool.stats().instances, 0);
        assert_eq!(pool.stats().waiting, 0);
        assert_eq!(pool.stats().starts, 0);
        let events = drain_events(&pool);
        assert!(matches!(
            events.as_slice(),
            [PoolEvent::StartFailed { ref reason, .. }] if reason == "boom"
        ));
        // 失败不泄漏占用槽位：修复工厂后可正常申请。
        let lease = pool.acquire(&key).unwrap();
        assert_eq!(pool.stats().starts, 1);
        pool.release(&lease).unwrap();
    }

    #[test]
    fn start_failure_kills_partial_handle() {
        let factory = MockFactory {
            partial_on_failure: true,
            ..MockFactory::default()
        };
        factory.fail_next("half");
        let (pool, _clock) = pool(factory.clone());
        let result = pool.acquire(&key("p1"));
        assert_eq!(
            result.unwrap_err(),
            PoolError::StartFailed("half".to_string())
        );
        assert_eq!(factory.proc_state(0), (true, true));
        assert_eq!(pool.stats().instances, 0);
    }

    #[test]
    fn immediate_exit_after_spawn_counts_as_start_failure() {
        let factory = MockFactory::default();
        let (pool, _clock) = pool(factory.clone());
        // 工厂返回的句柄已退出：acquire 内的快速探测按失败处理。
        factory.exit_proc_on_next();
        let result = pool.acquire(&key("p1"));
        assert!(matches!(result, Err(PoolError::StartFailed(_))));
        assert_eq!(pool.stats().instances, 0);
        assert_eq!(pool.stats().starts, 0);
        assert_eq!(factory.proc_state(0), (false, true));
    }

    #[test]
    fn incompatible_keys_get_separate_instances() {
        let factory = MockFactory::default();
        let clock = ManualClock::new();
        let pool = ProcessPool::new(
            factory,
            clock,
            Policy {
                max_instances: 8,
                ..Policy::default()
            },
        );
        let base = key("p1");
        let by_profile = key("p2");
        let mut by_protocol = base.clone();
        by_protocol.protocol = "app-server-v2".to_string();
        let mut by_args = base.clone();
        by_args.args = vec!["--sandbox".to_string()];
        let mut by_env = base.clone();
        by_env.env = vec![("A".to_string(), "1".to_string())];
        let mut by_work_dir = base.clone();
        by_work_dir.work_dir = "/tmp".to_string();
        let keys = [base, by_profile, by_protocol, by_args, by_env, by_work_dir];
        let mut instances = HashSet::new();
        for key in &keys {
            let lease = pool.acquire(key).unwrap();
            assert!(instances.insert(lease.instance));
            pool.release(&lease).unwrap();
        }
        assert_eq!(pool.stats().starts, 6);
    }

    #[test]
    fn unverifiable_keys_never_share() {
        let factory = MockFactory::default();
        let (pool, _clock) = pool(factory);
        let isolated = LeaseKey::isolated("acct", "unknown-profile", "/bin/false");
        let a = pool.acquire(&isolated).unwrap();
        let b = pool.acquire(&isolated).unwrap();
        assert_ne!(a.instance, b.instance);
        assert_eq!(pool.stats().starts, 2);
        // 共享键与独占键字段相同也不混用。
        let shareable = LeaseKey::shareable("acct", "unknown-profile", "/bin/false");
        let c = pool.acquire(&shareable).unwrap();
        assert_ne!(c.instance, a.instance);
        assert_ne!(c.instance, b.instance);
        pool.release(&a).unwrap();
        pool.release(&b).unwrap();
        pool.release(&c).unwrap();
    }

    #[test]
    fn release_b_keeps_a() {
        let factory = MockFactory::default();
        let (pool, _clock) = pool(factory.clone());
        let a = pool.acquire(&key("p1")).unwrap();
        let b = pool.acquire(&key("p1")).unwrap();
        assert_eq!(a.instance, b.instance);
        pool.release(&b).unwrap();
        assert_eq!(pool.health(&a), Health::Ready);
        assert_eq!(pool.stats().instances, 1);
        assert_eq!(factory.proc_state(0), (false, false));
        pool.release(&a).unwrap();
    }

    #[test]
    fn retire_drains_old_instance_and_opens_new_one() {
        let factory = MockFactory::default();
        let (pool, _clock) = pool(factory.clone());
        let a = pool.acquire(&key("p1")).unwrap();
        pool.update_load(&a, 1, 1).unwrap();
        pool.retire(&a).unwrap();
        assert_eq!(pool.health(&a), Health::Draining);
        // 新申请另开实例，旧实例不接收新任务。
        let b = pool.acquire(&key("p1")).unwrap();
        assert_ne!(b.instance, a.instance);
        assert_eq!(pool.stats().starts, 2);
        // 在途与待审批未清零时，释放最后租约也不回收。
        pool.release(&a).unwrap();
        assert_eq!(pool.stats().instances, 2);
        assert_eq!(factory.proc_state(0), (false, false));
        // 调用方清零后旧实例立即回收，新实例不受影响。
        pool.update_load(&a, 0, 0).unwrap();
        assert_eq!(factory.proc_state(0), (true, true));
        assert_eq!(pool.health(&b), Health::Ready);
        let events = drain_events(&pool);
        assert!(events.iter().any(|e| matches!(
            e,
            PoolEvent::Recycled { instance, cause: RecycleCause::Retired, .. } if *instance == a.instance
        )));
        pool.release(&b).unwrap();
    }

    #[test]
    fn idle_recycle_waits_for_zero_load_and_timeout() {
        let factory = MockFactory::default();
        let (pool, clock) = pool(factory.clone());
        let lease = pool.acquire(&key("p1")).unwrap();
        pool.release(&lease).unwrap();
        // 空闲但未超时。
        clock.advance(29_999);
        pool.maintain();
        assert_eq!(pool.stats().instances, 1);
        assert_eq!(factory.proc_state(0), (false, false));
        // 超时回收。
        clock.advance(1);
        pool.maintain();
        assert_eq!(pool.stats().instances, 0);
        assert_eq!(factory.proc_state(0), (true, true));
        let events = drain_events(&pool);
        assert!(events.iter().any(|e| matches!(
            e,
            PoolEvent::Recycled {
                cause: RecycleCause::Idle,
                ..
            }
        )));
    }

    #[test]
    fn in_flight_or_pending_blocks_recycle() {
        let factory = MockFactory::default();
        let (pool, clock) = pool(factory.clone());
        let lease = pool.acquire(&key("p1")).unwrap();
        pool.update_load(&lease, 1, 0).unwrap();
        pool.release(&lease).unwrap();
        clock.advance(60_000);
        pool.maintain();
        assert_eq!(pool.stats().instances, 1);
        assert_eq!(factory.proc_state(0), (false, false));
        pool.update_load(&lease, 0, 1).unwrap();
        clock.advance(60_000);
        pool.maintain();
        assert_eq!(pool.stats().instances, 1);
        pool.update_load(&lease, 0, 0).unwrap();
        clock.advance(30_000);
        pool.maintain();
        assert_eq!(pool.stats().instances, 0);
        assert_eq!(factory.proc_state(0), (true, true));
    }

    #[test]
    fn reacquire_cancels_idle_timer() {
        let factory = MockFactory::default();
        let (pool, clock) = pool(factory.clone());
        let first = pool.acquire(&key("p1")).unwrap();
        pool.release(&first).unwrap();
        clock.advance(29_999);
        // 重新申请撤销定时回收并复用原实例。
        let second = pool.acquire(&key("p1")).unwrap();
        assert_eq!(second.instance, first.instance);
        assert_eq!(second.generation, first.generation);
        assert_eq!(pool.stats().starts, 1);
        pool.release(&second).unwrap();
        // 原截止点不再触发回收，计时从本次释放重算。
        clock.advance(1);
        pool.maintain();
        assert_eq!(pool.stats().instances, 1);
        clock.advance(29_999);
        pool.maintain();
        assert_eq!(pool.stats().instances, 0);
    }

    #[test]
    fn crash_faults_each_lease_and_never_restarts() {
        let factory = MockFactory::default();
        let (pool, _clock) = pool(factory.clone());
        let a = pool.acquire(&key("p1")).unwrap();
        let b = pool.acquire(&key("p1")).unwrap();
        let done = pool.acquire(&key("p1")).unwrap();
        pool.release(&done).unwrap();
        assert_eq!(pool.stats().starts, 1);
        factory.exit_proc(0, "exit code: 101");
        pool.maintain();
        // 代次立即失效，逐条通知受影响租约（排除已完成并释放的租约）。
        assert_eq!(pool.health(&a), Health::Invalid);
        assert_eq!(pool.health(&b), Health::Invalid);
        let events = drain_events(&pool);
        let faulted: HashSet<u64> = events
            .iter()
            .filter_map(|e| match e {
                PoolEvent::LeaseFaulted { lease, .. } => Some(lease.id),
                _ => None,
            })
            .collect();
        assert_eq!(faulted, HashSet::from([a.id, b.id]));
        // contracts 出口按代次聚合。
        let exit = pool.take_exit().unwrap();
        assert_eq!(exit.instance, a.instance);
        assert_eq!(exit.generation, a.generation);
        let affected: HashSet<u64> = exit.affected.iter().map(|l| l.id).collect();
        assert_eq!(affected, HashSet::from([a.id, b.id]));
        // 不重启、不补发。
        assert_eq!(pool.stats().starts, 1);
        assert_eq!(factory.spawn_count(), 1);
        // 释放故障租约正常清理。
        pool.release(&a).unwrap();
        pool.release(&b).unwrap();
        assert_eq!(pool.stats().instances, 0);
        // 新申请得到新代次新实例。
        let next = pool.acquire(&key("p1")).unwrap();
        assert_ne!(next.instance, a.instance);
        assert_ne!(next.generation, a.generation);
        pool.release(&next).unwrap();
    }

    #[test]
    fn capacity_limit_rejects_and_recovers() {
        let factory = MockFactory::default();
        let clock = ManualClock::new();
        let pool = ProcessPool::new(
            factory,
            clock.clone(),
            Policy {
                max_instances: 2,
                idle_timeout_ms: 30_000,
            },
        );
        let a = pool
            .acquire(&LeaseKey::isolated("acct", "a", "/bin/false"))
            .unwrap();
        let b = pool
            .acquire(&LeaseKey::isolated("acct", "b", "/bin/false"))
            .unwrap();
        let blocked = pool.acquire(&LeaseKey::isolated("acct", "c", "/bin/false"));
        assert_eq!(blocked.unwrap_err(), PoolError::Capacity { limit: 2 });
        // 回收一个后恢复可分配。
        pool.release(&a).unwrap();
        clock.advance(30_000);
        pool.maintain();
        let c = pool
            .acquire(&LeaseKey::isolated("acct", "c", "/bin/false"))
            .unwrap();
        assert_eq!(pool.stats().instances, 2);
        pool.release(&b).unwrap();
        pool.release(&c).unwrap();
    }

    #[test]
    fn no_acquire_means_zero_processes() {
        let factory = MockFactory::default();
        let (pool, clock) = pool(factory.clone());
        clock.advance(1_000_000);
        pool.maintain();
        assert_eq!(factory.spawn_count(), 0);
        assert_eq!(pool.stats().starts, 0);
        drop(pool);
        assert_eq!(factory.spawn_count(), 0);
    }

    #[test]
    fn stale_or_unknown_leases_are_rejected() {
        let factory = MockFactory::default();
        let (pool, _clock) = pool(factory);
        let lease = pool.acquire(&key("p1")).unwrap();
        let fake = Lease {
            instance: 999,
            generation: 1,
            id: 999,
        };
        assert_eq!(pool.release(&fake), Err(PoolError::InvalidLease));
        assert_eq!(pool.retire(&fake), Err(PoolError::InvalidLease));
        assert_eq!(pool.update_load(&fake, 0, 0), Err(PoolError::InvalidLease));
        assert_eq!(pool.health(&fake), Health::Invalid);
        pool.release(&lease).unwrap();
        // 重复释放报错。
        assert_eq!(pool.release(&lease), Err(PoolError::InvalidLease));
    }

    #[test]
    fn handoff_port_round_trip() {
        use handoff::{Config, Pool};
        let factory = MockFactory::default();
        let (mut pool, _clock) = pool(factory);
        let config = Config {
            account: "acct".into(),
            profile: "p1".into(),
            launch: "fixture-v1".into(),
        };
        let lease = Pool::acquire(&mut pool, config.clone()).unwrap();
        assert_eq!(pool.stats().starts, 1);
        assert!(Pool::take_exit(&mut pool).is_none());
        Pool::release(&mut pool, &lease);
        // 同配置复用同实例。
        let again = Pool::acquire(&mut pool, config).unwrap();
        assert_eq!(again.instance, lease.instance);
        Pool::release(&mut pool, &again);
    }
}
