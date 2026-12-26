//! One approval authority shared by the scripted and byte-stream drivers.
use super::{Gate, GateError, Lease, Notice, Permit, RejectReason, Route, Scope, SessionError};
use crate::{proto, Approvals, Value};
use std::collections::BTreeSet;

pub(crate) struct Routing {
    pub gate: Gate,
    pub lease: Lease,
    pub connection: u64,
    account: String,
    profile: String,
    approvals: Approvals,
    server_ids: BTreeSet<String>,
}

impl Routing {
    pub fn new(
        mut gate: Gate,
        lease: &Lease,
        connection: u64,
        account: &str,
        profile: &str,
    ) -> Self {
        gate.attach();
        let mut approvals = Approvals::default();
        approvals.connect(lease, connection);
        Self {
            gate,
            lease: lease.clone(),
            connection,
            account: account.into(),
            profile: profile.into(),
            approvals,
            server_ids: BTreeSet::new(),
        }
    }

    pub fn check(&self, permit: &Permit, thread: &str) -> Result<(), SessionError> {
        self.gate
            .check(permit, &self.account, &self.profile, thread)
            .map_err(SessionError::Gate)
    }

    pub fn wrong_origin(&self, params: &Value) -> bool {
        [("accountId", &self.account), ("profileId", &self.profile)]
            .iter()
            .any(|(field, expected)| {
                params
                    .get(field)
                    .is_some_and(|v| v.as_str() != Some(expected))
            })
    }

    pub fn route(&self, params: &Value) -> Result<Route, RejectReason> {
        if self.wrong_origin(params) {
            return Err(RejectReason::Unroutable("approval origin mismatch".into()));
        }
        proto::approval_route(params, &self.lease, self.connection)
            .map_err(RejectReason::Unroutable)
    }

    pub fn request(&mut self, server_id: String, route: Result<Route, RejectReason>) -> Notice {
        if matches!(&route, Ok(r) if self.gate.pending_route(&server_id) == Some(r)) {
            return Notice::Rejected(RejectReason::Replay);
        }
        // A partial or conflicting request must also reserve its id. Otherwise
        // the original response could be delivered to a different request.
        if server_id.trim().is_empty() || !self.server_ids.insert(server_id.clone()) {
            if let Some(old) = self.gate.withdraw_request(&server_id) {
                self.approvals.resolve(&old);
            }
            return Notice::Rejected(RejectReason::Unroutable("ambiguous request id".into()));
        }
        let route = match route {
            Ok(route) => route,
            Err(reason) => return Notice::Rejected(reason),
        };
        if !self.approvals.request(route.clone()) {
            return Notice::Rejected(RejectReason::Replay);
        }
        self.gate.register(server_id, route.clone());
        Notice::ApprovalRequested(route)
    }

    pub fn resolve(&mut self, route: Route) -> Notice {
        self.approvals.resolve(&route);
        self.gate.retire(&route);
        Notice::ApprovalResolved(route)
    }

    pub fn observed_resolution(&mut self, key: &str) -> Option<Route> {
        // A resolution can outrun replay of the corresponding request.
        self.server_ids.insert(key.to_owned());
        self.gate.pending_route(key).cloned()
    }

    pub fn retire_turn(&mut self, thread: &str, turn: &str) {
        let routes: Vec<_> = self
            .server_ids
            .iter()
            .filter_map(|id| self.gate.pending_route(id))
            .filter(|route| route.thread == thread && route.turn == turn)
            .cloned()
            .collect();
        for route in routes {
            self.resolve(route);
        }
    }

    pub fn answer(&mut self, permit: &Permit, route: &Route) -> Result<String, SessionError> {
        let Scope::Answer { approval } = &permit.scope else {
            return Err(SessionError::WrongScope);
        };
        if *approval != route.approval {
            return Err(SessionError::ApprovalMismatch);
        }
        if route.lease != self.lease || route.connection != self.connection {
            return Err(SessionError::ApprovalUnknown);
        }
        self.check(permit, &route.thread)?;
        if self.approvals.is_resolved(route) {
            return Err(SessionError::ApprovalResolved);
        }
        if !self.approvals.is_pending(route) {
            return Err(SessionError::ApprovalUnknown);
        }
        let server_id = self
            .gate
            .request_for(permit, route)
            .ok_or(SessionError::ApprovalMismatch)?
            .to_owned();
        if !self.approvals.answer(route) {
            return Err(SessionError::ApprovalUnknown);
        }
        self.gate.retire(route);
        Ok(server_id)
    }

    pub fn fence(&mut self) {
        self.gate.fence_writes();
        self.server_ids.clear();
    }

    pub fn replace_instance(
        &mut self,
        lease: &Lease,
        epoch: u64,
        config: &handoff::Config,
    ) -> Result<(), SessionError> {
        if self.account != config.account
            || self.profile != config.profile
            || (self.lease.instance == lease.instance && lease.generation <= self.lease.generation)
            || epoch == 0
            || !self.approvals.connect(lease, epoch)
        {
            return Err(SessionError::Gate(GateError::TargetMismatch));
        }
        self.gate.fence_instance();
        self.connection = epoch;
        self.lease = lease.clone();
        Ok(())
    }

    pub fn exit(&mut self) {
        self.approvals.exit(&handoff::Exit {
            instance: self.lease.instance,
            generation: self.lease.generation,
            affected: vec![self.lease.clone()],
        });
    }

    pub fn reconnect(&mut self, epoch: u64) -> Result<(), SessionError> {
        if !self.approvals.connect(&self.lease, epoch) {
            return Err(SessionError::Gate(GateError::TargetMismatch));
        }
        self.connection = epoch;
        Ok(())
    }
}
