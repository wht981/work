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

impl Requests {
    pub(super) fn register(
        &mut self,
        scope: &Scope,
        session: &str,
        frame: &Value,
    ) -> Result<Permission, Error> {
        let request = &frame["id"];
        if !request.is_i64() && !request.as_str().is_some_and(rpc::id) {
            return Err(Error::Malformed);
        }
        let params = &frame["params"];
        let call = rpc::text(&params["toolCall"]["toolCallId"]);
        let rejection = reject_option(params);
        if let Some(slot) = self.by_id.get_mut(request) {
            // A reused id may now name another action, or the old reject
            // option may now mean allow. Never answer either interpretation.
            if let Some(old) = slot {
                if call != Ok(old.call.as_str()) || rejection != Ok(old.reject_once.as_str()) {
                    *slot = None;
                    return Err(Error::Mismatch);
                }
            }
            return Err(Error::Duplicate);
        }
        if self.by_id.len() >= 256 {
            return Err(Error::Limit);
        }
        let pending = Permission {
            issued: Arc::new(()),
            scope: scope.clone(),
            session: session.to_owned(),
            request: request.clone(),
            call: call?.to_owned(),
            reject_once: rejection?.to_owned(),
        };
        self.by_id.insert(request.clone(), Some(pending.clone()));
        Ok(pending)
    }

    pub(super) fn reject(&mut self, request: &Permission) -> Result<Value, Error> {
        let slot = self
            .by_id
            .get_mut(&request.request)
            .ok_or(Error::Mismatch)?;
        let pending = slot.as_ref().ok_or(Error::Duplicate)?;
        if pending != request || !Arc::ptr_eq(&pending.issued, &request.issued) {
            return Err(Error::Mismatch);
        }
        *slot = None;
        Ok(json!({"jsonrpc":"2.0","id":request.request,
            "result":{"outcome":{"outcome":"selected","optionId":request.reject_once}}}))
    }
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
