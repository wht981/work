//! Kimi multiplexes questions and approvals. Only a narrow Bash fixture
//! with a matching live pending tool is eligible for explicit rejection.
use super::Update;
use crate::{rpc, Error, Permission, Protocol};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, PartialEq, Eq)]
pub enum ToolStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Unknown,
}

enum Call {
    Pending(Option<Box<str>>),
    Reserved { request: Value, intent: Intent },
    Closed,
}

#[derive(Default)]
pub(super) struct Tools(HashMap<String, Call>);

fn pending_shell(tool: &Value) -> bool {
    tool["kind"] == "execute" && tool["title"] == "Bash" && tool["status"] == "pending"
}

fn fields(v: &Value, allowed: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|obj| obj.keys().all(|k| allowed.contains(&k.as_str())))
}

// Keep only the bounded distinction the shared ticket does not contain.
// The action can include a command. Do not log, expose or persist it.
#[derive(PartialEq, Eq)]
struct Intent {
    action: Box<str>,
    allow_id: Box<str>,
}

fn action_text(tool: &Value) -> Option<&str> {
    let [action] = tool["content"].as_array()?.as_slice() else {
        return None;
    };
    if !fields(action, &["type", "content"])
        || action["type"] != "content"
        || !fields(&action["content"], &["type", "text"])
        || action["content"]["type"] != "text"
    {
        return None;
    }
    let text = action["content"]["text"]
        .as_str()?
        .strip_prefix("Requesting approval to ")?;
    (!text.trim().is_empty() && text.len() <= 4096).then_some(text)
}

impl Call {
    fn observe(body: &Value) -> Self {
        if body["sessionUpdate"] != "tool_call"
            || !pending_shell(body)
            || !fields(
                body,
                &[
                    "sessionUpdate",
                    "toolCallId",
                    "kind",
                    "title",
                    "status",
                    "content",
                ],
            )
        {
            return Self::Closed;
        }
        // An omitted action supplies no evidence. An explicit but ambiguous
        // action conflicts with the narrow approval form we support.
        match body.get("content") {
            None => Self::Pending(None),
            Some(_) => match action_text(body) {
                Some(text) => Self::Pending(Some(text.into())),
                None => Self::Closed,
            },
        }
    }

    fn refresh(&mut self, update: Self) {
        match (&*self, &update) {
            (Self::Closed, _) | (_, Self::Pending(None)) => {}
            (Self::Pending(None), _) => *self = update,
            (Self::Pending(Some(old)), Self::Pending(Some(new))) if old == new => {}
            (Self::Reserved { intent, .. }, Self::Pending(Some(new))) if intent.action == *new => {}
            _ => *self = Self::Closed,
        }
    }
}

fn denial(frame: &Value) -> Option<Intent> {
    if !fields(frame, &["jsonrpc", "id", "method", "params"]) {
        return None;
    }
    let params = &frame["params"];
    let tool = &params["toolCall"];
    if !fields(params, &["sessionId", "toolCall", "options"])
        || !pending_shell(tool)
        || !fields(tool, &["toolCallId", "kind", "title", "status", "content"])
    {
        return None;
    }
    let text = action_text(tool)?;
    // The common ledger already requires a unique reject_once and unique ids.
    let options = params["options"].as_array()?;
    if options.len() != 2
        || !options.iter().all(|o| {
            fields(o, &["kind", "optionId", "name"])
                && matches!(
                    (o["kind"].as_str(), o["name"].as_str()),
                    (Some("allow_once"), Some("Allow once"))
                        | (Some("reject_once"), Some("Reject once"))
                )
        })
    {
        return None;
    }
    let allow = options.iter().find(|o| o["kind"] == "allow_once")?;
    Some(Intent {
        action: text.into(),
        allow_id: allow["optionId"].as_str()?.into(),
    })
}

impl Tools {
    pub(super) fn observe(&mut self, body: &Value) -> Result<Update, Error> {
        let id = rpc::text(&body["toolCallId"])?;
        let status = match body["status"].as_str() {
            Some("pending") => ToolStatus::Pending,
            Some("in_progress") => ToolStatus::Running,
            Some("completed") => ToolStatus::Completed,
            Some("failed") => ToolStatus::Failed,
            _ => ToolStatus::Unknown,
        };
        // Input while running may be streamed arguments. Never infer output,
        // exit code, approval or attempt completion from text or rawOutput.
        let update = Call::observe(body);
        if let Some(slot) = self.0.get_mut(id) {
            slot.refresh(update);
        } else {
            if self.0.len() >= 256 {
                return Err(Error::Limit);
            }
            self.0.insert(id.into(), update);
        }
        Ok(Update::Tool {
            call: id.into(),
            status,
        })
    }

    pub(super) fn reserve(&mut self, ticket: &Permission, frame: &Value) -> bool {
        let Some(slot) = self.0.get_mut(&ticket.call) else {
            return false;
        };
        if let (Call::Pending(observed), Some(intent)) = (&*slot, denial(frame)) {
            if observed
                .as_ref()
                .is_some_and(|action| *action != intent.action)
            {
                *slot = Call::Closed;
                return false;
            }
            *slot = Call::Reserved {
                request: ticket.request.clone(),
                intent,
            };
            true
        } else {
            *slot = Call::Closed;
            false
        }
    }

    pub(super) fn same_replay(&mut self, frame: &Value) -> bool {
        let params = &frame["params"];
        let Some(call) = params["toolCall"]["toolCallId"].as_str() else {
            return false;
        };
        let Some(slot) = self.0.get_mut(call) else {
            return false;
        };
        if let Call::Reserved { request, intent } = slot {
            if *request == frame["id"] {
                if denial(frame).as_ref() == Some(intent) {
                    return true;
                }
                *slot = Call::Closed;
            }
        }
        false
    }

    pub(super) fn reject(&mut self, link: &mut Protocol, ticket: &Permission) -> Result<(), Error> {
        let Some(slot) = self.0.get_mut(&ticket.call) else {
            return Err(Error::Mismatch);
        };
        if !matches!(slot, Call::Reserved{request, ..} if *request == ticket.request) {
            return Err(Error::Mismatch);
        }
        link.reject(ticket)?;
        *slot = Call::Closed;
        Ok(())
    }

    // A common-layer rejection can also revoke a ticket before a Kimi
    // projection is returned. Release its transient action immediately.
    pub(super) fn forget(&mut self, revoked: &[Value]) {
        if revoked.is_empty() {
            return;
        }
        for slot in self.0.values_mut() {
            if matches!(slot, Call::Reserved { request, .. } if revoked.contains(request)) {
                *slot = Call::Closed;
            }
        }
    }

    pub(super) fn retire_pending(&mut self) {
        for slot in self.0.values_mut() {
            *slot = Call::Closed;
        }
    }
}
