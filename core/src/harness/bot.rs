//! Local evidence for a pinned configuration. Neither catalog membership
//! nor a successful check authorizes dispatch.
use super::access::{ambiguous, expired, hidden, invalid, parse_now, require_grant, unsupported};
use super::store::registry;
use super::{catalog, EnvironmentSnapshot, ModelSelection};
use handoff::api::coordination::BotConfig;
use handoff::api::ApiError;
use rusqlite::Connection;

/// No Bot name, role text, client path, credentials or native handle.
#[derive(Debug, PartialEq)]
pub struct BotEnvironment {
    pub bot_id: String,
    pub config_version: i64,
    pub route_id: String,
    pub basis: EnvironmentSnapshot,
}

impl BotEnvironment {
    pub(crate) fn check_session(now: &str, deadline: &str) -> Result<(), ApiError> {
        if parse_now(now)? >= parse_now(deadline)? {
            return Err(expired("当前会话读权已到期。"));
        }
        Ok(())
    }

    pub(crate) fn checked(
        config: &BotConfig,
        selection: &ModelSelection,
        mut basis: EnvironmentSnapshot,
        session_deadline: &str,
    ) -> Result<Self, ApiError> {
        if config.harness_id.as_ref() != Some(&basis.harness.id)
            || config.model_ref.is_none()
            || config.model_ref != basis.model_id
        {
            return Err(ambiguous("须明确核对该版本配置的环境和模型。"));
        }
        basis.limit_expiry(session_deadline)?;
        // Do not infer a tool from the union of actions across models, or
        // silently widen a previously previewed model after a host change.
        if !config
            .tools
            .iter()
            .all(|tool| selection.basis().actions.contains(tool) && basis.actions.contains(tool))
        {
            return Err(unsupported("当前模型未核实该配置所需的全部工具。"));
        }
        Ok(Self {
            bot_id: config.bot_id.clone(),
            config_version: config.version,
            route_id: selection.route().id.clone(),
            basis,
        })
    }
}

/// SaveBot runs inside coordination's transaction. Use that same snapshot
/// and the exact selected scope, never the greatest revision across chats.
pub(crate) fn bot_model_in_catalog(
    db: &Connection,
    now_ms: i64,
    subject: (&str, &str, &str),
    scope_id: &str,
    harness_id: &str,
    model: &str,
) -> Result<bool, ApiError> {
    let env = registry::env(db, harness_id)
        .map_err(|e| invalid(e.to_string()))?
        .ok_or_else(hidden)?;
    if (
        env.source_id.as_str(),
        env.account_id.as_str(),
        env.profile_id.as_str(),
    ) != subject
        || !catalog::canonical(db, &env)?
    {
        return Err(hidden());
    }
    require_grant(db, &env, now_ms)?;
    let scope = registry::scope(db, scope_id)
        .map_err(|e| invalid(e.to_string()))?
        .ok_or_else(hidden)?;
    let current = catalog::current_scope(db, &env, &scope.chat_id, scope_id)?;
    catalog::online(&current)?;
    let caps = catalog::current_catalog(db, &current)?;
    catalog::fresh(&caps, now_ms)?;
    Ok(caps.model_ids.iter().any(|id| id == model))
}
