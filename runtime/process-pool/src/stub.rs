//! 确定性夹具：无进程句柄、无调度、无计时器。
//! 供 core 等消费方在开发依赖中注入，勿用于生产装配。
use handoff::*;

#[derive(Default)]
pub struct PoolStub {
    pub starts: usize,
    pub requests: usize,
    pub active: Vec<Lease>,
    slots: Vec<(Config, u64)>,
    exits: Vec<Exit>,
}

impl Pool for PoolStub {
    fn acquire(&mut self, config: Config) -> Option<Lease> {
        self.requests += 1;
        let index = self
            .slots
            .iter()
            .position(|(c, _)| c == &config)
            .unwrap_or_else(|| {
                self.slots.push((config, 0));
                self.slots.len() - 1
            });
        let generation = &mut self.slots[index].1;
        if *generation % 2 == 0 {
            self.starts += 1;
            *generation += 1;
        }
        let lease = Lease {
            instance: index as u64,
            generation: *generation,
            id: self.requests as u64,
        };
        self.active.push(lease.clone());
        Some(lease)
    }

    fn release(&mut self, l: &Lease) {
        self.active.retain(|v| v != l);
    }

    fn take_exit(&mut self) -> Option<Exit> {
        self.exits.pop()
    }
}

impl PoolStub {
    pub fn die(&mut self, l: &Lease) {
        if !self.active.contains(l) {
            return;
        }
        let affected = self
            .active
            .iter()
            .filter(|v| v.instance == l.instance && v.generation == l.generation)
            .cloned()
            .collect::<Vec<_>>();
        self.active.retain(|v| !affected.contains(v));
        self.slots[l.instance as usize].1 += 1;
        self.exits.push(Exit {
            instance: l.instance,
            generation: l.generation,
            affected,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_leases_separate_profiles_and_exit() {
        let mut pool = PoolStub::default();
        let mut c = Config {
            account: "test".into(),
            profile: "one".into(),
            launch: "fixture-v1".into(),
        };
        let a = pool.acquire(c.clone()).unwrap();
        let b = pool.acquire(c.clone()).unwrap();
        assert_eq!(pool.starts, 1);
        c.profile = "two".into();
        let other = pool.acquire(c.clone()).unwrap();
        assert_ne!(other.instance, b.instance);
        pool.release(&b);
        pool.die(&a);
        assert_eq!(pool.take_exit().unwrap().affected, vec![a.clone()]);
        assert_eq!(pool.active, vec![other]);
        c.profile = "one".into();
        let next = pool.acquire(c).unwrap();
        assert_ne!(next.generation, a.generation);
        pool.release(&a);
        assert!(pool.active.contains(&next));
        assert_eq!(pool.starts, 3);
    }

    #[test]
    fn simultaneous_fixture_requests_share_one_start() {
        use std::sync::{Arc, Barrier, Mutex};
        let pool = Mutex::new(PoolStub::default());
        let barrier = Arc::new(Barrier::new(2));
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    barrier.wait();
                    pool.lock()
                        .unwrap()
                        .acquire(Config {
                            account: "test".into(),
                            profile: "isolated".into(),
                            launch: "fixture-v1".into(),
                        })
                        .unwrap()
                });
            }
        });
        let state = pool.into_inner().unwrap();
        assert_eq!((state.starts, state.active.len()), (1, 2));
        assert_ne!(state.active[0].id, state.active[1].id);
    }
}
