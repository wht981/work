//! Incoming application approvals belong to one negotiated connection.
//! Keep JSON-RPC server request ids distinct from approval ids.
use super::{Notice, RejectReason, Session, Transport};
use crate::{proto, Value};
use handoff::Route;

impl<T: Transport> Session<T> {
    fn incoming_route(&self, params: &Value) -> Result<Route, RejectReason> {
        if !self.caps.as_ref().is_some_and(|caps| caps.approvals) {
            return Err(RejectReason::Unroutable(
                "approval channel not ready".into(),
            ));
        }
        proto::approval_route(params, &self.lease, self.connection)
            .map_err(RejectReason::Unroutable)
    }

    pub(super) fn approval_requested(&mut self, server_id: String, params: &Value) -> Notice {
        let route = self.incoming_route(params);
        if matches!(&route, Ok(r) if self.gate.pending_route(&server_id) == Some(r)) {
            return Notice::Rejected(RejectReason::Replay);
        }
        // Once negotiated, even an incomplete request occupies its id.
        // Frames before the handshake cannot reserve future request ids.
        if self.caps.is_some()
            && (server_id.trim().is_empty() || !self.server_ids.insert(server_id.clone()))
        {
            // Collision: neither route can be answered safely on this id.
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

    pub(super) fn approval_resolved(&mut self, params: &Value) -> Notice {
        let route = match self.incoming_route(params) {
            Ok(route) => route,
            Err(reason) => return Notice::Rejected(reason),
        };
        self.approvals.resolve(&route);
        self.gate.retire(&route);
        Notice::ApprovalResolved(route)
    }
}
