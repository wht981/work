use super::time::parse_rfc3339_millis;
use super::{store, DispatchCaller, RUN_FAILED, RUN_INTERRUPTED, RUN_SUCCEEDED};
use handoff::api::{code, ApiError};
use rusqlite::{Transaction, TransactionBehavior};

pub(super) fn hidden() -> ApiError {
    ApiError::new(
        code::NOT_PERMITTED,
        "无权或对象不可见，不揭示旧记录是否存在。",
        None,
        &["申请授权", "仅保留可核实读取"],
    )
}

pub(super) fn not_permitted(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::NOT_PERMITTED,
        reason,
        None,
        &["申请授权", "仅保留可核实读取"],
    )
}

pub(super) fn invalid(reason: impl Into<String>) -> ApiError {
    ApiError::new(code::INVALID, reason, None, &["按描述符修正报文"])
}

pub(super) fn stale(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::REVISION_MISMATCH,
        reason,
        None,
        &["重读当前状态", "基于新修订重试"],
    )
}

pub(super) fn expired(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::AUTHORIZATION_EXPIRED,
        reason,
        None,
        &["重新核实并另获批准", "不恢复旧批准"],
    )
}

pub(super) fn withdrawn(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::AUTHORIZATION_WITHDRAWN,
        reason,
        None,
        &["停止相关读写", "仅保留可合法显示的事实"],
    )
}

pub(super) fn spent_err() -> ApiError {
    ApiError::new(
        code::AUTHORIZATION_SPENT,
        "单次许可已被原尝试核销，重试需要新批准。",
        None,
        &["新批准另建尝试", "查原尝试"],
    )
}

pub(super) fn busy() -> ApiError {
    ApiError::new(
        code::WRITE_LOCK_HELD,
        "目标线程写权被占用。",
        None,
        &["等待或另选目标", "不重发"],
    )
}

pub(super) fn request_mismatch() -> ApiError {
    ApiError::new(
        code::REQUEST_MISMATCH,
        "同一请求标识提交了不同内容或主体，不返回旧记录。",
        None,
        &["沿用原标识与原内容", "换新标识另获批准"],
    )
}

pub(super) fn target_mismatch(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::TARGET_MISMATCH,
        reason,
        None,
        &["重读当前目标", "留在原处消歧"],
    )
}

pub(super) fn uncertain(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::OUTCOME_UNCERTAIN,
        reason,
        None,
        &["人工核清原请求", "禁止自动重发"],
    )
}

pub(super) fn unavailable(reason: impl Into<String>) -> ApiError {
    ApiError::new(
        code::TEMPORARILY_UNAVAILABLE,
        reason,
        None,
        &["稍后重读", "保留现场"],
    )
}

pub(super) fn db_err(e: impl std::fmt::Display) -> ApiError {
    unavailable(format!("持久化失败：{e}"))
}

pub(super) fn require_perm(caller: &DispatchCaller, permission: &str) -> Result<(), ApiError> {
    if caller.has(permission) {
        Ok(())
    } else {
        Err(hidden())
    }
}

pub(super) fn passed(now_ms: i64, deadline_ms: i64) -> bool {
    now_ms >= deadline_ms
}

pub(super) fn parse_now(now: &str) -> Result<i64, ApiError> {
    parse_rfc3339_millis(now).ok_or_else(|| invalid("调用方时间必须是合法 RFC3339 时间戳。"))
}

pub(super) fn visible_scope(caller: &DispatchCaller, scope: &store::ScopeRow) -> bool {
    caller.source_id == scope.source_id
        && caller.account_id == scope.account_id
        && caller.profile_id == scope.profile_id
        && (caller.manager || caller.actor_id == scope.actor_id)
}

pub(super) fn visible_run(caller: &DispatchCaller, run: &store::RunRow) -> bool {
    caller.source_id == run.source_id
        && caller.account_id == run.account_id
        && caller.profile_id == run.profile_id
        && (caller.manager || caller.actor_id == run.actor_id)
}

pub(super) fn is_terminal(state: &str) -> bool {
    matches!(state, RUN_SUCCEEDED | RUN_FAILED | RUN_INTERRUPTED)
}

pub(super) fn begin(db: &rusqlite::Connection) -> Result<Transaction<'_>, ApiError> {
    Transaction::new_unchecked(db, TransactionBehavior::Immediate).map_err(db_err)
}
