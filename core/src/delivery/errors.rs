use handoff::api::{code, ApiError};

fn err(code: &str, reason: impl Into<String>, allowed: &[&str]) -> ApiError {
    ApiError::new(code, reason, None, allowed)
}

pub(super) fn internal(e: impl std::fmt::Display) -> ApiError {
    err(
        code::TEMPORARILY_UNAVAILABLE,
        format!("核心存储当前不可核实：{e}"),
        &["稍后重读", "保留现场"],
    )
}

/// Candidate `Denied` / `Expired` / `Revoked`.
pub(super) fn denied(reason: impl Into<String>) -> ApiError {
    err(
        code::NOT_PERMITTED,
        reason,
        &["申请授权", "仅保留可核实读取"],
    )
}
pub(super) fn expired(reason: impl Into<String>) -> ApiError {
    err(
        code::AUTHORIZATION_EXPIRED,
        reason,
        &["重新核实并另获批准", "不恢复旧批准"],
    )
}
pub(super) fn withdrawn(reason: impl Into<String>) -> ApiError {
    err(
        code::AUTHORIZATION_WITHDRAWN,
        reason,
        &["停止相关读写", "仅保留可合法显示的事实"],
    )
}

/// Candidate `CorrectionRequired`: a correction lacks its prerequisites.
pub(super) fn correction_required(reason: impl Into<String>) -> ApiError {
    err(
        code::INVALID,
        reason,
        &["指明被纠正的当前有效决定", "给出非空理由"],
    )
}

/// Candidate `NoSupport`: no positive supporting evidence for the criterion,
/// or the frozen verification method does not match.
pub(super) fn no_support(reason: impl Into<String>) -> ApiError {
    err(code::INVALID, reason, &["补充匹配的正向依据", "保留输入"])
}

/// Candidate `ExplainDisagreement`: opposite findings exist and the choice is
/// not explained.
pub(super) fn explain_disagreement(reason: impl Into<String>) -> ApiError {
    err(code::INVALID, reason, &["说明对相反依据的取舍", "保留输入"])
}

/// Candidate `Closed`: the action is not allowed in the current state,
/// including repeated returns and any normal action on a terminal point.
pub(super) fn closed(reason: impl Into<String>) -> ApiError {
    err(code::INVALID, reason, &["只读原结论", "显式纠正并给出理由"])
}

/// Candidate `Clarify`: the version or reference is not unique or not yet
/// confirmed by a trusted source.
pub(super) fn clarify(reason: impl Into<String>) -> ApiError {
    err(
        code::TARGET_MISMATCH,
        reason,
        &["澄清后重选", "重读当前目标"],
    )
}

/// Candidate `SourceConflict`: same identity, different content.
pub(super) fn source_conflict(reason: impl Into<String>) -> ApiError {
    err(code::TARGET_MISMATCH, reason, &["核实来源后再登记"])
}

/// Candidate `RevisionConflict`: an expected revision is stale.
pub(super) fn revision_conflict(reason: impl Into<String>) -> ApiError {
    err(
        code::REVISION_MISMATCH,
        reason,
        &["重读后基于新修订重试", "保留本地输入"],
    )
}

/// Candidate `Stale`: a frozen target or delivery version is no longer
/// current, or a row target/version was forged.
pub(super) fn stale(reason: impl Into<String>) -> ApiError {
    err(
        code::REVISION_MISMATCH,
        reason,
        &["重读当前版本", "对新版本独立建点"],
    )
}

/// Candidate `WrongEvidence`: the evidence does not match the target,
/// version or criterion it is offered for.
pub(super) fn wrong_evidence(reason: impl Into<String>) -> ApiError {
    err(
        code::REVISION_MISMATCH,
        reason,
        &["按目标版本和标准选择依据", "老版依据归档到匹配老版记录"],
    )
}

/// Candidate `Unavailable`: a referenced record or source is unknown or no
/// longer available.
pub(super) fn unavailable(reason: impl Into<String>) -> ApiError {
    err(
        code::TEMPORARILY_UNAVAILABLE,
        reason,
        &["稍后重读", "保留输入"],
    )
}

/// Candidate `RequestConflict`: same request id with different content.
pub(super) fn request_conflict(reason: impl Into<String>) -> ApiError {
    err(
        code::REQUEST_MISMATCH,
        reason,
        &["沿用原标识与原内容", "换新标识另获批准"],
    )
}
pub(super) fn invalid(reason: impl Into<String>) -> ApiError {
    err(code::INVALID, reason, &["按契约修正输入", "保留未提交输入"])
}
