use super::access::{db_err, invalid, request_mismatch};
use super::{store, DispatchCaller};
use handoff::api::ApiError;
use rusqlite::Transaction;
use serde::Serialize;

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
        serde_json::Value::Array(items) => items.iter().map(canonical).collect::<Vec<_>>().into(),
        other => other.clone(),
    }
}

pub(super) fn fingerprint(value: &impl Serialize) -> Result<String, ApiError> {
    let value = serde_json::to_value(value).map_err(|e| invalid(e.to_string()))?;
    serde_json::to_string(&canonical(&value)).map_err(|e| invalid(e.to_string()))
}

pub(super) fn ok_outcome(kind: &str, id: &str) -> String {
    serde_json::json!({"ok": {"kind": kind, "id": id}}).to_string()
}

pub(super) fn replay_id(outcome: &str) -> Result<String, ApiError> {
    let value: serde_json::Value =
        serde_json::from_str(outcome).map_err(|e| invalid(format!("读取登记损坏：{e}")))?;
    value
        .get("ok")
        .and_then(|o| o.get("id"))
        .and_then(|id| id.as_str())
        .map(str::to_string)
        .ok_or_else(|| invalid("读取登记损坏。"))
}

pub(super) enum Dedup {
    None,
    Pending,
    Replay(String),
}

/// requestId ledger comparison includes subject (source/actor/account/profile)
/// so a reused id across subjects is a conflict and never leaks old content.
pub(super) fn check_request(
    tx: &Transaction<'_>,
    request_id: &str,
    action: &str,
    caller: &DispatchCaller,
    params: &str,
) -> Result<Dedup, ApiError> {
    if request_id.trim().is_empty() {
        return Err(invalid("requestId 必须非空。"));
    }
    let Some(row) = store::request(tx, request_id).map_err(db_err)? else {
        return Ok(Dedup::None);
    };
    if row.action != action
        || row.source_id != caller.source_id
        || row.actor_id != caller.actor_id
        || row.account_id != caller.account_id
        || row.profile_id != caller.profile_id
        || row.params != params
    {
        return Err(request_mismatch());
    }
    if row.outcome == "pending" {
        Ok(Dedup::Pending)
    } else {
        Ok(Dedup::Replay(row.outcome))
    }
}

pub(super) fn insert_request(
    tx: &Transaction<'_>,
    request_id: &str,
    action: &str,
    caller: &DispatchCaller,
    params: &str,
    outcome: &str,
) -> Result<(), ApiError> {
    store::request_insert(
        tx,
        &store::RequestRow {
            request_id: request_id.to_string(),
            action: action.to_string(),
            source_id: caller.source_id.clone(),
            actor_id: caller.actor_id.clone(),
            account_id: caller.account_id.clone(),
            profile_id: caller.profile_id.clone(),
            params: params.to_string(),
            outcome: outcome.to_string(),
        },
    )
    .map_err(db_err)
}

/// True if another reconcile request for the same run/return is pending.
pub(super) fn pending_reconcile(
    tx: &Transaction<'_>,
    action: &str,
    key: &str,
    value: &str,
) -> Result<bool, ApiError> {
    let mut stmt = tx
        .prepare("SELECT params FROM dispatch_request WHERE action=? AND outcome='pending'")
        .map_err(db_err)?;
    let rows = stmt
        .query_map([action], |row| row.get::<_, String>(0))
        .map_err(db_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_err)?;
    for params in rows {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&params) {
            if json.get(key).and_then(|v| v.as_str()) == Some(value) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
