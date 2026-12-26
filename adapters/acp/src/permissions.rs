use crate::{rpc, Error, Scope};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Preserve the JSON-RPC id type. A permission belongs to this connection and
/// tool call even if another chat or generation shows the same native ids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permission {
    pub scope: Scope,
    pub session: String,
    pub request: Value,
    pub call: String,
    pub reject_once: String,
    // Never reconstruct a ticket from a UI selection or peer-supplied fields.
    issued: Arc<()>,
}

#[derive(Default)]
pub(super) struct Requests {
    // At capacity, stop accepting requests instead of evicting replay protection.
    by_id: HashMap<Value, Option<Permission>>,
}

pub(super) enum Answer {
    RejectOnce,
    Cancelled,
}

impl Requests {
    const LIMIT: usize = 256;

    fn known_or_room(&self, id: &Value) -> bool {
        self.by_id.len() < Self::LIMIT || self.by_id.contains_key(id)
    }

    pub(super) fn invalidate(&mut self, id: Value) {
        if rpc::request_id(&id) && self.known_or_room(&id) {
            self.by_id.insert(id, None);
        }
    }

    pub(super) fn register(
        &mut self,
        scope: &Scope,
        live: Option<&str>,
        frame: &Value,
    ) -> Result<Permission, Error> {
        let request = &frame["id"];
        if !rpc::request_id(request) {
            return Err(Error::Malformed);
        }
        // At capacity new ids cannot enter. Conflicts with existing ids must
        // still revoke their tickets even when every slot is occupied.
        if !self.known_or_room(request) {
            return Err(Error::Limit);
        }
        // Reserve before validation. Only a first valid request creates a
        // ticket. Any ambiguity leaves a tombstone for this connection.
        let previous = self.by_id.insert(request.clone(), None);
        let pending = parse_permission(scope, live, frame)?;
        if let Some(old) = previous {
            if let Some(old) = old {
                if old != pending {
                    return Err(Error::Mismatch);
                }
                // An identical replay must not replace the original ticket.
                self.by_id.insert(request.clone(), Some(old));
            }
            return Err(Error::Duplicate);
        }
        self.by_id.insert(request.clone(), Some(pending.clone()));
        Ok(pending)
    }

    pub(super) fn has_pending(&self) -> bool {
        self.by_id.values().any(Option::is_some)
    }

    pub(super) fn retire_pending(&mut self) {
        for slot in self.by_id.values_mut() {
            *slot = None;
        }
    }

    pub(super) fn answer(&mut self, request: &Permission, answer: Answer) -> Result<Value, Error> {
        let slot = self
            .by_id
            .get_mut(&request.request)
            .ok_or(Error::Mismatch)?;
        let pending = slot.as_ref().ok_or(Error::Duplicate)?;
        if pending != request || !Arc::ptr_eq(&pending.issued, &request.issued) {
            return Err(Error::Mismatch);
        }
        *slot = None;
        let outcome = match answer {
            Answer::RejectOnce => json!({"outcome":"selected","optionId":request.reject_once}),
            Answer::Cancelled => json!({"outcome":"cancelled"}),
        };
        Ok(json!({"jsonrpc":"2.0","id":request.request,"result":{"outcome":outcome}}))
    }
}

fn parse_permission(scope: &Scope, live: Option<&str>, frame: &Value) -> Result<Permission, Error> {
    if frame["method"] != "session/request_permission" {
        return Err(Error::Unsupported);
    }
    let session = live.ok_or(Error::State)?;
    let params = &frame["params"];
    if params["sessionId"] != session {
        return Err(Error::Mismatch);
    }
    rpc::check_session_hints(frame, Some(session))?;
    Ok(Permission {
        issued: Arc::new(()),
        scope: scope.clone(),
        session: session.to_owned(),
        request: frame["id"].clone(),
        call: rpc::text(&params["toolCall"]["toolCallId"])?.to_owned(),
        reject_once: reject_option(params)?.to_owned(),
    })
}

fn reject_option(params: &Value) -> Result<&str, Error> {
    let mut seen = HashSet::new();
    let mut reject = None;
    for option in params["options"].as_array().ok_or(Error::Malformed)? {
        let option_id = rpc::text(&option["optionId"])?;
        if !seen.insert(option_id) {
            return Err(Error::Mismatch);
        }
        match rpc::text(&option["kind"])? {
            "reject_once" if reject.is_none() => reject = Some(option_id),
            "allow_once" | "allow_always" | "reject_always" => (),
            _ => return Err(Error::Unsupported),
        }
    }
    reject.ok_or(Error::Unsupported)
}
