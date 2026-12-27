//! A catalog is evidence for one frozen selection, never a grant. Keep
//! failed/pending refreshes in the existing read journal so a restart
//! cannot silently make a previous snapshot actionable again.
use super::access::{expired, invalid, offline, passed, stale, unsupported};
use super::store::registry::{self, CapsRow, EnvRow, ScopeRow};
use super::time::parse_rfc3339_millis;
use super::{CatalogPage, ScopeFacts};
use handoff::api::{code, ApiError};
use rusqlite::Connection;

/// Adapter inputs are opaque references. No raw diagnostics, connection
/// strings, paths to credentials or free-form headers cross this boundary.
pub(super) fn reference(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && !id.starts_with(['/', '.'])
        && !id.contains("//")
        && !id.contains("..")
        && !id.starts_with("sk-")
        && id
            .chars()
            .all(|c| c.is_alphanumeric() || "-_.:/@+".contains(c))
}

pub(super) fn validate_page(page: &CatalogPage, now_ms: i64) -> Result<(i64, i64), ApiError> {
    let observed = parse_rfc3339_millis(&page.observed_at);
    let expires = parse_rfc3339_millis(&page.expires_at);
    let Some((start, deadline)) = observed.zip(expires).filter(|(start, end)| start < end) else {
        return Err(invalid("目录核实时间或有效期无效。"));
    };
    if page.revision < 1
        || !reference(&page.evidence_id)
        || !page
            .model_ids
            .iter()
            .chain(&page.actions)
            .all(|id| reference(id))
        || page
            .missing
            .as_ref()
            .is_some_and(|reason| page.complete || !reference(reason))
    {
        return Err(invalid("目录证据、模型或能力引用无效。"));
    }
    if passed(now_ms, deadline) {
        return Err(expired("目录页已过期，须重新核实。"));
    }
    Ok((start, deadline))
}

/// A legacy alias may have its own local preview. It is never evidence
/// of a distinct account or an independently usable native installation.
pub(super) fn canonical(db: &Connection, env: &EnvRow) -> Result<bool, ApiError> {
    Ok(
        registry::env_canonical(db, &env.source_id, &env.account_id, &env.profile_id)
            .map_err(|e| invalid(e.to_string()))?
            .is_some_and(|first| first.id == env.id),
    )
}

/// A later selection also invalidates an old route when the user returns
/// to the same account and the connection itself never changed.
pub(super) fn current_scope(
    db: &Connection,
    env: &EnvRow,
    chat_id: &str,
    scope_id: &str,
) -> Result<ScopeRow, ApiError> {
    registry::scope_latest(db, chat_id)
        .map_err(|e| invalid(e.to_string()))?
        .filter(|s| s.id == scope_id && s.harness_id == env.id && s.generation == env.generation)
        .ok_or_else(|| stale("选择、环境或连接代次已变化，须重新核实。"))
}

pub(super) fn online(scope: &ScopeRow) -> Result<ScopeFacts, ApiError> {
    let facts: ScopeFacts =
        serde_json::from_str(&scope.facts).map_err(|_| invalid("范围依据无效。"))?;
    if !facts.online {
        return Err(offline());
    }
    if !facts.compatible || !facts.bounded {
        return Err(unsupported("环境实例与登记不兼容或宿主不可约束。"));
    }
    Ok(facts)
}

pub(super) fn current_catalog(db: &Connection, scope: &ScopeRow) -> Result<CapsRow, ApiError> {
    basis(db, scope, None)
}

/// A malformed response does not delete the last good preview. It also
/// cannot enable live actions until the next successful verification.
pub(super) fn preview_catalog(db: &Connection, scope: &ScopeRow) -> Result<CapsRow, ApiError> {
    basis(db, scope, Some(code::INVALID))
}

fn basis(
    db: &Connection,
    scope: &ScopeRow,
    ignore_error: Option<&str>,
) -> Result<CapsRow, ApiError> {
    let caps = registry::caps_current(db, &scope.harness_id, &scope.id)
        .map_err(|e| invalid(e.to_string()))?
        .filter(|c| c.generation == scope.generation && c.selection == scope.selection)
        .ok_or_else(|| unsupported("能力目录未知，先刷新目录。"))?;
    let (_, accepted) = registry::latest_refresh(db, &scope.id, ignore_error)
        .map_err(|e| invalid(e.to_string()))?
        .ok_or_else(|| stale("找不到目录核实记录。"))?;
    if accepted.as_ref() != Some(&caps.id) {
        return Err(offline());
    }
    if !caps.complete {
        return Err(unsupported("能力目录不完整，须重新核实。"));
    }
    Ok(caps)
}

/// A pending start may be carried forward when merging pages. A passed
/// deadline cannot be renewed by a supplement.
pub(super) fn unexpired_start(caps: &CapsRow, now_ms: i64) -> Result<i64, ApiError> {
    if passed(now_ms, caps.expires_at_ms) {
        return Err(expired("能力目录已过期，不能猜默认。"));
    }
    parse_rfc3339_millis(&caps.observed_at)
        .filter(|_| reference(&caps.evidence_id))
        .ok_or_else(|| stale("能力目录的核实时间或证据无效。"))
}

pub(super) fn fresh(caps: &CapsRow, now_ms: i64) -> Result<i64, ApiError> {
    let start = unexpired_start(caps, now_ms)?;
    if start > now_ms {
        return Err(stale("目录核实时间尚未到达。"));
    }
    Ok(start)
}
