use super::access::invalid;
use super::store::reads;
use handoff::api::{code, ApiError};
use serde::Serialize;

/// Canonical dedup fingerprint: object keys sort recursively, so the same
/// logical parameters fingerprint identically no matter which field order
/// the caller's serializer happened to emit, and different parameters
/// always fingerprint differently (arrays keep their semantic order).
pub(super) fn fingerprint(value: &impl Serialize) -> Result<String, ApiError> {
    fn canonical(value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(map) => {
                let mut entries: Vec<(&String, &serde_json::Value)> = map.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                entries
                    .into_iter()
                    .map(|(key, value)| (key.clone(), canonical(value)))
                    .collect::<serde_json::Map<String, serde_json::Value>>()
                    .into()
            }
            serde_json::Value::Array(items) => {
                items.iter().map(canonical).collect::<Vec<_>>().into()
            }
            other => other.clone(),
        }
    }
    let value = serde_json::to_value(value).map_err(|e| invalid(e.to_string()))?;
    serde_json::to_string(&canonical(&value)).map_err(|e| invalid(e.to_string()))
}

/// Read-only dedup check for external_read operations, run before the
/// remaining gates so a reused requestId with different parameters is
/// a conflict regardless of later staleness.
pub(super) fn dedup_lookup(
    tx: &rusqlite::Connection,
    request_id: &str,
    action: &str,
    params: &str,
) -> Result<Option<Dedup>, ApiError> {
    if request_id.trim().is_empty() {
        return Err(invalid("requestId 必须非空。"));
    }
    match reads::read_log(tx, request_id).map_err(|e| invalid(e.to_string()))? {
        Some(row) if row.action != action || row.params != params => Err(ApiError::new(
            code::REQUEST_MISMATCH,
            "同一请求标识提交了不同内容。",
            None,
            &["沿用原标识与原内容", "换新标识另获批准"],
        )),
        Some(row) if row.outcome == "pending" => Ok(Some(Dedup::Pending)),
        Some(row) => Ok(Some(Dedup::Replay(row.outcome))),
        None => Ok(None),
    }
}

/// Register the pending dedup record. This must be the last gate step
/// before the caller commits and only then calls the port, so no
/// external call happens before its read-only record exists.
pub(super) fn dedup_register(
    tx: &rusqlite::Connection,
    request_id: &str,
    action: &str,
    params: &str,
) -> Result<(), ApiError> {
    reads::read_log_insert(
        tx,
        &reads::ReadLogRow {
            request_id: request_id.to_string(),
            action: action.to_string(),
            params: params.to_string(),
            outcome: "pending".to_string(),
        },
    )
    .map_err(|e| invalid(e.to_string()))
}

pub(super) fn dedup_finish(
    tx: &rusqlite::Connection,
    request_id: &str,
    outcome: &str,
) -> Result<(), ApiError> {
    reads::read_log_finish(tx, request_id, outcome).map_err(|e| invalid(e.to_string()))
}

pub(super) enum Dedup {
    Replay(String),
    Pending,
}

pub(super) fn dedup_ok(value: serde_json::Value) -> String {
    serde_json::json!({"ok": value}).to_string()
}

pub(super) fn dedup_err(err: &ApiError) -> String {
    serde_json::json!({"err": err.code, "reason": err.reason}).to_string()
}

pub(super) fn replay_as<T, F>(outcome: &str, finish: F) -> Result<T, ApiError>
where
    T: serde::de::DeserializeOwned,
    F: FnOnce(T) -> T,
{
    let value: serde_json::Value =
        serde_json::from_str(outcome).map_err(|e| invalid(format!("读取登记损坏：{e}")))?;
    if let Some(err) = value.get("err") {
        return Err(ApiError::new(
            err.as_str().unwrap_or(code::SENDER),
            value
                .get("reason")
                .and_then(|r| r.as_str())
                .unwrap_or("登记的失败结果。"),
            None,
            &["沿用原标识与原内容", "换新标识另获批准"],
        ));
    }
    let ok = value
        .get("ok")
        .cloned()
        .ok_or_else(|| invalid("读取登记损坏。"))?;
    let parsed: T = serde_json::from_value(ok).map_err(|e| invalid(e.to_string()))?;
    Ok(finish(parsed))
}
