use super::store::{grants, registry};
use super::time::parse_rfc3339_millis;
use handoff::api::{code, ApiError};

pub(super) fn hidden() -> ApiError {
    ApiError::new(
        code::NOT_PERMITTED,
        "未获读权，不揭示对象是否存在。",
        None,
        &["申请授权", "留在原处消歧"],
    )
}

pub(super) fn stale(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::REVISION_MISMATCH,
        reason,
        None,
        &["重读当前状态", "基于新修订重试"],
    )
}

pub(super) fn unsupported(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::CAPABILITY_MISSING,
        reason,
        None,
        &["只读降级", "改选已支持的能力"],
    )
}

pub(super) fn ambiguous(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::TARGET_MISMATCH,
        reason,
        None,
        &["重读当前目标", "留在原处消歧"],
    )
}

pub(super) fn invalid(reason: impl Into<String>) -> ApiError {
    ApiError::new(code::INVALID, reason, None, &["按描述符修正报文"])
}

pub(super) fn expired(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::AUTHORIZATION_EXPIRED,
        reason,
        None,
        &["重新核实并另获批准", "不恢复旧批准"],
    )
}

pub(super) fn session_unavailable(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::SESSION_UNAVAILABLE,
        reason,
        None,
        &["重查归属", "另选新开或显式交接"],
    )
}

pub(super) fn outcome_uncertain() -> ApiError {
    ApiError::new(
        code::OUTCOME_UNCERTAIN,
        "上次同标识读取中断，结果未知，禁止重复外调。",
        None,
        &["人工核清原请求", "禁止自动重发"],
    )
}

/// External reads need a live grant over the harness key; an expired or
/// withdrawn grant is told apart from one that never existed, while the
/// object itself stays hidden.
pub(super) fn require_grant(
    db: &rusqlite::Connection,
    env: &registry::EnvRow,
    now_ms: i64,
) -> Result<grants::GrantRow, ApiError> {
    match grants::grant_effective(db, &env.source_id, &env.account_id, &env.profile_id, now_ms)
        .map_err(|e| invalid(e.to_string()))?
    {
        None => Err(hidden()),
        Some(grant) if grant.revoked => Err(ApiError::new(
            code::AUTHORIZATION_WITHDRAWN,
            "读权已被撤回，停止相关读取。",
            None,
            &["停止相关读写", "仅保留可合法显示的事实"],
        )),
        Some(grant) if passed(now_ms, grant.expires_at_ms) => {
            Err(expired("读权已过有效期，重新核实并另获批准。"))
        }
        Some(grant) => Ok(grant),
    }
}

pub(super) fn offline() -> ApiError {
    ApiError::new(
        code::TEMPORARILY_UNAVAILABLE,
        "环境离线或不可达，旧缓存只可标时间查看。",
        None,
        &["稍后重读", "保留现场"],
    )
}

/// Deadlines compare as integer UTC epoch milliseconds — never as text,
/// since the same instant can be written with different offsets or
/// fractional seconds. `now >= deadline` means the deadline has passed
/// (design: 截止时刻前生效).
pub(super) fn passed(now_ms: i64, deadline_ms: i64) -> bool {
    now_ms >= deadline_ms
}

/// Every caller-supplied `now` must be a strict RFC 3339 timestamp;
/// anything else fails closed instead of being compared as text.
pub(super) fn parse_now(now: &str) -> Result<i64, ApiError> {
    parse_rfc3339_millis(now).ok_or_else(|| invalid("调用方时间必须是合法 RFC3339 时间戳。"))
}
