//! 租约按实例、代次和本代活跃编号一起校验。拒绝不能改变占用。
use super::monitor::{destroy, take_recycled};
use super::{
    idle_decision, Clock, Health, Inner, Instance, Lease, Live, PoolError, ProcessFactory,
    ProcessPool, Slot,
};

impl Inner {
    pub(super) fn add_lease(&mut self, instance: u64) -> Lease {
        let Some(Slot::Running(inst)) = self.slots.get_mut(&instance) else {
            unreachable!("只对已确认运行中的实例签出租约")
        };
        self.next_lease += 1;
        let id = self.next_lease;
        inst.leases.insert(id);
        inst.draining_reporter = None;
        inst.idle_since = None;
        Lease {
            instance,
            generation: inst.generation,
            id,
        }
    }

    fn generation(&mut self, lease: &Lease) -> Result<&mut Instance, PoolError> {
        match self.slots.get_mut(&lease.instance) {
            Some(Slot::Running(inst)) if inst.generation == lease.generation => Ok(inst),
            _ => Err(PoolError::InvalidLease),
        }
    }

    pub(super) fn holder(&mut self, lease: &Lease) -> Result<&mut Instance, PoolError> {
        let inst = self.generation(lease)?;
        if !inst.leases.contains(&lease.id) {
            return Err(PoolError::InvalidLease);
        }
        Ok(inst)
    }

    pub(super) fn drain(&mut self, id: u64) {
        if let Some(Slot::Running(inst)) = self.slots.get_mut(&id) {
            if inst.state != Live::Dead {
                inst.state = Live::Draining;
                self.unindex(id);
            }
        }
    }
}

impl<F: ProcessFactory, C: Clock> ProcessPool<F, C> {
    /// 在锁内校验并更新占用，确认退役后在锁外终止进程。
    fn change_load(
        &self,
        id: u64,
        change: impl FnOnce(&mut Inner) -> Result<(), PoolError>,
    ) -> Result<(), PoolError> {
        let mut inner = self.lock();
        change(&mut inner)?;
        let Some(Slot::Running(inst)) = inner.slots.get_mut(&id) else {
            unreachable!("更新占用不移除实例")
        };
        if inst.state == Live::Dead && inst.leases.is_empty() {
            inner.slots.remove(&id);
        } else if let Some(cause) = idle_decision(inst, self.clock.now_ms()) {
            if let Some(handle) = take_recycled(&mut inner, id, cause) {
                drop(inner);
                destroy(handle);
            }
        }
        Ok(())
    }

    /// 已确认退出后只允许释放尚在册的旧租约，不再修改负载或退役。
    pub fn release(&self, lease: &Lease) -> Result<(), PoolError> {
        self.change_load(lease.instance, |inner| {
            let inst = inner.holder(lease)?;
            inst.leases.remove(&lease.id);
            if inst.state != Live::Dead
                && inst.leases.is_empty()
                && (inst.in_flight != 0 || inst.pending_approvals != 0)
            {
                inst.draining_reporter = Some(lease.id);
            }
            Ok(())
        })
    }

    /// 停止接收新任务，现有租约和占用继续有效。
    pub fn retire(&self, lease: &Lease) -> Result<(), PoolError> {
        self.change_load(lease.instance, |inner| {
            let inst = inner.holder(lease)?;
            if inst.state == Live::Dead {
                return Err(PoolError::InvalidLease);
            }
            inner.drain(lease.instance);
            Ok(())
        })
    }

    /// 可信核心上报实例总数。最后一份带负载释放的租约可继续上报，直到清零或新申请。
    pub fn update_load(
        &self,
        lease: &Lease,
        in_flight: u32,
        pending_approvals: u32,
    ) -> Result<(), PoolError> {
        self.change_load(lease.instance, |inner| {
            let inst = inner.generation(lease)?;
            if inst.state == Live::Dead
                || !(inst.leases.contains(&lease.id) || inst.draining_reporter == Some(lease.id))
            {
                return Err(PoolError::InvalidLease);
            }
            inst.in_flight = in_flight;
            inst.pending_approvals = pending_approvals;
            if in_flight == 0 && pending_approvals == 0 {
                inst.draining_reporter = None;
            }
            Ok(())
        })
    }

    /// 最近一次探测状态。健康未知时不宣告可用，待下次探测复核。
    pub fn health(&self, lease: &Lease) -> Health {
        match self.lock().holder(lease) {
            Ok(inst) if !inst.probe_failed => match inst.state {
                Live::Active => Health::Ready,
                Live::Draining => Health::Draining,
                Live::Dead => Health::Invalid,
            },
            _ => Health::Invalid,
        }
    }

    /// 仅供持有者观测，退出后不再返回旧进程号。
    pub fn instance_pid(&self, lease: &Lease) -> Option<u32> {
        let mut inner = self.lock();
        let inst = inner.holder(lease).ok()?;
        (inst.state != Live::Dead).then(|| inst.handle.id())
    }
}
