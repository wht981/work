//! OpenCode metadata is not evidence of account, connection or write authority.
use super::{Error, Open, Refusal, Retry};
use crate::rpc::{id, text};
use serde_json::Value;

const CHILD: &str = "opencode/child-session";
const RETRY: &str = "opencode/retry";

#[derive(Default)]
pub(super) struct Details {
    pub child: Option<String>,
    pub retry: Option<Retry>,
}

pub(super) fn read(frame: &Value) -> Result<Details, Error> {
    let params = &frame["params"];
    let (body, permission) = match frame["method"].as_str() {
        Some("session/update") if params.get("toolCall").is_none() => (&params["update"], false),
        Some("session/request_permission") if params.get("update").is_none() => {
            (&params["toolCall"], true)
        }
        Some("session/update" | "session/request_permission") => return Err(Error::Mismatch),
        _ => return Ok(Details::default()),
    };
    // Markers at the wrong level must not fall through as a root event.
    for extra in [frame, params, &body["toolCall"]] {
        if extra["_meta"].get(CHILD).is_some() || extra["_meta"].get(RETRY).is_some() {
            return Err(Error::Mismatch);
        }
    }
    let kind = body["sessionUpdate"].as_str();
    let meta = &body["_meta"];
    if body.get("_meta").is_some() && !meta.is_object() {
        return Err(Error::Malformed);
    }
    let tool = permission || matches!(kind, Some("tool_call" | "tool_call_update"));
    let call = body.get("toolCallId").map(text).transpose()?;
    if tool && call.is_none() {
        return Err(Error::Malformed);
    }
    let child = child_session(meta.get(CHILD), text(&params["sessionId"])?, call)?;
    if child.is_some() && kind == Some("config_option_update") {
        return Err(Error::Unsupported);
    }
    let retry = match meta.get(RETRY) {
        None => None,
        Some(_) if permission || kind != Some("session_info_update") => {
            return Err(Error::Mismatch)
        }
        Some(Value::Null) => Some(Retry::Cleared),
        Some(info) => Some(retry_status(info)?),
    };
    Ok(Details { child, retry })
}

fn child_session(
    meta: Option<&Value>,
    root: &str,
    call: Option<&str>,
) -> Result<Option<String>, Error> {
    let Some(child) = meta else {
        // A prefixed tool with no proof is never an ordinary parent tool.
        if call.is_some_and(|s| s.contains(':')) {
            return Err(Error::Mismatch);
        }
        return Ok(None);
    };
    let key = text(&child["id"])?;
    if key == root || key.contains(':') || text(&child["parentID"])? != root {
        return Err(Error::Mismatch);
    }
    // Deeper descendants need a separately verified parent chain.
    if child["depth"].as_u64() != Some(1) {
        return Err(Error::Unsupported);
    }
    if let Some(call) = call {
        let Some((prefix, local)) = call.split_once(':') else {
            return Err(Error::Mismatch);
        };
        if prefix != key || !id(local) || local.contains(':') {
            return Err(Error::Mismatch);
        }
    }
    Ok(Some(key.to_owned()))
}

fn retry_status(info: &Value) -> Result<Retry, Error> {
    let attempt = info["attempt"].as_u64().ok_or(Error::Malformed)?;
    let err = &info["error"];
    let kind = text(&err["type"])?;
    let rate_limited = matches!(kind, "provider.rate-limit" | "provider.quota")
        || err["status"].as_u64() == Some(429);
    Ok(Retry::Scheduled {
        attempt,
        rate_limited,
    })
}

pub(super) fn refusal(frame: &Value, operation: &Open, cwd: &str) -> Refusal {
    let code = frame["error"]["code"].as_i64();
    let data = &frame["error"]["data"];
    if let Open::Load { session } = operation {
        if frame["id"] == 2 && code == Some(-32602) {
            let current = data["directory"]
                .as_str()
                .is_some_and(|s| s.starts_with('/') && s != cwd)
                && data.get("sessionId").is_none_or(|s| s == session)
                && data.get("cwd").is_none_or(|s| s == cwd);
            let legacy = data.as_object().is_some_and(|s| s.len() == 2)
                && data["sessionId"] == *session
                && data["cwd"] == cwd;
            if current || legacy {
                return Refusal::OtherDirectory;
            }
        }
    }
    if matches!(
        data["errorName"].as_str(),
        Some("provider.rate-limit" | "provider.quota")
    ) {
        return Refusal::ProviderLimit;
    }
    Refusal::Unclassified
}
