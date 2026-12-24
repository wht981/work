//! contracts 兼容口：`handoff::Pool` 由统一进程池实现，
//! `Config` 映射为 Shareable 兼容键，故障按代次聚合为 `Exit`。
use handoff::{Config, Exit, Lease, Pool};

use crate::clock::Clock;
use crate::handle::ProcessFactory;
use crate::key::LeaseKey;
use crate::pool::ProcessPool;

impl<F: ProcessFactory, C: Clock> Pool for ProcessPool<F, C> {
    fn acquire(&mut self, config: Config) -> Option<Lease> {
        ProcessPool::acquire(self, &LeaseKey::from(config)).ok()
    }

    fn release(&mut self, lease: &Lease) {
        let _ = ProcessPool::release(self, lease);
    }

    fn take_exit(&mut self) -> Option<Exit> {
        ProcessPool::take_exit(self)
    }
}
