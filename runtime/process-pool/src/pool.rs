//! 统一进程池：实例分配、兼容复用、代次失效、健康与故障通知、安全回收。
//!
//! 边界：池独占自己创建的进程句柄与实例生命周期，不解析业务协议、
//! 不发送业务请求、不代审批、不恢复或重发任何任务。占用、在途任务与
//! 待审批计数由可信核心经 `update_load` 传入，池不自行判断业务内容。
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::{Condvar, Mutex, MutexGuard};

use handoff::{Exit, Lease};

use crate::clock::Clock;
use crate::handle::{ProcessFactory, ProcessHandle};
use crate::key::{LeaseKey, Sharing};
use crate::policy::Policy;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PoolError {
    /// 启动失败，全部等待者收到同一失败，占用槽位已清理。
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
    /// 代次已失效（崩溃、退出或租约未知）。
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
    /// 租约 id 到实例 id。
    leases: HashMap<u64, u64>,
    events: VecDeque<PoolEvent>,
    exits: VecDeque<Exit>,
    next_instance: u64,
    next_lease: u64,
    next_generation: u64,
    starts: u64,
}

impl Inner {
    fn add_lease(&mut self, instance: u64) -> Lease {
        self.next_lease += 1;
        let id = self.next_lease;
        let generation = match self.slots.get_mut(&instance) {
            Some(Slot::Running(inst)) => {
                inst.leases.insert(id);
                // 重新申请立即撤销空闲计时。
                inst.idle_since = None;
                inst.generation
            }
            _ => unreachable!("add_lease 只对运行中实例调用"),
        };
        self.leases.insert(id, instance);
        Lease {
            instance,
            generation,
            id,
        }
    }

    /// 按实例号与代次定位存活（含 Dead）实例，用于健康与负载查询。
    fn locate(&self, lease: &Lease) -> Option<u64> {
        match self.slots.get(&lease.instance) {
            Some(Slot::Running(inst)) if inst.generation == lease.generation => {
                Some(lease.instance)
            }
            _ => None,
        }
    }

    fn unindex(&mut self, instance: u64) {
        self.index.retain(|_, mapped| *mapped != instance);
    }

    fn live_instances(&self) -> usize {
        self.slots
            .values()
            .filter(|slot| match slot {
                Slot::Starting { .. } => true,
                Slot::Running(inst) => inst.state != Live::Dead,
                Slot::Failed { .. } => false,
            })
            .count()
    }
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

/// 取出实例并生成回收事件，句柄交调用方在锁外终止回收。
fn take_recycled(
    inner: &mut Inner,
    instance: u64,
    cause: RecycleCause,
) -> Option<Box<dyn ProcessHandle>> {
    inner.unindex(instance);
    match inner.slots.remove(&instance) {
        Some(Slot::Running(inst)) => {
            inner.events.push_back(PoolEvent::Recycled {
                instance,
                generation: inst.generation,
                cause,
            });
            Some(inst.handle)
        }
        _ => None,
    }
}

fn destroy(mut handle: Box<dyn ProcessHandle>) {
    let _ = handle.kill();
    let _ = handle.reap();
}

pub struct ProcessPool<F, C> {
    inner: Mutex<Inner>,
    changed: Condvar,
    factory: Mutex<F>,
    clock: C,
    policy: Policy,
}

impl<F: ProcessFactory, C: Clock> ProcessPool<F, C> {
    pub fn new(factory: F, clock: C, policy: Policy) -> Self {
        ProcessPool {
            inner: Mutex::new(Inner::default()),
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

    /// 申请一份实例使用权。相同 Shareable 键的并发申请合并为一次启动，
    /// 启动失败解除全部等待者并清理占用；Exclusive 键每次另开实例。
    pub fn acquire(&self, key: &LeaseKey) -> Result<Lease, PoolError> {
        let mut inner = self.lock();
        let starter = 'outer: loop {
            if key.sharing == Sharing::Shareable {
                if let Some(&id) = inner.index.get(key) {
                    enum Wake {
                        Wait,
                        Join,
                        Retry,
                        Fail,
                    }
                    let mut registered = false;
                    loop {
                        let wake = match inner.slots.get(&id) {
                            Some(Slot::Starting { .. }) => Wake::Wait,
                            Some(Slot::Running(inst)) if inst.state == Live::Active => Wake::Join,
                            Some(Slot::Running(_)) => Wake::Retry,
                            Some(Slot::Failed { .. }) | None => Wake::Fail,
                        };
                        match wake {
                            Wake::Wait => {
                                if !registered {
                                    if let Some(Slot::Starting { waiters, .. }) =
                                        inner.slots.get_mut(&id)
                                    {
                                        *waiters += 1;
                                    }
                                    registered = true;
                                }
                                inner = self.changed.wait(inner).unwrap_or_else(|e| e.into_inner());
                            }
                            Wake::Join => return Ok(inner.add_lease(id)),
                            Wake::Retry => continue 'outer,
                            Wake::Fail => {
                                let (reason, drained) = match inner.slots.get_mut(&id) {
                                    Some(Slot::Failed {
                                        reason,
                                        waiters_left,
                                    }) => {
                                        *waiters_left = waiters_left.saturating_sub(1);
                                        (reason.clone(), *waiters_left == 0)
                                    }
                                    _ => ("启动结果缺失".to_string(), false),
                                };
                                if drained {
                                    inner.slots.remove(&id);
                                }
                                return Err(PoolError::StartFailed(reason));
                            }
                        }
                    }
                }
            }
            if inner.live_instances() >= self.policy.max_instances {
                return Err(PoolError::Capacity {
                    limit: self.policy.max_instances,
                });
            }
            inner.next_instance += 1;
            let id = inner.next_instance;
            inner.slots.insert(id, Slot::Starting { waiters: 0 });
            if key.sharing == Sharing::Shareable {
                inner.index.insert(key.clone(), id);
            }
            break id;
        };
        drop(inner);

        let spawned = self
            .factory
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .spawn(key);

        let mut inner = self.lock();
        let failure = match spawned {
            Ok(mut handle) => {
                // 启动后立即退出的进程按启动失败处理。
                match handle.poll_exit() {
                    Ok(Some(status)) => {
                        let _ = handle.reap();
                        Some(format!("启动后进程已退出: {status}"))
                    }
                    _ => {
                        inner.next_generation += 1;
                        let generation = inner.next_generation;
                        inner.starts += 1;
                        inner.slots.insert(
                            starter,
                            Slot::Running(Instance {
                                generation,
                                handle,
                                state: Live::Active,
                                leases: HashSet::new(),
                                in_flight: 0,
                                pending_approvals: 0,
                                idle_since: None,
                            }),
                        );
                        inner.events.push_back(PoolEvent::Started {
                            instance: starter,
                            generation,
                        });
                        self.changed.notify_all();
                        return Ok(inner.add_lease(starter));
                    }
                }
            }
            Err(mut error) => {
                if let Some(partial) = error.partial.take() {
                    destroy(partial);
                }
                Some(error.reason)
            }
        };
        let reason = failure.unwrap_or_else(|| "启动失败".to_string());
        let waiters = match inner.slots.get(&starter) {
            Some(Slot::Starting { waiters, .. }) => *waiters,
            _ => 0,
        };
        if waiters > 0 {
            inner.slots.insert(
                starter,
                Slot::Failed {
                    reason: reason.clone(),
                    waiters_left: waiters,
                },
            );
        } else {
            inner.slots.remove(&starter);
        }
        inner.unindex(starter);
        inner.events.push_back(PoolEvent::StartFailed {
            key: key.clone(),
            reason: reason.clone(),
        });
        self.changed.notify_all();
        Err(PoolError::StartFailed(reason))
    }

    /// 释放一份使用权。释放 B 不影响 A；实例在零使用者、零在途、
    /// 零待审批时进入空闲计时，退役实例立即回收。
    pub fn release(&self, lease: &Lease) -> Result<(), PoolError> {
        let mut kill = None;
        {
            let mut inner = self.lock();
            let registered = inner.leases.get(&lease.id) == Some(&lease.instance);
            if !registered {
                return Err(PoolError::InvalidLease);
            }
            let Some(instance) = inner.locate(lease) else {
                inner.leases.remove(&lease.id);
                return Err(PoolError::InvalidLease);
            };
            inner.leases.remove(&lease.id);
            let now = self.clock.now_ms();
            let decision = match inner.slots.get_mut(&instance) {
                Some(Slot::Running(inst)) => {
                    inst.leases.remove(&lease.id);
                    idle_decision(inst, now)
                }
                _ => None,
            };
            match decision {
                Some(cause) => kill = take_recycled(&mut inner, instance, cause),
                None => Self::sweep_dead(&mut inner, instance),
            }
        }
        if let Some(handle) = kill {
            destroy(handle);
        }
        Ok(())
    }

    /// 实例停止接收新任务；现有使用权继续用到完成，新申请另开实例。
    pub fn retire(&self, lease: &Lease) -> Result<(), PoolError> {
        let mut kill = None;
        {
            let mut inner = self.lock();
            let Some(instance) = inner.locate(lease) else {
                return Err(PoolError::InvalidLease);
            };
            inner.unindex(instance);
            let now = self.clock.now_ms();
            let decision = match inner.slots.get_mut(&instance) {
                Some(Slot::Running(inst)) => {
                    if inst.state == Live::Active {
                        inst.state = Live::Draining;
                    }
                    idle_decision(inst, now)
                }
                _ => None,
            };
            if let Some(cause) = decision {
                kill = take_recycled(&mut inner, instance, cause);
            }
        }
        if let Some(handle) = kill {
            destroy(handle);
        }
        Ok(())
    }

    /// 调用方上报实例的在途任务与待审批计数（实例级总数，覆盖语义）。
    /// 两者都归零且无使用者时才允许空闲计时或回收。可凭同代次的
    /// 任意租约（含已释放的）上报，支持释放最后租约后清零。
    pub fn update_load(
        &self,
        lease: &Lease,
        in_flight: u32,
        pending_approvals: u32,
    ) -> Result<(), PoolError> {
        let mut kill = None;
        {
            let mut inner = self.lock();
            let Some(instance) = inner.locate(lease) else {
                return Err(PoolError::InvalidLease);
            };
            let now = self.clock.now_ms();
            let decision = match inner.slots.get_mut(&instance) {
                Some(Slot::Running(inst)) => {
                    inst.in_flight = in_flight;
                    inst.pending_approvals = pending_approvals;
                    idle_decision(inst, now)
                }
                _ => None,
            };
            match decision {
                Some(cause) => kill = take_recycled(&mut inner, instance, cause),
                None => Self::sweep_dead(&mut inner, instance),
            }
        }
        if let Some(handle) = kill {
            destroy(handle);
        }
        Ok(())
    }

    /// 周期维护：探测实例退出并逐条通知受影响租约，执行到期的
    /// 空闲回收。不会启动任何进程，也不重发任何任务。
    pub fn maintain(&self) {
        let now = self.clock.now_ms();
        let timeout = self.policy.idle_timeout_ms;
        let mut kills = Vec::new();
        {
            let mut inner = self.lock();
            let candidates: Vec<u64> = inner
                .slots
                .iter()
                .filter_map(|(&id, slot)| match slot {
                    Slot::Running(inst) if inst.state != Live::Dead => Some(id),
                    _ => None,
                })
                .collect();
            let mut faulted = Vec::new();
            for id in candidates {
                let status = match inner.slots.get_mut(&id) {
                    Some(Slot::Running(inst)) => match inst.handle.poll_exit() {
                        Ok(Some(status)) => Some(status),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(status) = status {
                    faulted.push((id, status));
                }
            }
            for (id, status) in faulted {
                let (generation, leases) = match inner.slots.get_mut(&id) {
                    Some(Slot::Running(inst)) => {
                        inst.state = Live::Dead;
                        let _ = inst.handle.reap();
                        (inst.generation, inst.leases.clone())
                    }
                    _ => continue,
                };
                inner.unindex(id);
                for &lease_id in &leases {
                    let lease = Lease {
                        instance: id,
                        generation,
                        id: lease_id,
                    };
                    inner.events.push_back(PoolEvent::LeaseFaulted {
                        lease,
                        reason: FaultReason::Exited(status.clone()),
                    });
                }
                if !leases.is_empty() {
                    inner.exits.push_back(Exit {
                        instance: id,
                        generation,
                        affected: leases
                            .iter()
                            .map(|&lease_id| Lease {
                                instance: id,
                                generation,
                                id: lease_id,
                            })
                            .collect(),
                    });
                }
                Self::sweep_dead(&mut inner, id);
            }
            let expired: Vec<u64> = inner
                .slots
                .iter()
                .filter_map(|(&id, slot)| match slot {
                    Slot::Running(inst)
                        if inst.state == Live::Active
                            && inst.leases.is_empty()
                            && inst.in_flight == 0
                            && inst.pending_approvals == 0 =>
                    {
                        match inst.idle_since {
                            Some(since) if now.saturating_sub(since) >= timeout => Some(id),
                            _ => None,
                        }
                    }
                    _ => None,
                })
                .collect();
            for id in expired {
                if let Some(handle) = take_recycled(&mut inner, id, RecycleCause::Idle) {
                    kills.push(handle);
                }
            }
        }
        for handle in kills {
            destroy(handle);
        }
    }

    fn sweep_dead(inner: &mut Inner, instance: u64) {
        let drained = matches!(
            inner.slots.get(&instance),
            Some(Slot::Running(inst)) if inst.state == Live::Dead && inst.leases.is_empty()
        );
        if drained {
            inner.slots.remove(&instance);
        }
    }

    /// 租约对应实例代次的健康状态。
    pub fn health(&self, lease: &Lease) -> Health {
        let inner = self.lock();
        match inner.locate(lease) {
            Some(instance) => match inner.slots.get(&instance) {
                Some(Slot::Running(inst)) => match inst.state {
                    Live::Active => Health::Ready,
                    Live::Draining => Health::Draining,
                    Live::Dead => Health::Invalid,
                },
                _ => Health::Invalid,
            },
            None => Health::Invalid,
        }
    }

    /// 租约对应实例的操作系统进程号，仅用于观测与残留核对。
    pub fn instance_pid(&self, lease: &Lease) -> Option<u32> {
        let inner = self.lock();
        let instance = inner.locate(lease)?;
        match inner.slots.get(&instance) {
            Some(Slot::Running(inst)) => Some(inst.handle.id()),
            _ => None,
        }
    }

    pub fn take_event(&self) -> Option<PoolEvent> {
        self.lock().events.pop_front()
    }

    /// contracts 兼容出口：按代次聚合的故障通知。
    pub fn take_exit(&self) -> Option<Exit> {
        self.lock().exits.pop_front()
    }

    pub fn stats(&self) -> PoolStats {
        let inner = self.lock();
        PoolStats {
            starts: inner.starts,
            instances: inner.live_instances(),
            waiting: inner
                .slots
                .values()
                .map(|slot| match slot {
                    Slot::Starting { waiters, .. } => *waiters,
                    _ => 0,
                })
                .sum(),
        }
    }
}

impl<F, C> Drop for ProcessPool<F, C> {
    fn drop(&mut self) {
        let slots = match self.inner.lock() {
            Ok(mut inner) => std::mem::take(&mut inner.slots),
            Err(_) => return,
        };
        for (_, slot) in slots {
            if let Slot::Running(inst) = slot {
                destroy(inst.handle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::ManualClock;
    use crate::handle::LaunchError;
    use std::io;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};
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
        // 代次立即失效，逐条通知受影响租约（已完成并释放的 lease 也在册通知）。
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
