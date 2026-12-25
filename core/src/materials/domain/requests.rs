//! 写请求归属、冻结输入与持久结果编码。请求标识和外读键使用不同台账。
use super::db_err;
use crate::materials::{conflict, Candidate, Failure, PortResult};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 台账里持久化的拒绝记录（重放原样返回，零外调）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct RefusalRecord {
    candidate: String,
    detail: String,
    candidates: Vec<Candidate>,
}

fn refusal_record(failure: &Failure) -> RefusalRecord {
    let (detail, candidates) = match failure {
        Failure::Invalid(d)
        | Failure::Range(d)
        | Failure::Stale(d)
        | Failure::Conflict(d)
        | Failure::Missing(d)
        | Failure::Busy(d)
        | Failure::Unsupported(d)
        | Failure::Unavailable(d) => (d.clone(), Vec::new()),
        Failure::Clarify(c) => (String::new(), c.clone()),
        Failure::Denied | Failure::Expired | Failure::Revoked | Failure::Unknown => {
            (String::new(), Vec::new())
        }
    };
    RefusalRecord {
        candidate: failure.candidate().to_string(),
        detail,
        candidates,
    }
}

fn refusal_failure(record: &RefusalRecord) -> Failure {
    match record.candidate.as_str() {
        "invalid" => Failure::Invalid(record.detail.clone()),
        "clarify" => Failure::Clarify(record.candidates.clone()),
        "range" => Failure::Range(record.detail.clone()),
        "denied" => Failure::Denied,
        "expired" => Failure::Expired,
        "revoked" => Failure::Revoked,
        "stale" => Failure::Stale(record.detail.clone()),
        "conflict" => Failure::Conflict(record.detail.clone()),
        "missing" => Failure::Missing(record.detail.clone()),
        "busy" => Failure::Busy(record.detail.clone()),
        "unsupported" => Failure::Unsupported(record.detail.clone()),
        "unavailable" => Failure::Unavailable(record.detail.clone()),
        _ => Failure::Unknown,
    }
}

/// 先按全局 requestId 探测归属主体：跨主体同号一律冲突，不泄露旧结果。
pub(super) fn peek_request_actor(db: &Connection, request_id: &str) -> PortResult<Option<String>> {
    db.query_row(
        "SELECT actor FROM files_requests WHERE request_id=?1",
        [request_id],
        |r| r.get(0),
    )
    .optional()
    .map_err(db_err)
}

/// 同标识异参/跨主体在触碰业务状态前即冲突；不返回已登记结果。
pub(super) fn request_identity_check(
    db: &Connection,
    actor: &str,
    account_id: &str,
    request_id: &str,
    action: &str,
    frozen: &Value,
) -> PortResult<()> {
    let row = db
        .query_row(
            "SELECT actor,account_id,action,frozen FROM files_requests WHERE request_id=?1",
            [request_id],
            StoredIdentity::from_row,
        )
        .optional()
        .map_err(db_err)?;
    if let Some(identity) = row {
        identity.check(
            &format!("requestId {request_id}"),
            actor,
            account_id,
            action,
            frozen,
        )?;
    }
    Ok(())
}

/// 读取已登记写请求结果。空串表示「已登记但未完成」（崩溃在途），
/// 返回 Unknown，禁止自动重发。台账按全局 requestId 定位，跨主体
/// （actor 或 accountId 不同）一律冲突，不返回他人结果。
pub(super) fn load_request(
    db: &Connection,
    actor: &str,
    account_id: &str,
    request_id: &str,
    action: &str,
    frozen: &Value,
) -> PortResult<Option<String>> {
    let row = db
        .query_row(
            "SELECT actor,account_id,action,frozen,result FROM files_requests WHERE request_id=?1",
            [request_id],
            |r| Ok((StoredIdentity::from_row(r)?, r.get::<_, String>(4)?)),
        )
        .optional()
        .map_err(db_err)?;
    match row {
        None => Ok(None),
        Some((identity, result)) => {
            identity.check(
                &format!("requestId {request_id}"),
                actor,
                account_id,
                action,
                frozen,
            )?;
            Ok(Some(result))
        }
    }
}

pub(super) fn decode_result<T: serde::de::DeserializeOwned>(json: &str) -> PortResult<T> {
    if json.is_empty() {
        return Err(Failure::Unknown);
    }
    let parsed: std::result::Result<T, RefusalRecord> =
        serde_json::from_str(json).map_err(|_| Failure::Unavailable("登记结果无法解析".into()))?;
    parsed.map_err(|r| refusal_failure(&r))
}

pub(super) fn encode_result<T: Serialize>(result: &PortResult<T>) -> String {
    serde_json::to_string(&result.as_ref().map_err(refusal_record)).unwrap_or_default()
}

pub(super) fn frozen_value<T: Serialize>(value: &T) -> PortResult<Value> {
    serde_json::to_value(value).map_err(|_| Failure::Invalid("请求参数无法冻结".into()))
}

/// 两本台账的前四列相同。只核身份时不读结果，避免绕过当前授权。
pub(super) struct StoredIdentity {
    actor: String,
    account: String,
    action: String,
    frozen: String,
}

impl StoredIdentity {
    pub(super) fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            actor: row.get(0)?,
            account: row.get(1)?,
            action: row.get(2)?,
            frozen: row.get(3)?,
        })
    }

    pub(super) fn check(
        &self,
        label: &str,
        actor: &str,
        account: &str,
        action: &str,
        frozen: &Value,
    ) -> PortResult<()> {
        if self.actor != actor || self.account != account {
            return conflict(format!("{label} 属于其他主体"));
        }
        if self.action != action || self.frozen != frozen.to_string() {
            return conflict(format!("{label} 已用于不同输入"));
        }
        Ok(())
    }
}
