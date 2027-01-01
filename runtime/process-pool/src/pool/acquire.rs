//! 同配置一次启动。申请者在同一把锁下核对活性、签出使用权。
use super::monitor::destroy;
use super::{
    Clock, Inner, Instance, Lease, LeaseKey, Live, PoolError, PoolEvent, ProcessFactory,
    ProcessHandle, ProcessPool, Slot,
};
use crate::key::Sharing;
use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

// 同宿主的池共享递增序列。重开宿主后槽号、租约号和 PID 均可能复用，
// 每次启动独立选取序列起点，避免固定从 1 开始。代次只隔离实例，
// 不能证明授权或用于从磁盘重建租约。
fn next_generation() -> u64 {
    static NEXT: OnceLock<AtomicU64> = OnceLock::new();
    NEXT.get_or_init(|| {
        let seed = RandomState::new().hash_one(std::process::id());
        AtomicU64::new(1 + (seed >> 1))
    })
    .fetch_add(1, Ordering::Relaxed)
}

impl<F: ProcessFactory, C: Clock> ProcessPool<F, C> {
    /// 兼容键只指向启动中或可接单的实例，独占键不入索引。
    pub fn acquire(&self, key: &LeaseKey) -> Result<Lease, PoolError> {
        let key = &key.clone().normalized();
        let mut inner = self.lock();
        while let Some(&id) = inner.index.get(key) {
            if let Some(Slot::Starting { waiters }) = inner.slots.get_mut(&id) {
                *waiters += 1;
                inner = self
                    .changed
                    .wait_while(inner, |state| {
                        matches!(state.slots.get(&id), Some(Slot::Starting { .. }))
                    })
                    .unwrap_or_else(|e| e.into_inner());
            }
            match inner.slots.get_mut(&id) {
                Some(Slot::Failed {
                    reason,
                    waiters_left,
                }) => {
                    let failure = PoolError::StartFailed(reason.clone());
                    *waiters_left -= 1;
                    if *waiters_left == 0 {
                        inner.slots.remove(&id);
                    }
                    return Err(failure);
                }
                Some(Slot::Running(inst)) if inst.state == Live::Active => {}
                // 唤醒前原实例已被退役或回收，重新查兼容索引。
                _ => continue,
            }
            // 两次维护之间也可能退出。一次探测失败不能当作确认退出。
            if !inner.check_running(id)? {
                continue;
            }
            #[cfg(unix)]
            if inner.closed_for_reuse(id)? {
                if let Some(handle) = inner.disconnect(id) {
                    drop(inner);
                    destroy(handle);
                    inner = self.lock();
                }
                continue;
            }
            return Ok(inner.add_lease(id));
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
        drop(inner);
        let result = self.launch(key);
        let mut inner = self.lock();
        let lease = match result {
            Ok(handle) => Ok(inner.started(id, handle)),
            Err(reason) => Err(inner.failed(id, key, reason)),
        };
        self.changed.notify_all();
        lease
    }

    /// 首次探测和失败清理在池锁之外，清理完成前仍占用启动槽。
    fn launch(&self, key: &LeaseKey) -> Result<Box<dyn ProcessHandle>, String> {
        let result = self
            .factory
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .spawn(key);
        let mut handle = result.map_err(|mut error| {
            if let Some(partial) = error.partial.take() {
                destroy(partial);
            }
            error.reason
        })?;
        match handle.poll_exit() {
            Ok(None) => Ok(handle),
            Ok(Some(status)) => {
                let _ = handle.reap();
                Err(format!("启动后进程已退出: {status}"))
            }
            Err(error) => {
                destroy(handle);
                Err(format!("启动时无法确认进程状态: {error}"))
            }
        }
    }
}

impl Inner {
    fn started(&mut self, instance: u64, handle: Box<dyn ProcessHandle>) -> Lease {
        let generation = next_generation();
        self.starts += 1;
        self.slots.insert(
            instance,
            Slot::Running(Instance {
                generation,
                handle,
                state: Live::Active,
                leases: HashSet::new(),
                draining_reporter: None,
                probe_failed: false,
                in_flight: 0,
                pending_approvals: 0,
                idle_since: None,
            }),
        );
        self.events.push_back(PoolEvent::Started {
            instance,
            generation,
        });
        self.add_lease(instance)
    }

    fn failed(&mut self, id: u64, key: &LeaseKey, reason: String) -> PoolError {
        if let Some(Slot::Starting { waiters }) = self.slots.remove(&id) {
            if waiters > 0 {
                self.slots.insert(
                    id,
                    Slot::Failed {
                        reason: reason.clone(),
                        waiters_left: waiters,
                    },
                );
            }
        }
        self.unindex(id);
        self.events.push_back(PoolEvent::StartFailed {
            key: key.clone(),
            reason: reason.clone(),
        });
        PoolError::StartFailed(reason)
    }
}
