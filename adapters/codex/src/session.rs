//! Protocol session: the adapter owns native connection semantics for one
//! instance (handshake, read-only history, restricted turn start, approval
//! routing, targeted interrupt, reconnect reconciliation). It never spawns
//! processes and never touches a database; the pool injects a transport
//! handle and the trusted core injects permits. Everything here is verified
//! against scripted in-memory doubles only.
use crate::gate::{Gate, GateError, Permit, Scope};
use crate::proto::{self, Capabilities, Evidence, ExecutionPayload, Framer, Message};
use crate::transport::{Event, Transport};
use crate::wire::Approvals;
use handoff::{Exit, Lease, Route};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq)]
pub enum SessionError {
    Gate(GateError),
    NotConnected,
    /// The instance exited; this generation can never send again.
    Exited,
    /// Business calls need completed handshake capabilities.
    NotHandshaken,
    /// The negotiated capabilities do not cover this call.
    Capability(&'static str),
    /// The permit scope does not match this operation.
    WrongScope,
    /// No pending approval on this route (wrong thread, turn, item or
    /// connection epoch included).
    ApprovalUnknown,
    /// Already answered locally or resolved by the peer.
    ApprovalResolved,
    /// The permit targets a different approval than the route.
    ApprovalMismatch,
    /// An unsolicited execution-class frame proved the channel cannot be
    /// isolated. Read-only queries stay available; everything else fails.
    IsolationUnavailable,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RejectReason {
    /// Frame did not decode.
    Malformed(String),
    /// Response id was never sent.
    UnknownId(String),
    /// Response id fenced by a disconnect or exit; late bytes cannot answer
    /// a fenced request.
    FencedId(String),
    /// Approval already resolved (locally answered or peer-resolved) and was
    /// re-requested.
    Replay,
    /// Approval frame lacks thread, turn, item or approval attribution.
    Unroutable(String),
    /// Unsolicited method this adapter never handles.
    Unexpected(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    /// Handshake completed; capabilities recorded.
    Ready(Capabilities),
    /// Business response routed to its request.
    Response {
        id: String,
        result: crate::json::Value,
    },
    /// A status query returned a receipt for the original attempt.
    Receipt {
        attempt: String,
        receipt: String,
    },
    /// A business request failed on the server.
    Failed {
        id: String,
        code: i64,
        message: String,
    },
    /// Server asked for an approval; only the attribution route is surfaced,
    /// never thread content.
    ApprovalRequested(Route),
    /// The peer resolved an approval before we answered it.
    ApprovalResolved(Route),
    /// An inbound frame was refused; the connection keeps running.
    Rejected(RejectReason),
    Disconnected,
    Exited,
}

#[derive(Clone, Debug, PartialEq)]
enum Pending {
    Handshake,
    Read,
    Status { attempt: String },
    Turn,
}

/// One protocol connection lifecycle for one pool instance.
pub struct Session<T: Transport> {
    transport: T,
    gate: Gate,
    account: String,
    profile: String,
    lease: Lease,
    connection: u64,
    next_id: u64,
    caps: Option<Capabilities>,
    connected: bool,
    exited: bool,
    tainted: bool,
    framer: Framer,
    approvals: Approvals,
    /// Server request id per FULL approval route. Keyed by the same Route
    /// the `Approvals` ledger dedupes on, so two approvals sharing an
    /// approval id but differing in thread/turn/item can never cross-route
    /// an answer.
    approval_ids: Vec<(Route, String)>,
    pending: BTreeMap<String, Pending>,
    fenced: BTreeSet<String>,
    unknown: BTreeSet<String>,
    receipts: BTreeMap<String, String>,
}

impl<T: Transport> Session<T> {
    pub fn new(transport: T, gate: Gate, lease: &Lease, account: &str, profile: &str) -> Self {
        let mut approvals = Approvals::default();
        approvals.connect(lease, 1);
        Session {
            transport,
            gate,
            account: account.into(),
            profile: profile.into(),
            lease: lease.clone(),
            connection: 1,
            next_id: 1,
            caps: None,
            connected: true,
            exited: false,
            tainted: false,
            framer: Framer::default(),
            approvals,
            approval_ids: Vec::new(),
            pending: BTreeMap::new(),
            fenced: BTreeSet::new(),
            unknown: BTreeSet::new(),
            receipts: BTreeMap::new(),
        }
    }

    pub fn capabilities(&self) -> Option<&Capabilities> {
        self.caps.as_ref()
    }
    pub fn connection_epoch(&self) -> u64 {
        self.connection
    }
    pub fn is_tainted(&self) -> bool {
        self.tainted
    }
    /// Attempts whose outcome is unknown after a disconnect or exit.
    pub fn unknown_attempts(&self) -> &BTreeSet<String> {
        &self.unknown
    }
    pub fn receipt(&self, attempt: &str) -> Option<&String> {
        self.receipts.get(attempt)
    }
    pub fn gate(&self) -> &Gate {
        &self.gate
    }
    pub fn gate_mut(&mut self) -> &mut Gate {
        &mut self.gate
    }
    pub fn transport(&self) -> &T {
        &self.transport
    }
    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    fn id(&mut self) -> String {
        let id = format!("req-{}", self.next_id);
        self.next_id += 1;
        id
    }

    fn send(&mut self, message: Message) -> Result<(), SessionError> {
        if self.exited {
            return Err(SessionError::Exited);
        }
        if !self.connected {
            return Err(SessionError::NotConnected);
        }
        let mut bytes = proto::encode(&message).into_bytes();
        bytes.push(b'\n');
        self.transport.write(&bytes);
        Ok(())
    }

    /// Connection management, not a business action: introduces this client
    /// and negotiates capabilities. No permit required, no payload beyond
    /// client identity.
    pub fn handshake(&mut self) -> Result<String, SessionError> {
        let id = self.id();
        self.send(proto::initialize(&id))?;
        self.pending.insert(id.clone(), Pending::Handshake);
        Ok(id)
    }

    /// Anything that emits a frame requires a live connection on an
    /// unfenced generation.
    fn send_guard(&self) -> Result<(), SessionError> {
        if self.exited {
            return Err(SessionError::Exited);
        }
        if !self.connected {
            return Err(SessionError::NotConnected);
        }
        Ok(())
    }

    fn require(&self, capability: &'static str, flag: bool) -> Result<(), SessionError> {
        if self.caps.is_none() {
            return Err(SessionError::NotHandshaken);
        }
        if !flag {
            return Err(SessionError::Capability(capability));
        }
        Ok(())
    }

    fn check(&self, permit: &Permit, thread: &str) -> Result<(), SessionError> {
        self.gate
            .check(permit, &self.account, &self.profile, thread)
            .map_err(SessionError::Gate)
    }

    /// Read native history of the permitted thread. Emits exactly one
    /// read-only frame; never a resume or turn start.
    pub fn read_history(
        &mut self,
        permit: &Permit,
        up_to: Option<&str>,
    ) -> Result<String, SessionError> {
        if permit.scope != Scope::ReadHistory {
            return Err(SessionError::WrongScope);
        }
        self.send_guard()?;
        self.check(permit, &permit.thread)?;
        self.require("read", self.caps.as_ref().is_some_and(|c| c.read))?;
        let id = self.id();
        self.send(proto::read_history(&id, &permit.thread, up_to))?;
        self.pending.insert(id.clone(), Pending::Read);
        Ok(id)
    }

    /// One read-only status query for the original attempt. The permit
    /// binds the attempt id, so only that attempt can be queried; a revoked
    /// or expired permit is denied before any frame is written.
    pub fn reconcile(&mut self, permit: &Permit) -> Result<String, SessionError> {
        let Scope::Reconcile { attempt } = &permit.scope else {
            return Err(SessionError::WrongScope);
        };
        self.send_guard()?;
        self.check(permit, &permit.thread)?;
        self.require("read", self.caps.as_ref().is_some_and(|c| c.read))?;
        let id = self.id();
        self.send(proto::status(&id, attempt))?;
        self.pending.insert(
            id.clone(),
            Pending::Status {
                attempt: attempt.clone(),
            },
        );
        Ok(id)
    }

    /// One restricted new turn. The wire target comes from the permit
    /// itself, and the envelope carries only thread, turn and the minimal
    /// input: no paper content, account data or directories beyond scope.
    pub fn start_turn(
        &mut self,
        permit: &Permit,
        payload: &ExecutionPayload,
    ) -> Result<String, SessionError> {
        let Scope::Execute { turn } = &permit.scope else {
            return Err(SessionError::WrongScope);
        };
        self.send_guard()?;
        self.check(permit, &permit.thread)?;
        self.require("execute", self.caps.as_ref().is_some_and(|c| c.execute))?;
        if self.tainted {
            return Err(SessionError::IsolationUnavailable);
        }
        let id = self.id();
        self.send(proto::start_turn(&id, &permit.thread, turn, payload))?;
        self.pending.insert(id.clone(), Pending::Turn);
        Ok(id)
    }

    /// Interrupt exactly the permitted turn of the permitted thread. Other
    /// threads and turns are never addressed.
    pub fn interrupt(&mut self, permit: &Permit) -> Result<(), SessionError> {
        let Scope::Interrupt { turn } = &permit.scope else {
            return Err(SessionError::WrongScope);
        };
        self.send_guard()?;
        self.check(permit, &permit.thread)?;
        self.require("interrupt", self.caps.as_ref().is_some_and(|c| c.interrupt))?;
        if self.tainted {
            return Err(SessionError::IsolationUnavailable);
        }
        self.send(proto::interrupt(&permit.thread, turn))
    }

    /// Answer a pending approval. The route must match a pending request on
    /// the current connection epoch; answered or peer-resolved approvals are
    /// fenced against replay. The answer carries the approval id and the
    /// decision only.
    pub fn answer_approval(
        &mut self,
        permit: &Permit,
        route: &Route,
        decision: &str,
    ) -> Result<(), SessionError> {
        let Scope::Answer { approval } = &permit.scope else {
            return Err(SessionError::WrongScope);
        };
        if *approval != route.approval {
            return Err(SessionError::ApprovalMismatch);
        }
        self.send_guard()?;
        self.check(permit, &route.thread)?;
        self.require("approvals", self.caps.as_ref().is_some_and(|c| c.approvals))?;
        if self.tainted {
            return Err(SessionError::IsolationUnavailable);
        }
        if self.approvals.is_resolved(route) {
            return Err(SessionError::ApprovalResolved);
        }
        if !self.approvals.answer(route) {
            return Err(SessionError::ApprovalUnknown);
        }
        // The ledger accepted the answer, so the route is pending and its
        // server id is recorded under exactly this route.
        let at = self
            .approval_ids
            .iter()
            .position(|(r, _)| r == route)
            .expect("pending approval has a server id");
        let (_, server_id) = self.approval_ids.remove(at);
        self.send(proto::answer_approval(
            &server_id,
            &route.approval,
            decision,
        ))
    }

    /// Fence every in-flight request and reconnect on a new connection
    /// epoch. Nothing is resent or resumed; the handshake must be repeated
    /// explicitly. An exited generation cannot reconnect.
    pub fn reconnect(&mut self, transport: T) -> Result<(), SessionError> {
        if self.exited {
            return Err(SessionError::Exited);
        }
        // Fence in-flight requests exactly like a disconnect, even when the
        // caller reconnects without an explicit drop event: pending requests
        // turn unknown and can never be answered on the new epoch. Nothing
        // is resent or resumed.
        self.fence();
        self.transport = transport;
        self.connection += 1;
        self.approvals.connect(&self.lease, self.connection);
        self.framer.reset();
        self.connected = true;
        Ok(())
    }

    fn fence(&mut self) {
        for (id, pending) in std::mem::take(&mut self.pending) {
            self.fenced.insert(id.clone());
            if matches!(pending, Pending::Turn) {
                self.unknown.insert(id);
            }
        }
        self.approval_ids.clear();
        self.caps = None;
    }

    /// Drain transport events and route every frame.
    pub fn poll(&mut self) -> Vec<Notice> {
        let mut notices = Vec::new();
        for event in self.transport.poll() {
            match event {
                Event::Bytes(bytes) => match self.framer.push(&bytes) {
                    Ok(frames) => {
                        for frame in frames {
                            match frame {
                                Ok(message) => {
                                    if let Some(notice) = self.route(message) {
                                        notices.push(notice);
                                    }
                                }
                                Err(reason) => {
                                    notices.push(Notice::Rejected(RejectReason::Malformed(reason)))
                                }
                            }
                        }
                    }
                    Err(proto::FrameError::Oversized) => notices.push(Notice::Rejected(
                        RejectReason::Malformed("oversized frame".into()),
                    )),
                },
                Event::Disconnected => {
                    self.fence();
                    self.connected = false;
                    notices.push(Notice::Disconnected);
                }
                Event::Exited => {
                    self.fence();
                    self.approvals.exit(&Exit {
                        instance: self.lease.instance,
                        generation: self.lease.generation,
                        affected: vec![self.lease.clone()],
                    });
                    self.connected = false;
                    self.exited = true;
                    notices.push(Notice::Exited);
                }
            }
        }
        notices
    }

    fn route(&mut self, message: Message) -> Option<Notice> {
        match message {
            Message::Result { id, result } => Some(self.result(id, result)),
            Message::Failure { id, code, message } => Some(match self.pending.remove(&id) {
                Some(_) => Notice::Failed { id, code, message },
                None if self.fenced.contains(&id) => Notice::Rejected(RejectReason::FencedId(id)),
                None => Notice::Rejected(RejectReason::UnknownId(id)),
            }),
            Message::Request { id, method, params } if method == proto::ITEM_APPROVAL => {
                Some(self.approval_requested(id, &params))
            }
            Message::Notification { method, params } if method == proto::APPROVAL_RESOLVED => {
                Some(self.approval_resolved(&params))
            }
            Message::Request { method, .. } | Message::Notification { method, .. } => {
                // An execution-class frame we never sent proves the channel
                // cannot be isolated: refuse everything but read-only calls.
                if proto::is_execution(&method) {
                    self.tainted = true;
                }
                Some(Notice::Rejected(RejectReason::Unexpected(method)))
            }
        }
    }

    fn result(&mut self, id: String, result: crate::json::Value) -> Notice {
        match self.pending.remove(&id) {
            Some(Pending::Handshake) => {
                match Capabilities::from_result(&result, Evidence::Simulated) {
                    Ok(caps) => {
                        self.caps = Some(caps.clone());
                        Notice::Ready(caps)
                    }
                    Err(reason) => Notice::Rejected(RejectReason::Malformed(reason)),
                }
            }
            Some(Pending::Status { attempt }) => {
                match result.get("receipt").and_then(crate::json::Value::as_str) {
                    Some(receipt) if !receipt.is_empty() => {
                        self.unknown.remove(&attempt);
                        self.receipts.insert(attempt.clone(), receipt.to_string());
                        Notice::Receipt {
                            attempt,
                            receipt: receipt.to_string(),
                        }
                    }
                    _ => Notice::Response { id, result },
                }
            }
            Some(Pending::Read) | Some(Pending::Turn) => Notice::Response { id, result },
            None if self.fenced.contains(&id) => Notice::Rejected(RejectReason::FencedId(id)),
            None => Notice::Rejected(RejectReason::UnknownId(id)),
        }
    }

    fn approval_requested(&mut self, server_id: String, params: &crate::json::Value) -> Notice {
        let route = match proto::approval_route(params, &self.lease, self.connection) {
            Ok(route) => route,
            Err(reason) => return Notice::Rejected(RejectReason::Unroutable(reason)),
        };
        // The ledger fences both duplicates of this exact route and routes
        // resolved earlier on this connection epoch. A repeated request for
        // the same route is rejected, never silently overwritten.
        if !self.approvals.request(route.clone()) {
            return Notice::Rejected(RejectReason::Replay);
        }
        self.approval_ids.push((route.clone(), server_id));
        Notice::ApprovalRequested(route)
    }

    fn approval_resolved(&mut self, params: &crate::json::Value) -> Notice {
        let route = match proto::approval_route(params, &self.lease, self.connection) {
            Ok(route) => route,
            Err(reason) => return Notice::Rejected(RejectReason::Unroutable(reason)),
        };
        self.approvals.resolve(&route);
        self.approval_ids.retain(|(r, _)| *r != route);
        Notice::ApprovalResolved(route)
    }
}

#[cfg(test)]
mod tests {
    mod regression;
    use super::*;
    use crate::json::Value;
    use crate::transport::Scripted;

    fn lease() -> Lease {
        Lease {
            instance: 7,
            generation: 3,
            id: 1,
        }
    }

    fn permit(gate: &mut Gate, scope: Scope) -> Permit {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = format!(
            "g-{}",
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let permit = Permit {
            id,
            account: "acc".into(),
            profile: "prof".into(),
            thread: "th-1".into(),
            scope,
            expires: 100,
            revision: 1,
        };
        gate.issue(&permit);
        permit
    }

    fn session() -> Session<Scripted> {
        Session::new(Scripted::new(), Gate::at(10), &lease(), "acc", "prof")
    }

    fn caps_result(id: &str) -> Message {
        Message::Result {
            id: id.into(),
            result: Value::from(vec![
                ("serverVersion", "sim-1.0".into()),
                ("protocolVersion", 1.into()),
                (
                    "capabilities",
                    Value::from(vec![
                        ("read", true.into()),
                        ("execute", true.into()),
                        ("approvals", true.into()),
                        ("interrupt", true.into()),
                        ("models", Value::Arr(vec!["sim-model".into()])),
                    ]),
                ),
            ]),
        }
    }

    /// Handshake and process the capability response.
    fn ready(s: &mut Session<Scripted>) -> Capabilities {
        let id = s.handshake().expect("handshake");
        s.transport_mut().feed(&caps_result(&id));
        let notices = s.poll();
        let Some(Notice::Ready(caps)) = notices.into_iter().next() else {
            panic!("expected Ready");
        };
        caps
    }

    fn payload() -> ExecutionPayload {
        ExecutionPayload {
            material_ref: "mat-1".into(),
            instruction: "核对 C 版".into(),
        }
    }

    fn approval_frame(server_id: &str, approval: &str, thread: &str) -> Message {
        Message::Request {
            id: server_id.into(),
            method: proto::ITEM_APPROVAL.into(),
            params: Value::from(vec![
                ("threadId", thread.into()),
                ("turnId", "turn-1".into()),
                ("itemId", "item-1".into()),
                ("approvalId", approval.into()),
            ]),
        }
    }

    fn answer_permit(gate: &mut Gate, approval: &str) -> Permit {
        permit(
            gate,
            Scope::Answer {
                approval: approval.into(),
            },
        )
    }

    fn route_of(notice: &Notice) -> &Route {
        let Notice::ApprovalRequested(route) = notice else {
            panic!("expected ApprovalRequested, got {notice:?}");
        };
        route
    }

    fn written_params(s: &Session<Scripted>, at: usize) -> Value {
        match &s.transport().written_messages()[at] {
            Message::Request { params, .. } | Message::Notification { params, .. } => {
                params.clone()
            }
            Message::Result { result, .. } => result.clone(),
            other => panic!("unexpected frame {other:?}"),
        }
    }

    #[test]
    fn handshake_records_simulated_capabilities() {
        let mut s = session();
        let p = permit(&mut s.gate_mut(), Scope::ReadHistory);
        // Business calls require negotiated capabilities.
        assert_eq!(s.read_history(&p, None), Err(SessionError::NotHandshaken));
        assert_eq!(s.transport().written.len(), 0);
        let id = s.handshake().expect("handshake");
        // A late, unrelated response is refused without touching the session.
        s.transport_mut().feed(&Message::Result {
            id: "req-9".into(),
            result: Value::Null,
        });
        s.transport_mut().feed(&caps_result(&id));
        let notices = s.poll();
        assert_eq!(
            notices[0],
            Notice::Rejected(RejectReason::UnknownId("req-9".into()))
        );
        let Notice::Ready(caps) = &notices[1] else {
            panic!("expected Ready");
        };
        assert_eq!(caps.evidence, Evidence::Simulated);
        assert!(caps.read && caps.execute && caps.approvals && caps.interrupt);
        assert_eq!(s.capabilities(), Some(caps));
    }

    #[test]
    fn read_only_flow_never_emits_execution_frames() {
        let mut s = session();
        let p = permit(&mut s.gate_mut(), Scope::ReadHistory);
        ready(&mut s);
        let id = s.read_history(&p, Some("turn-2")).expect("read");
        assert_eq!(s.transport().written.len(), 2);
        let params = written_params(&s, 1);
        assert_eq!(params.keys(), vec!["threadId", "upTo"]);
        assert_eq!(params.get("threadId").unwrap().as_str(), Some("th-1"));
        assert_eq!(params.get("upTo").unwrap().as_str(), Some("turn-2"));
        s.transport_mut().feed(&Message::Result {
            id,
            result: Value::from(vec![("turns", Value::Arr(vec![]))]),
        });
        assert!(matches!(s.poll().as_slice(), [Notice::Response { .. }]));
        // Reconciliation is a read-only status query too.
        let q = permit(
            &mut s.gate_mut(),
            Scope::Reconcile {
                attempt: "req-1".into(),
            },
        );
        s.reconcile(&q).expect("reconcile");
        // No frame of the whole flow is execution-class.
        for method in s.transport().written_methods() {
            assert!(
                !proto::is_execution(&method) && method != proto::THREAD_RESUME,
                "unexpected method {method}"
            );
        }
        assert_eq!(
            s.transport().written_methods(),
            vec![proto::INITIALIZE, proto::THREAD_READ, proto::REQUEST_STATUS]
        );
    }

    #[test]
    fn gate_denies_every_unqualified_request_before_any_frame() {
        let mut s = session();
        ready(&mut s);
        let frames = |s: &Session<Scripted>| s.transport().written.len();

        // Unknown permit.
        let ghost = Permit {
            id: "never-issued".into(),
            account: "acc".into(),
            profile: "prof".into(),
            thread: "th-1".into(),
            scope: Scope::ReadHistory,
            expires: 100,
            revision: 1,
        };
        assert_eq!(
            s.read_history(&ghost, None),
            Err(SessionError::Gate(GateError::NotPermitted))
        );

        // Expired permit.
        let mut expired = permit(&mut s.gate_mut(), Scope::ReadHistory);
        expired.expires = 10;
        assert_eq!(
            s.read_history(&expired, None),
            Err(SessionError::Gate(GateError::Expired))
        );

        // Revoked permit.
        let revoked = permit(&mut s.gate_mut(), Scope::ReadHistory);
        s.gate_mut().revoke(&revoked.id);
        assert_eq!(
            s.read_history(&revoked, None),
            Err(SessionError::Gate(GateError::Revoked))
        );

        // Stale snapshot: re-issued grant moved the revision.
        let mut stale = permit(&mut s.gate_mut(), Scope::ReadHistory);
        let mut reissued = stale.clone();
        reissued.revision += 1;
        s.gate_mut().issue(&reissued);
        stale.scope = Scope::ReadHistory;
        assert_eq!(
            s.read_history(&stale, None),
            Err(SessionError::Gate(GateError::RevisionMismatch))
        );

        // Wrong account and profile.
        let mut foreign = permit(&mut s.gate_mut(), Scope::ReadHistory);
        foreign.account = "other".into();
        assert_eq!(
            s.read_history(&foreign, None),
            Err(SessionError::Gate(GateError::TargetMismatch))
        );
        let mut foreign_profile = permit(&mut s.gate_mut(), Scope::ReadHistory);
        foreign_profile.profile = "other".into();
        assert_eq!(
            s.read_history(&foreign_profile, None),
            Err(SessionError::Gate(GateError::TargetMismatch))
        );

        // Scope does not match the operation.
        let reconcile = permit(
            &mut s.gate_mut(),
            Scope::Reconcile {
                attempt: "req-1".into(),
            },
        );
        assert_eq!(
            s.read_history(&reconcile, None),
            Err(SessionError::WrongScope)
        );

        assert_eq!(frames(&s), 1);
    }

    #[test]
    fn restricted_execution_envelope_is_minimal_and_gated() {
        let mut s = session();
        let execute = permit(
            &mut s.gate_mut(),
            Scope::Execute {
                turn: "turn-1".into(),
            },
        );
        ready(&mut s);
        let id = s.start_turn(&execute, &payload()).expect("start");
        assert_eq!(s.transport().written.len(), 2);
        let params = written_params(&s, 1);
        assert_eq!(params.keys(), vec!["threadId", "turnId", "input"]);
        let input = params.get("input").unwrap();
        assert_eq!(input.keys(), vec!["materialRef", "instruction"]);
        assert_eq!(input.get("materialRef").unwrap().as_str(), Some("mat-1"));
        s.transport_mut().feed(&Message::Result {
            id,
            result: Value::from(vec![("accepted", true.into())]),
        });
        assert!(matches!(s.poll().as_slice(), [Notice::Response { .. }]));

        // An execute permit cannot drive interrupt or reconcile.
        assert_eq!(s.interrupt(&execute), Err(SessionError::WrongScope));
        assert_eq!(s.reconcile(&execute), Err(SessionError::WrongScope));
        // A read permit cannot start a turn.
        let reader = permit(&mut s.gate_mut(), Scope::ReadHistory);
        assert_eq!(
            s.start_turn(&reader, &payload()),
            Err(SessionError::WrongScope)
        );
        assert_eq!(s.transport().written.len(), 2);
    }

    #[test]
    fn approval_routing_answer_replay_and_cross_thread_isolation() {
        let mut s = session();
        ready(&mut s);
        s.transport_mut()
            .feed(&approval_frame("srv-1", "ap-1", "th-1"));
        let notices = s.poll();
        assert_eq!(notices.len(), 1);
        let route = route_of(&notices[0]).clone();
        assert_eq!(route.lease, lease());
        assert_eq!(route.connection, 1);

        // A route pointing at another thread is not this approval.
        let mut cross = route.clone();
        cross.thread = "th-2".into();
        let mut cross_permit = answer_permit(&mut s.gate_mut(), "ap-1");
        cross_permit.thread = "th-2".into();
        assert_eq!(
            s.answer_approval(&cross_permit, &cross, "allow"),
            Err(SessionError::ApprovalUnknown)
        );
        // A permit for another approval cannot answer this route.
        let other = answer_permit(&mut s.gate_mut(), "ap-9");
        assert_eq!(
            s.answer_approval(&other, &route, "allow"),
            Err(SessionError::ApprovalMismatch)
        );

        // The matching answer carries the approval id and the decision only.
        let answer = answer_permit(&mut s.gate_mut(), "ap-1");
        s.answer_approval(&answer, &route, "allow").expect("answer");
        let written = s.transport().written_messages();
        assert_eq!(written.len(), 2);
        let Message::Result { id, result } = &written[1] else {
            panic!("answer must be a response");
        };
        assert_eq!(id, "srv-1");
        assert_eq!(result.keys(), vec!["approvalId", "decision"]);
        assert_eq!(result.get("decision").unwrap().as_str(), Some("allow"));

        // Re-answering is fenced without emitting anything.
        assert_eq!(
            s.answer_approval(&answer, &route, "deny"),
            Err(SessionError::ApprovalResolved)
        );
        // The peer replaying the same approval is rejected, not re-inserted.
        s.transport_mut()
            .feed(&approval_frame("srv-2", "ap-1", "th-1"));
        assert_eq!(s.poll(), vec![Notice::Rejected(RejectReason::Replay)]);
        assert_eq!(s.transport().written.len(), 2);
    }

    #[test]
    fn peer_resolved_approval_fences_late_answers() {
        let mut s = session();
        ready(&mut s);
        s.transport_mut()
            .feed(&approval_frame("srv-1", "ap-2", "th-1"));
        let notices = s.poll();
        let route = route_of(&notices[0]).clone();
        // The peer resolves it before we answer.
        s.transport_mut().feed(&Message::Notification {
            method: proto::APPROVAL_RESOLVED.into(),
            params: Value::from(vec![
                ("threadId", "th-1".into()),
                ("turnId", "turn-1".into()),
                ("itemId", "item-1".into()),
                ("approvalId", "ap-2".into()),
            ]),
        });
        let notices = s.poll();
        assert_eq!(notices, vec![Notice::ApprovalResolved(route.clone())]);
        let answer = answer_permit(&mut s.gate_mut(), "ap-2");
        assert_eq!(
            s.answer_approval(&answer, &route, "allow"),
            Err(SessionError::ApprovalResolved)
        );
        // A replay of the resolved approval is rejected, not re-inserted.
        s.transport_mut()
            .feed(&approval_frame("srv-3", "ap-2", "th-1"));
        assert_eq!(s.poll(), vec![Notice::Rejected(RejectReason::Replay)]);
        // Only the handshake frame ever left the process.
        assert_eq!(s.transport().written.len(), 1);
    }

    #[test]
    fn reconnect_fences_in_flight_and_never_resends() {
        let mut s = session();
        ready(&mut s);
        // One in-flight turn and one pending approval on connection 1.
        let execute = permit(
            &mut s.gate_mut(),
            Scope::Execute {
                turn: "turn-1".into(),
            },
        );
        let attempt = s.start_turn(&execute, &payload()).expect("start");
        s.transport_mut()
            .feed(&approval_frame("srv-1", "ap-1", "th-1"));
        let notices = s.poll();
        let route = route_of(&notices[0]).clone();
        let answer = answer_permit(&mut s.gate_mut(), "ap-1");

        s.transport_mut().disconnect();
        assert_eq!(s.poll(), vec![Notice::Disconnected]);
        assert!(s.unknown_attempts().contains(&attempt));
        assert_eq!(
            s.start_turn(&execute, &payload()),
            Err(SessionError::NotConnected)
        );

        // Reconnect writes nothing: no resume, no resend, no auto handshake.
        let next = Scripted::new();
        s.reconnect(next).expect("reconnect");
        assert_eq!(s.connection_epoch(), 2);
        assert_eq!(s.transport().written.len(), 0);
        // A late response from the old connection is fenced.
        s.transport_mut().feed(&Message::Result {
            id: attempt.clone(),
            result: Value::from(vec![("receipt", "late".into())]),
        });
        assert_eq!(
            s.poll(),
            vec![Notice::Rejected(RejectReason::FencedId(attempt.clone()))]
        );
        assert_eq!(s.receipt(&attempt), None);
        // The old connection's pending approval can no longer be answered.
        assert_eq!(
            s.answer_approval(&answer, &route, "allow"),
            Err(SessionError::NotHandshaken)
        );
        // Explicit handshake on the new epoch, then read-only reconciliation.
        ready(&mut s);
        assert_eq!(
            s.answer_approval(&answer, &route, "allow"),
            Err(SessionError::ApprovalUnknown)
        );
        let reconcile = permit(
            &mut s.gate_mut(),
            Scope::Reconcile {
                attempt: attempt.clone(),
            },
        );
        s.reconcile(&reconcile).expect("reconcile");
        assert_eq!(
            s.transport().written_methods(),
            vec![proto::INITIALIZE, proto::REQUEST_STATUS]
        );
    }

    #[test]
    fn reconcile_counts_queries_and_stays_unknown_without_receipt() {
        let mut s = session();
        ready(&mut s);
        let execute = permit(
            &mut s.gate_mut(),
            Scope::Execute {
                turn: "turn-1".into(),
            },
        );
        let attempt = s.start_turn(&execute, &payload()).expect("start");
        s.transport_mut().disconnect();
        s.poll();
        s.reconnect(Scripted::new()).expect("reconnect");
        ready(&mut s);

        let reconcile = permit(
            &mut s.gate_mut(),
            Scope::Reconcile {
                attempt: attempt.clone(),
            },
        );
        // Every active check is exactly one read-only query.
        let q1 = s.reconcile(&reconcile).expect("first query");
        let q2 = s.reconcile(&reconcile).expect("second query");
        assert_eq!(s.transport().written_methods().len(), 3);
        let params = written_params(&s, 2);
        assert_eq!(params.keys(), vec!["requestId"]);
        assert_eq!(
            params.get("requestId").unwrap().as_str(),
            Some(attempt.as_str())
        );

        // A reply without a receipt keeps the attempt unknown.
        s.transport_mut().feed(&Message::Result {
            id: q1,
            result: Value::from(vec![("status", "running".into())]),
        });
        assert!(matches!(s.poll().as_slice(), [Notice::Response { .. }]));
        assert_eq!(s.receipt(&attempt), None);
        assert!(s.unknown_attempts().contains(&attempt));

        // A matching receipt settles exactly this attempt.
        s.transport_mut().feed(&Message::Result {
            id: q2,
            result: Value::from(vec![("receipt", "native/9".into())]),
        });
        assert_eq!(
            s.poll(),
            vec![Notice::Receipt {
                attempt: attempt.clone(),
                receipt: "native/9".into(),
            }]
        );
        assert_eq!(s.receipt(&attempt).map(String::as_str), Some("native/9"));
        assert!(!s.unknown_attempts().contains(&attempt));

        // Revoked or expired read permission: zero further queries.
        let revoked = permit(
            &mut s.gate_mut(),
            Scope::Reconcile {
                attempt: attempt.clone(),
            },
        );
        s.gate_mut().revoke(&revoked.id);
        let before = s.transport().written.len();
        assert_eq!(
            s.reconcile(&revoked),
            Err(SessionError::Gate(GateError::Revoked))
        );
        assert_eq!(s.transport().written.len(), before);
    }

    #[test]
    fn exit_fences_the_generation_and_read_only_reconcile_continues_elsewhere() {
        let mut s = session();
        ready(&mut s);
        let execute = permit(
            &mut s.gate_mut(),
            Scope::Execute {
                turn: "turn-1".into(),
            },
        );
        let attempt = s.start_turn(&execute, &payload()).expect("start");
        s.transport_mut().exited();
        assert_eq!(s.poll(), vec![Notice::Exited]);
        assert!(s.unknown_attempts().contains(&attempt));
        // The exited generation can never send again.
        assert_eq!(
            s.start_turn(&execute, &payload()),
            Err(SessionError::Exited)
        );
        let reader = permit(&mut s.gate_mut(), Scope::ReadHistory);
        assert_eq!(s.read_history(&reader, None), Err(SessionError::Exited));
        assert_eq!(s.handshake(), Err(SessionError::Exited));
        assert!(matches!(
            s.reconnect(Scripted::new()),
            Err(SessionError::Exited)
        ));

        // The replacement instance generation reconciles the original
        // attempt read-only; without a receipt it stays unknown.
        let mut replacement = Session::new(
            Scripted::new(),
            Gate::at(11),
            &Lease {
                instance: 7,
                generation: 4,
                id: 2,
            },
            "acc",
            "prof",
        );
        ready(&mut replacement);
        let reconcile = permit(
            &mut replacement.gate_mut(),
            Scope::Reconcile {
                attempt: attempt.clone(),
            },
        );
        let q = replacement.reconcile(&reconcile).expect("reconcile");
        replacement.transport_mut().feed(&Message::Result {
            id: q,
            result: Value::from(vec![("status", "unknown".into())]),
        });
        assert!(matches!(
            replacement.poll().as_slice(),
            [Notice::Response { .. }]
        ));
        assert_eq!(replacement.receipt(&attempt), None);
        for method in replacement.transport().written_methods() {
            assert!(proto::is_read_only(&method) || method == proto::INITIALIZE);
        }
    }

    #[test]
    fn unsolicited_execution_taints_isolation_but_read_only_survives() {
        let mut s = session();
        ready(&mut s);
        // A turn start we never sent arrives: the channel cannot be isolated.
        s.transport_mut().feed(&Message::Notification {
            method: proto::TURN_START.into(),
            params: Value::Null,
        });
        assert_eq!(
            s.poll(),
            vec![Notice::Rejected(RejectReason::Unexpected(
                proto::TURN_START.into()
            ))]
        );
        assert!(s.is_tainted());

        // Explicit failure for everything with side effects, zero frames.
        let execute = permit(
            &mut s.gate_mut(),
            Scope::Execute {
                turn: "turn-1".into(),
            },
        );
        let stop = permit(
            &mut s.gate_mut(),
            Scope::Interrupt {
                turn: "turn-1".into(),
            },
        );
        let before = s.transport().written.len();
        assert_eq!(
            s.start_turn(&execute, &payload()),
            Err(SessionError::IsolationUnavailable)
        );
        assert_eq!(s.interrupt(&stop), Err(SessionError::IsolationUnavailable));
        assert_eq!(s.transport().written.len(), before);

        // Read-only queries keep working.
        let reader = permit(&mut s.gate_mut(), Scope::ReadHistory);
        s.read_history(&reader, None).expect("read-only survives");
        assert_eq!(
            s.transport().written_methods().last().unwrap(),
            proto::THREAD_READ
        );
    }

    #[test]
    fn interrupt_targets_exactly_the_permitted_turn() {
        let mut s = session();
        ready(&mut s);
        let first = permit(
            &mut s.gate_mut(),
            Scope::Interrupt {
                turn: "turn-1".into(),
            },
        );
        s.interrupt(&first).expect("interrupt");
        let mut second = permit(
            &mut s.gate_mut(),
            Scope::Interrupt {
                turn: "turn-9".into(),
            },
        );
        second.thread = "th-2".into();
        s.gate_mut().issue(&second);
        s.interrupt(&second).expect("interrupt other thread");
        assert_eq!(s.transport().written.len(), 3);
        let first_params = written_params(&s, 1);
        assert_eq!(first_params.keys(), vec!["threadId", "turnId"]);
        assert_eq!(first_params.get("threadId").unwrap().as_str(), Some("th-1"));
        assert_eq!(first_params.get("turnId").unwrap().as_str(), Some("turn-1"));
        let second_params = written_params(&s, 2);
        assert_eq!(second_params.keys(), vec!["threadId", "turnId"]);
        assert_eq!(
            second_params.get("threadId").unwrap().as_str(),
            Some("th-2")
        );
        assert_eq!(
            second_params.get("turnId").unwrap().as_str(),
            Some("turn-9")
        );

        // A permit scoped to another account interrupts nothing.
        let mut foreign = permit(
            &mut s.gate_mut(),
            Scope::Interrupt {
                turn: "turn-1".into(),
            },
        );
        foreign.account = "other".into();
        assert_eq!(
            s.interrupt(&foreign),
            Err(SessionError::Gate(GateError::TargetMismatch))
        );
        assert_eq!(s.transport().written.len(), 3);
    }

    #[test]
    fn unroutable_approval_frames_are_rejected() {
        let mut s = session();
        ready(&mut s);
        // Missing item attribution cannot be routed or answered.
        s.transport_mut().feed(&Message::Request {
            id: "srv-1".into(),
            method: proto::ITEM_APPROVAL.into(),
            params: Value::from(vec![
                ("threadId", "th-1".into()),
                ("approvalId", "ap-1".into()),
            ]),
        });
        assert!(matches!(
            s.poll().as_slice(),
            [Notice::Rejected(RejectReason::Unroutable(_))]
        ));
        // A capability set without approvals refuses answers up front.
        let mut limited = session();
        let id = limited.handshake().expect("handshake");
        limited.transport_mut().feed(&Message::Result {
            id,
            result: Value::from(vec![
                ("serverVersion", "sim-1.0".into()),
                ("protocolVersion", 1.into()),
                (
                    "capabilities",
                    Value::from(vec![
                        ("read", true.into()),
                        ("execute", false.into()),
                        ("approvals", false.into()),
                        ("interrupt", false.into()),
                    ]),
                ),
            ]),
        });
        assert!(matches!(limited.poll().as_slice(), [Notice::Ready(_)]));
        let execute = permit(
            &mut limited.gate_mut(),
            Scope::Execute {
                turn: "turn-1".into(),
            },
        );
        assert_eq!(
            limited.start_turn(&execute, &payload()),
            Err(SessionError::Capability("execute"))
        );
        let stop = permit(
            &mut limited.gate_mut(),
            Scope::Interrupt {
                turn: "turn-1".into(),
            },
        );
        assert_eq!(
            limited.interrupt(&stop),
            Err(SessionError::Capability("interrupt"))
        );
        // Denied before any frame: only the handshake left the process.
        assert_eq!(limited.transport().written.len(), 1);
    }

    #[test]
    fn deep_hostile_frame_is_rejected_and_the_session_survives() {
        let mut s = session();
        ready(&mut s);
        // 5000 nested brackets must return a controlled rejection through
        // the real poll() entry, never crash the process.
        s.transport_mut().feed_bytes("[".repeat(5000).as_bytes());
        s.transport_mut().feed_bytes(b"\n");
        let notices = s.poll();
        assert!(matches!(
            notices.as_slice(),
            [Notice::Rejected(RejectReason::Malformed(_))]
        ));
        // The connection keeps serving read-only calls afterwards.
        let reader = permit(&mut s.gate_mut(), Scope::ReadHistory);
        s.read_history(&reader, None).expect("session survives");
        assert_eq!(
            s.transport().written_methods().last().unwrap(),
            proto::THREAD_READ
        );
    }

    #[test]
    fn same_approval_id_on_different_items_never_cross_routes() {
        let mut s = session();
        ready(&mut s);
        // Two concurrent approvals share approval id ap-1 but differ by item.
        s.transport_mut().feed(&Message::Request {
            id: "srv-1".into(),
            method: proto::ITEM_APPROVAL.into(),
            params: Value::from(vec![
                ("threadId", "th-1".into()),
                ("turnId", "turn-1".into()),
                ("itemId", "item-1".into()),
                ("approvalId", "ap-1".into()),
            ]),
        });
        s.transport_mut().feed(&Message::Request {
            id: "srv-2".into(),
            method: proto::ITEM_APPROVAL.into(),
            params: Value::from(vec![
                ("threadId", "th-1".into()),
                ("turnId", "turn-1".into()),
                ("itemId", "item-2".into()),
                ("approvalId", "ap-1".into()),
            ]),
        });
        let notices = s.poll();
        assert_eq!(notices.len(), 2);
        let item1 = route_of(&notices[0]).clone();
        let item2 = route_of(&notices[1]).clone();
        assert_eq!(item1.item, "item-1");
        assert_eq!(item2.item, "item-2");
        let answer = answer_permit(&mut s.gate_mut(), "ap-1");
        // Interleaved order: answer item-2 first, then item-1.
        s.answer_approval(&answer, &item2, "deny")
            .expect("answer item-2");
        s.answer_approval(&answer, &item1, "allow")
            .expect("answer item-1");
        let written = s.transport().written_messages();
        assert_eq!(written.len(), 3);
        // Each answer went to exactly its own server request.
        let Message::Result { id, result } = &written[1] else {
            panic!("answer frame");
        };
        assert_eq!(id, "srv-2");
        assert_eq!(result.get("decision").and_then(Value::as_str), Some("deny"));
        let Message::Result { id, result } = &written[2] else {
            panic!("answer frame");
        };
        assert_eq!(id, "srv-1");
        assert_eq!(
            result.get("decision").and_then(Value::as_str),
            Some("allow")
        );
        // Each route answers exactly once; a second answer emits nothing.
        assert_eq!(
            s.answer_approval(&answer, &item2, "allow"),
            Err(SessionError::ApprovalResolved)
        );
        assert_eq!(
            s.answer_approval(&answer, &item1, "deny"),
            Err(SessionError::ApprovalResolved)
        );
        assert_eq!(s.transport().written.len(), 3);
        // A replay of either resolved route is rejected, not re-inserted.
        s.transport_mut().feed(&Message::Request {
            id: "srv-9".into(),
            method: proto::ITEM_APPROVAL.into(),
            params: Value::from(vec![
                ("threadId", "th-1".into()),
                ("turnId", "turn-1".into()),
                ("itemId", "item-2".into()),
                ("approvalId", "ap-1".into()),
            ]),
        });
        assert_eq!(s.poll(), vec![Notice::Rejected(RejectReason::Replay)]);
    }

    #[test]
    fn reconnect_without_disconnect_event_fences_in_flight() {
        let mut s = session();
        ready(&mut s);
        let execute = permit(
            &mut s.gate_mut(),
            Scope::Execute {
                turn: "turn-1".into(),
            },
        );
        let attempt = s.start_turn(&execute, &payload()).expect("start");
        // Reconnect directly, without any disconnect event.
        s.reconnect(Scripted::new()).expect("reconnect");
        // The in-flight attempt is unknown and fenced; nothing is resent.
        assert!(s.unknown_attempts().contains(&attempt));
        assert_eq!(s.transport().written.len(), 0);
        s.transport_mut().feed(&Message::Result {
            id: attempt.clone(),
            result: Value::from(vec![("receipt", "late".into())]),
        });
        assert_eq!(
            s.poll(),
            vec![Notice::Rejected(RejectReason::FencedId(attempt.clone()))]
        );
        assert_eq!(s.receipt(&attempt), None);
        // After the explicit handshake, read-only reconciliation works.
        ready(&mut s);
        let reconcile = permit(
            &mut s.gate_mut(),
            Scope::Reconcile {
                attempt: attempt.clone(),
            },
        );
        s.reconcile(&reconcile).expect("reconcile");
        assert_eq!(
            s.transport().written_methods(),
            vec![proto::INITIALIZE, proto::REQUEST_STATUS]
        );
    }

    #[test]
    fn revoked_grant_cannot_be_reactivated_by_an_old_snapshot() {
        let mut s = session();
        let reader = permit(&mut s.gate_mut(), Scope::ReadHistory);
        ready(&mut s);
        s.gate_mut().revoke(&reader.id);
        // Re-issuing the stale snapshot is rejected by the high-water mark.
        s.gate_mut().issue(&reader);
        let before = s.transport().written.len();
        assert_eq!(
            s.read_history(&reader, None),
            Err(SessionError::Gate(GateError::Revoked))
        );
        assert_eq!(s.transport().written.len(), before);
        // Issuing an even older revision is ignored as well.
        let mut older = reader.clone();
        older.revision = 0;
        s.gate_mut().issue(&older);
        assert_eq!(
            s.read_history(&reader, None),
            Err(SessionError::Gate(GateError::Revoked))
        );
        // Only a strictly higher revision re-grants.
        let mut renewed = reader.clone();
        renewed.revision = 3;
        s.gate_mut().issue(&renewed);
        s.read_history(&renewed, None).expect("renewed grant");
        assert_eq!(s.transport().written.len(), before + 1);
    }

    #[test]
    fn request_ids_stay_strictly_monotonic_across_reconnect() {
        let num = |id: &str| {
            id.strip_prefix("req-")
                .and_then(|n| n.parse::<u64>().ok())
                .expect("request id shape")
        };
        let mut s = session();
        let h1 = s.handshake().expect("handshake");
        s.transport_mut().feed(&caps_result(&h1));
        s.poll();
        let reader = permit(&mut s.gate_mut(), Scope::ReadHistory);
        let r1 = s.read_history(&reader, None).expect("read");
        assert!(num(&r1) > num(&h1));
        s.transport_mut().disconnect();
        s.poll();
        s.reconnect(Scripted::new()).expect("reconnect");
        // Lock: reconnect must never reset or reuse request ids.
        let h2 = s.handshake().expect("second handshake");
        assert!(num(&h2) > num(&r1));
        s.transport_mut().feed(&caps_result(&h2));
        s.poll();
        let r2 = s.read_history(&reader, None).expect("second read");
        assert!(num(&r2) > num(&h2));
    }
}
