//! A single, exclusively owned, non-blocking App Server byte channel.
//! The trusted host supplies the lease, identity, tested capability ceiling
//! and permits. No process, database, account discovery or automatic retries.
mod history;
mod inbound;
mod stream;
#[cfg(all(test, unix))]
mod tests;

use crate::{
    compatible, json, session::Routing, Capabilities, Evidence, ExecutionPayload, Gate, GateError,
    Notice, Permit, Scope, SessionError, Value,
};
use handoff::{Config, Lease, Route};
pub use history::HistoryPage;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use stream::Stream;

enum Pending {
    Hello,
    // Freeze the expected response when the query leaves. The original
    // turn/start can be acknowledged while thread/read is still in flight.
    Read(Permit, Option<String>),
    Page(Permit, Option<Box<history::Query>>),
    Start(String),
    Stop(String, String),
}

struct Attempt {
    thread: String,
    // Only a correlated turn/start response can establish this link.
    native_turn: Option<String>,
}

// Within one service generation the same approval can be replayed on a
// different connection, even under a different JSON-RPC request id.
#[derive(Eq, PartialEq, Ord, PartialOrd)]
struct ApprovalKey {
    thread: String,
    turn: String,
    item: String,
    approval: String,
}

impl From<&Route> for ApprovalKey {
    fn from(route: &Route) -> Self {
        Self {
            thread: route.thread.clone(),
            turn: route.turn.clone(),
            item: route.item.clone(),
            approval: route.approval.clone(),
        }
    }
}

pub struct NativeSession<S> {
    channel: Option<Stream<S>>,
    routing: Routing,
    home: String,
    launch: String,
    allowed: Capabilities,
    ready: bool,
    exited: bool,
    tainted: bool,
    next: u64,
    pending: BTreeMap<String, Pending>,
    history_origin: history::Origin,
    // Only the latest explicit item selection per grant may be displayed.
    // Keep only request ids and cursor history, never message bodies.
    content_requests: BTreeMap<String, history::Selection>,
    // Explicit local subscriptions. A history read never adds one.
    watching: BTreeMap<String, String>,
    stopping: BTreeSet<String>,
    // Completed (thread, turn) pairs outlive the stream, just like attempt
    // bindings. A fresh request id cannot make an old native turn new.
    closed: BTreeSet<(String, String)>,
    closed_approvals: BTreeSet<ApprovalKey>,
    attempts: BTreeMap<String, Attempt>,
    unknown: BTreeSet<String>,
}

fn mismatch() -> SessionError {
    SessionError::Gate(GateError::TargetMismatch)
}

impl<S: Read + Write> NativeSession<S> {
    /// The capability ceiling comes from the trusted version/launch profile.
    /// A successful hello alone cannot prove support for any business call.
    pub fn new(
        io: S,
        gate: Gate,
        lease: &Lease,
        epoch: u64,
        config: &Config,
        home: &str,
        allowed: Capabilities,
    ) -> Result<Self, SessionError> {
        if !compatible(config)
            || home.trim().is_empty()
            || allowed.server.trim().is_empty()
            || allowed.protocol != crate::launch_requirements().min_protocol
            || allowed.evidence != Evidence::Simulated
            || !(1..u64::MAX).contains(&epoch)
        {
            return Err(SessionError::Capability("incompatible launch"));
        }
        Ok(Self {
            channel: Some(Stream::new(io)),
            routing: Routing::new(gate, lease, epoch, &config.account, &config.profile),
            home: home.into(),
            launch: config.launch.clone(),
            allowed,
            ready: false,
            exited: false,
            tainted: false,
            next: 0,
            pending: BTreeMap::new(),
            history_origin: history::Origin::default(),
            content_requests: BTreeMap::new(),
            watching: BTreeMap::new(),
            stopping: BTreeSet::new(),
            closed: BTreeSet::new(),
            closed_approvals: BTreeSet::new(),
            attempts: BTreeMap::new(),
            unknown: BTreeSet::new(),
        })
    }

    pub fn gate_mut(&mut self) -> &mut Gate {
        &mut self.routing.gate
    }
    pub fn unknown_attempts(&self) -> &BTreeSet<String> {
        &self.unknown
    }
    pub fn connection_epoch(&self) -> u64 {
        self.routing.connection
    }

    fn live(&self) -> Result<(), SessionError> {
        if self.exited {
            return Err(SessionError::Exited);
        }
        self.channel
            .as_ref()
            .map(|_| ())
            .ok_or(SessionError::NotConnected)
    }

    fn authorize(
        &self,
        permit: &Permit,
        name: &'static str,
        enabled: bool,
    ) -> Result<(), SessionError> {
        self.live()?;
        if !self.ready {
            return Err(SessionError::NotHandshaken);
        }
        if self.tainted && !matches!(permit.scope, Scope::ReadHistory | Scope::Reconcile { .. }) {
            return Err(SessionError::IsolationUnavailable);
        }
        if !enabled {
            return Err(SessionError::Capability(name));
        }
        if permit.thread.trim().is_empty() {
            return Err(mismatch());
        }
        self.routing.check(permit, &permit.thread)
    }

    fn fence(&mut self) {
        self.channel = None;
        self.ready = false;
        self.pending.clear();
        self.history_origin = history::Origin::default();
        self.content_requests.clear();
        self.watching.clear();
        self.stopping.clear();
        self.routing.fence();
    }

    /// Only the owning pool can establish exit. EOF alone fences one stream.
    pub fn exited(&mut self, lease: &Lease) -> Result<Notice, SessionError> {
        if lease != &self.routing.lease {
            return Err(mismatch());
        }
        self.fence();
        self.exited = true;
        self.closed_approvals.clear();
        self.routing.exit();
        Ok(Notice::Exited)
    }

    /// Replace an entire channel, including its partial frame. No implicit hello.
    pub fn reconnect(&mut self, io: S, lease: &Lease, epoch: u64) -> Result<(), SessionError> {
        if self.exited {
            return Err(SessionError::Exited);
        }
        if lease != &self.routing.lease {
            return Err(mismatch());
        }
        self.routing.reconnect(epoch)?;
        self.fence();
        self.channel = Some(Stream::new(io));
        Ok(())
    }

    /// A compatible replacement retains attempt bindings and completed turn
    /// identities. Every grant needs fresh issuance after a pool exit.
    pub fn replace_instance(
        &mut self,
        io: S,
        lease: &Lease,
        epoch: u64,
        config: &Config,
    ) -> Result<(), SessionError> {
        if !self.exited || config.launch != self.launch {
            return Err(mismatch());
        }
        self.routing.replace_instance(lease, epoch, config)?;
        self.exited = false;
        self.tainted = false;
        self.channel = Some(Stream::new(io));
        Ok(())
    }

    fn write(&mut self, frame: Value) -> Result<(), SessionError> {
        let channel = self.channel.as_mut().ok_or(SessionError::NotConnected)?;
        if channel.send(frame).is_err() {
            self.fence();
            return Err(SessionError::NotConnected);
        }
        Ok(())
    }

    fn request(
        &mut self,
        method: &str,
        params: Value,
        pending: Pending,
    ) -> Result<String, SessionError> {
        self.next += 1;
        let id = format!("{}-{}", self.routing.connection, self.next);
        self.write(Value::from(vec![
            ("id", id.clone().into()),
            ("method", method.into()),
            ("params", params),
        ]))?;
        self.pending.insert(id.clone(), pending);
        Ok(id)
    }

    pub fn handshake(&mut self) -> Result<String, SessionError> {
        self.live()?;
        if self.ready || !self.pending.is_empty() {
            return Err(SessionError::Capability("already initialized"));
        }
        let info = Value::from(vec![
            ("name", "work".into()),
            ("version", env!("CARGO_PKG_VERSION").into()),
        ]);
        self.request(
            "initialize",
            Value::from(vec![("clientInfo", info)]),
            Pending::Hello,
        )
    }

    pub fn read_history(&mut self, permit: &Permit) -> Result<String, SessionError> {
        if permit.scope != Scope::ReadHistory {
            return Err(SessionError::WrongScope);
        }
        self.authorize(permit, "thread/read", self.allowed.read)?;
        self.request(
            "thread/read",
            Value::from(vec![("threadId", permit.thread.clone().into())]),
            Pending::Read(permit.clone(), None),
        )
    }

    /// Register an already verified live pair from the trusted host. This
    /// only filters inbound events, never subscribes or resumes on the wire.
    pub fn watch_turn(
        &mut self,
        lease: &Lease,
        epoch: u64,
        thread: &str,
        turn: &str,
    ) -> Result<(), SessionError> {
        self.live()?;
        if !self.ready {
            return Err(SessionError::NotHandshaken);
        }
        if lease != &self.routing.lease
            || epoch != self.routing.connection
            || thread.trim().is_empty()
            || turn.trim().is_empty()
            || self.closed.contains(&(thread.into(), turn.into()))
            || self.watching.get(thread).is_some_and(|known| known != turn)
        {
            return Err(mismatch());
        }
        self.watching.insert(thread.into(), turn.into());
        Ok(())
    }

    fn watches(&self, thread: &str, turn: &str) -> bool {
        self.watching.get(thread).is_some_and(|known| known == turn)
    }

    pub fn interrupt(&mut self, permit: &Permit) -> Result<String, SessionError> {
        let Scope::Interrupt { turn } = &permit.scope else {
            return Err(SessionError::WrongScope);
        };
        self.authorize(permit, "turn/interrupt", self.allowed.interrupt)?;
        if !self.watches(&permit.thread, turn) || !self.stopping.insert(permit.thread.clone()) {
            return Err(mismatch());
        }
        self.request(
            "turn/interrupt",
            Value::from(vec![
                ("threadId", permit.thread.clone().into()),
                ("turnId", turn.clone().into()),
            ]),
            Pending::Stop(permit.thread.clone(), turn.clone()),
        )
    }

    /// Only the one-request decline exercised by the offline protocol
    /// fixtures is supported. No implicit approval or session-wide grants.
    pub fn decline(&mut self, permit: &Permit, route: &Route) -> Result<(), SessionError> {
        self.authorize(permit, "approval", self.allowed.approvals)?;
        if !self.watches(&route.thread, &route.turn) || self.stopping.contains(&route.thread) {
            return Err(SessionError::ApprovalUnknown);
        }
        let key = self.routing.answer(permit, route)?;
        let id = json::parse(&key).map_err(|_| SessionError::ApprovalUnknown)?;
        // A failed write may already have delivered the decision.
        self.closed_approvals.insert(route.into());
        self.write(Value::from(vec![
            ("id", id),
            ("result", Value::from(vec![("decision", "decline".into())])),
        ]))
    }

    /// Execute.turn is the trusted local turn key. Never send it as a
    /// server-assigned id. The core has already recorded the attempt.
    pub fn start_turn(
        &mut self,
        permit: &Permit,
        payload: &ExecutionPayload,
    ) -> Result<String, SessionError> {
        let Scope::Execute { turn } = &permit.scope else {
            return Err(SessionError::WrongScope);
        };
        self.authorize(permit, "turn/start", self.allowed.execute)?;
        if turn.trim().is_empty()
            || self.attempts.contains_key(turn)
            || self.watching.contains_key(&permit.thread)
            || self
                .unknown
                .iter()
                .any(|a| self.attempts[a].thread == permit.thread)
        {
            return Err(mismatch());
        }
        let input = Value::from(vec![
            ("type", "text".into()),
            ("text", payload.instruction.clone().into()),
        ]);
        // Remember before writing. Even a flush error may follow delivery.
        self.attempts.insert(
            turn.clone(),
            Attempt {
                thread: permit.thread.clone(),
                native_turn: None,
            },
        );
        self.unknown.insert(turn.clone());
        self.request(
            "turn/start",
            Value::from(vec![
                ("threadId", permit.thread.clone().into()),
                ("input", Value::Arr(vec![input])),
            ]),
            Pending::Start(turn.clone()),
        )
    }

    /// Exactly one read per explicit query. Never infer a lost native id
    /// from the newest turn, or send the simulated request/status verb.
    pub fn reconcile(&mut self, permit: &Permit) -> Result<String, SessionError> {
        let Scope::Reconcile { attempt } = &permit.scope else {
            return Err(SessionError::WrongScope);
        };
        self.authorize(permit, "read", self.allowed.read)?;
        let target = self.attempts.get(attempt).ok_or_else(mismatch)?;
        if target.thread != permit.thread {
            return Err(mismatch());
        }
        let mut params = vec![("threadId", target.thread.clone().into())];
        let method = if target.native_turn.is_some() {
            params.extend([("itemsView", "notLoaded".into()), ("limit", 1.into())]);
            "thread/turns/list"
        } else {
            "thread/read"
        };
        self.request(
            method,
            Value::from(params),
            Pending::Read(permit.clone(), target.native_turn.clone()),
        )
    }
}
