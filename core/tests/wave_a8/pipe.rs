//! The pool owns a shell with no inherited environment. Only shell builtins
//! run. Its arguments are fixed synthetic peer replies, never commands.
use crate::{fixture::Scratch, ports::Wire};
use mock_pool::{DuplexFactory, DuplexLease, LeaseKey, ManualClock, Policy, ProcessPool};
use records::dispatch::*;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    io::{self, Read, Write},
    rc::Rc,
    thread,
    time::{Duration, Instant},
};

const PEER: &str = r#"
IFS= read -r line || exit 1
printf '%s\n' "$1"
IFS= read -r line || exit 1
if [ -n "$2" ]; then printf '%s\n' "$2"; fi
IFS= read -r line || exit 1
if [ "$3" = lost ]; then exit 0; fi
printf '%s\n' "$4" "$5"
IFS= read -r line
"#;

pub struct Pipe {
    lease: handoff::Lease,
    stream: DuplexLease,
    written: Rc<RefCell<Vec<u8>>>,
}
impl Read for Pipe {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.stream.try_read(&self.lease, out)
    }
}
impl Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.stream.try_write(&self.lease, bytes)?;
        self.written.borrow_mut().extend_from_slice(&bytes[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
pub fn wait(mut step: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !step() {
        assert!(Instant::now() < deadline, "fixture deadline");
        thread::sleep(Duration::from_millis(2));
    }
}

pub struct Lab<'a> {
    pub calls: Wire,
    pub pool: ProcessPool<DuplexFactory, ManualClock>,
    db: &'a Scratch,
    key: LeaseKey,
    acquired: Option<handoff::Lease>,
    written: Rc<RefCell<Vec<u8>>>,
    lost: bool,
    pub replies: Vec<Value>,
    pub released: bool,
    pub origin: Option<(u64, u64)>,
}

impl<'a> Lab<'a> {
    pub fn new(db: &'a Scratch, client: &str, lost: bool) -> Self {
        let mut key = LeaseKey::isolated(
            &format!("account-{client}"),
            &format!("profile-{client}"),
            "/bin/sh",
        );
        key.work_dir = db.0.parent().unwrap().to_str().unwrap().into();
        key.protocol = client.into();
        let [hello, open, first, last] = super::protocol::replies(client);
        key.args = vec![
            "-c".into(),
            PEER.into(),
            "fixture".into(),
            hello,
            open,
            if lost { "lost" } else { "ok" }.into(),
            first,
            last,
        ];
        let pool = ProcessPool::new(
            DuplexFactory::new([key.clone()]),
            ManualClock::new(),
            Policy::default(),
        );
        Self {
            calls: Wire::default(),
            pool,
            db,
            key,
            acquired: None,
            written: Default::default(),
            lost,
            replies: vec![],
            released: false,
            origin: None,
        }
    }
    pub fn frames(&self) -> Vec<Value> {
        let bytes = self.written.borrow();
        serde_json::Deserializer::from_slice(&bytes)
            .into_iter::<Value>()
            .map(Result::unwrap)
            .collect()
    }
}

impl ExecutionPort for Lab<'_> {
    fn acquire(&mut self, r: &AcquireRequest) -> Option<Lease> {
        assert_eq!(r.source_id, format!("source-{}", self.key.protocol));
        assert_eq!(r.account_id, self.key.account);
        assert_eq!(r.profile_id, self.key.profile);
        // Separate read-only connection must see the commit before any launch.
        assert_eq!(self.db.count("SELECT count(*) FROM dispatch_grant g JOIN dispatch_run r ON g.spent_by=r.id AND r.grant_id=g.id JOIN compose_attempt_link l ON l.run_id=r.id"),1);
        assert!(self.acquired.is_none());
        let resource = self.pool.acquire(&self.key).unwrap();
        let mut lease = self.calls.acquire(r).unwrap();
        lease.id = format!(
            "{}:{}:{}",
            resource.instance, resource.generation, resource.id
        );
        self.origin = Some((resource.instance, resource.generation));
        self.acquired = Some(resource);
        Some(lease)
    }
    fn start(&mut self, l: &Lease, r: &StartRequest) -> StartAck {
        assert_eq!(r.amount, 1);
        assert_eq!(r.generation, l.generation);
        assert_eq!(r.route_ref, l.route_id);
        self.calls.start(l, r)
    }
    fn send(&mut self, l: &Lease, r: &SendRequest) -> SendAck {
        let lease = self.acquired.as_ref().unwrap();
        assert_eq!(r.run_id, self.calls.acquisitions[0].run_id);
        assert_eq!(r.generation, l.generation);
        assert_eq!(r.route_ref, l.route_id);
        self.calls.sends.push(r.clone());
        let pipe = Pipe {
            lease: lease.clone(),
            stream: self.pool.open_duplex(lease).unwrap(),
            written: self.written.clone(),
        };
        if self.key.protocol == "codex" {
            super::protocol::native(pipe, lease, &self.calls.acquisitions[0], self.lost);
        } else {
            self.replies = super::protocol::acp_fixture(pipe, r, self.lost);
        }
        if self.lost {
            SendAck::Unknown
        } else {
            SendAck::Observed(self.observation("accepted"))
        }
    }
    fn release(&mut self, l: &Lease) {
        self.calls.release(l);
        if let Some(resource) = self.acquired.take() {
            self.released = self.pool.release(&resource).is_ok();
        }
    }
    fn answer_approval(&mut self, _: &ApprovalAnswerRequest) -> AnswerAck {
        panic!("approval")
    }
    fn stop(&mut self, _: &StopRequest) -> StopAck {
        panic!("stop")
    }
    fn return_result(&mut self, _: &ToolReturnRequest) -> ReturnAck {
        panic!("tool")
    }
}

impl Lab<'_> {
    pub fn observation(&self, kind: &str) -> ReceiptObservation {
        let mut obs = self.calls.receipt(0, kind);
        obs.native_object_id = "thread-7".into();
        obs.native_run_id = Some("3".into());
        obs
    }
    pub fn check(&self, expected: usize) {
        assert_eq!(self.calls.counts(), [expected; 4]);
        assert_eq!(self.pool.stats().starts, expected as u64);
        assert_eq!(self.released, expected == 1);
        assert_eq!(self.pool.stats().instances, 0);
        let frames = self.frames();
        if expected == 0 {
            assert!(frames.is_empty());
            return;
        }
        let methods: Vec<_> = frames
            .iter()
            .map(|f| f["method"].as_str().unwrap())
            .collect();
        if self.key.protocol == "codex" {
            assert_eq!(methods, ["initialize", "initialized", "turn/start"]);
            assert_eq!(frames[2]["params"]["threadId"], "thread-7");
        } else {
            assert_eq!(methods, ["initialize", "session/new", "fixture/observe"]);
            assert_eq!(frames[2]["run"], json!(self.calls.sends[0].run_id));
            assert_eq!(self.replies.len(), if self.lost { 2 } else { 4 });
        }
    }
}
