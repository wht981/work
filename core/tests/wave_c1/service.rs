use super::{load::Case, ports::Wire};
use handoff::Lease as Physical;
use mock_pool::{
    Health, LaunchError, LeaseKey, ManualClock, Policy, PoolError, ProcessFactory, ProcessHandle,
    ProcessPool,
};
use records::dispatch::*;
use std::{
    io,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        mpsc::{self, Sender},
        Arc,
    },
    time::Duration,
};

pub const LIMIT: usize = 4;
const IDLE_MS: u64 = 50;

#[derive(Default)]
struct Counters {
    spawned: AtomicUsize,
    killed: AtomicUsize,
    reaped: AtomicUsize,
    crashed: AtomicBool,
}

struct Factory(Arc<Counters>);
struct Child(u32, Arc<Counters>);

impl ProcessFactory for Factory {
    fn spawn(&mut self, _: &LeaseKey) -> Result<Box<dyn ProcessHandle>, LaunchError> {
        let id = self.0.spawned.fetch_add(1, SeqCst) + 1;
        Ok(Box::new(Child(id as u32, self.0.clone())))
    }
}

impl ProcessHandle for Child {
    fn id(&self) -> u32 {
        self.0
    }
    fn poll_exit(&mut self) -> io::Result<Option<String>> {
        Ok(self.1.crashed.load(SeqCst).then(|| "disconnect".into()))
    }
    fn kill(&mut self) -> io::Result<()> {
        self.1.killed.fetch_add(1, SeqCst);
        Ok(())
    }
    fn reap(&mut self) -> io::Result<()> {
        self.1.reaped.fetch_add(1, SeqCst);
        Ok(())
    }
}

pub struct Service {
    pool: ProcessPool<Factory, ManualClock>,
    clock: ManualClock,
    counters: Arc<Counters>,
}

impl Service {
    pub fn new() -> Self {
        let counters = Arc::new(Counters::default());
        let clock = ManualClock::new();
        let policy = Policy {
            max_instances: LIMIT,
            idle_timeout_ms: IDLE_MS,
        };
        Self {
            pool: ProcessPool::new(Factory(counters.clone()), clock.clone(), policy),
            clock,
            counters,
        }
    }

    pub fn at_peak(&self, leases: &[Physical], case: Case) {
        // Holding real leases must prevent even an overdue maintenance sweep.
        self.clock.advance(IDLE_MS);
        self.pool.maintain();
        let instances = if case == Case::Exclusive { LIMIT } else { 1 };
        assert_eq!(self.pool.stats().instances, instances);
        assert_eq!(self.pool.stats().waiting, 0);
        assert_eq!(self.counters.reaped.load(SeqCst), 0);
        let mut ids = std::collections::HashSet::new();
        let mut generations = std::collections::HashSet::new();
        for lease in leases {
            assert!(ids.insert(lease.id));
            generations.insert((lease.instance, lease.generation));
            assert_eq!(self.pool.health(lease), Health::Ready);
        }
        assert_eq!(generations.len(), instances);
        if case == Case::Contended {
            self.counters.crashed.store(true, SeqCst);
            self.pool.maintain();
            let exit = self.pool.take_exit().unwrap();
            assert_eq!(exit.affected, leases);
            assert_eq!(self.pool.health(&leases[0]), Health::Invalid);
            assert_eq!(self.pool.stats().instances, 0);
        }
    }

    pub fn check_cleanup(&self, leases: &[Physical], case: Case) {
        for lease in leases {
            assert_eq!(self.pool.health(lease), Health::Invalid);
            assert_eq!(self.pool.release(lease), Err(PoolError::InvalidLease));
        }
        let starts = if case == Case::Exclusive { LIMIT } else { 1 };
        let idle = if case == Case::Contended { 0 } else { starts };
        self.clock.advance(IDLE_MS - 1);
        self.pool.maintain();
        assert_eq!(self.pool.stats().instances, idle);
        self.clock.advance(1);
        self.pool.maintain();
        self.pool.maintain();
        let stats = self.pool.stats();
        assert_eq!((stats.instances, stats.waiting), (0, 0));
        assert!(self.pool.take_exit().is_none());
        assert_eq!(stats.starts, starts as u64);
        assert_eq!(self.counters.spawned.load(SeqCst), starts);
        assert_eq!(self.counters.killed.load(SeqCst), idle);
        assert_eq!(self.counters.reaped.load(SeqCst), starts);
    }
}

// Each sender is consumed at the first send or dropped by a rejected worker.
// The observer can therefore take a simultaneous snapshot even on rejection.
pub type Pending = (Physical, Sender<()>);

pub struct Port<'a> {
    service: &'a Service,
    case: Case,
    pending: Option<Sender<Pending>>,
    held: Option<Physical>,
    wire: Wire,
}

impl<'a> Port<'a> {
    pub fn new(service: &'a Service, case: Case, pending: Sender<Pending>) -> Self {
        Self {
            service,
            case,
            pending: Some(pending),
            held: None,
            wire: Wire {
                acknowledge: case != Case::Contended,
                ..Wire::default()
            },
        }
    }

    pub fn counts(&self) -> [usize; 4] {
        assert!(self.held.is_none(), "Core did not release a physical lease");
        self.wire.counts()
    }
}

impl ExecutionPort for Port<'_> {
    fn acquire(&mut self, req: &AcquireRequest) -> Option<Lease> {
        let key = if self.case == Case::Exclusive {
            LeaseKey::isolated(&req.account_id, &req.profile_id, "synthetic")
        } else {
            LeaseKey::shareable(&req.account_id, &req.profile_id, "synthetic")
        };
        assert!(self.held.is_none());
        match self.service.pool.acquire(&key) {
            Ok(lease) => self.held = Some(lease),
            Err(PoolError::Capacity { limit: LIMIT }) if self.case == Case::Exclusive => {
                self.wire.refuse_lease = true;
            }
            Err(error) => panic!("unexpected pool error: {error}"),
        }
        self.wire.acquire(req)
    }

    fn start(&mut self, lease: &Lease, req: &StartRequest) -> StartAck {
        assert_eq!(
            self.service.pool.health(self.held.as_ref().unwrap()),
            Health::Ready
        );
        self.wire.start(lease, req)
    }

    fn send(&mut self, lease: &Lease, req: &SendRequest) -> SendAck {
        let response = self.wire.send(lease, req);
        let (resume, wait) = mpsc::channel();
        self.pending
            .take()
            .unwrap()
            .send((self.held.clone().unwrap(), resume))
            .unwrap();
        wait.recv_timeout(Duration::from_secs(30)).unwrap();
        response
    }

    fn release(&mut self, lease: &Lease) {
        assert_eq!(
            lease.id,
            format!("lease-{}", self.wire.acquisitions[0].run_id)
        );
        self.service
            .pool
            .release(&self.held.take().unwrap())
            .unwrap();
        self.wire.release(lease);
    }

    fn answer_approval(&mut self, _: &ApprovalAnswerRequest) -> AnswerAck {
        panic!("unexpected approval")
    }
    fn stop(&mut self, _: &StopRequest) -> StopAck {
        panic!("unexpected stop")
    }
    fn return_result(&mut self, _: &ToolReturnRequest) -> ReturnAck {
        panic!("unexpected return")
    }
}
