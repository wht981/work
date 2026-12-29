//! 复用与定期维护走同一退出判定。未知保留实例，确认退出只上报一次。
use super::{
    Clock, Exit, FaultReason, Inner, Lease, Live, PoolError, PoolEvent, PoolStats, ProcessFactory,
    ProcessHandle, ProcessPool, RecycleCause, Slot,
};
impl Inner {
    pub(super) fn unindex(&mut self, instance: u64) {
        self.index.retain(|_, mapped| *mapped != instance);
    }

    pub(super) fn live_instances(&self) -> usize {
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

/// 取出实例并生成回收事件，句柄交调用方在锁外终止回收。
pub(super) fn take_recycled(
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

pub(super) fn destroy(mut handle: Box<dyn ProcessHandle>) {
    let _ = handle.kill();
    let _ = handle.reap();
}

impl Inner {
    pub(super) fn check_running(&mut self, id: u64) -> Result<bool, PoolError> {
        self.probe(id)
            .map_err(|error| PoolError::StartFailed(format!("无法确认现有进程状态: {error}")))
    }

    /// Ok(false) 表示实例已退出。探测错误既不允许签发也不能当作已经退出。
    pub(super) fn probe(&mut self, id: u64) -> std::io::Result<bool> {
        let Some(Slot::Running(inst)) = self.slots.get_mut(&id) else {
            return Ok(false);
        };
        if inst.state == Live::Dead {
            return Ok(false);
        }
        let status = inst.handle.poll_exit();
        inst.probe_failed = status.is_err();
        let Some(status) = status? else {
            return Ok(true);
        };
        inst.state = Live::Dead;
        let _ = inst.handle.reap();
        let generation = inst.generation;
        let affected: Vec<_> = inst
            .leases
            .iter()
            .map(|&lease_id| Lease {
                instance: id,
                generation,
                id: lease_id,
            })
            .collect();
        self.unindex(id);
        for lease in &affected {
            self.events.push_back(PoolEvent::LeaseFaulted {
                lease: lease.clone(),
                reason: FaultReason::Exited(status.clone()),
            });
        }
        if affected.is_empty() {
            self.slots.remove(&id);
        } else {
            self.exits.push_back(Exit {
                instance: id,
                generation,
                affected,
            });
        }
        Ok(false)
    }
}
impl<F: ProcessFactory, C: Clock> ProcessPool<F, C> {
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
            for id in candidates {
                let _ = inner.probe(id);
            }
            let expired: Vec<u64> = inner
                .slots
                .iter()
                .filter_map(|(&id, slot)| match slot {
                    Slot::Running(inst)
                        if inst.state == Live::Active
                            && !inst.probe_failed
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
            Err(poisoned) => std::mem::take(&mut poisoned.into_inner().slots),
        };
        for (_, slot) in slots {
            if let Slot::Running(inst) = slot {
                if inst.state != Live::Dead {
                    destroy(inst.handle);
                }
            }
        }
    }
}
