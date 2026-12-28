//! Local proof for a particular route. No serialization or authority.
//! The caller must supply current trusted host facts again before use.
use super::access::{ambiguous, expired, invalid, parse_now, stale, unsupported};
use super::discovery::Discovery;
use super::store::{registry, sessions};
use super::{route, ClientObservation, EnvironmentSnapshot};
use handoff::api::chat::Message;
use handoff::api::execution::{ExecutionGrant, ExecutionScope};
use handoff::api::harness::{PreviewSessionRoute, SessionRoute};
use handoff::api::ApiError;
use rusqlite::{Transaction, TransactionBehavior};
use std::path::Path;

#[derive(Debug)]
pub struct ModelSelection {
    route: SessionRoute,
    basis: EnvironmentSnapshot,
    read_grant: String,
    refresh: String,
}

impl ModelSelection {
    pub fn route(&self) -> &SessionRoute {
        &self.route
    }

    pub fn basis(&self) -> &EnvironmentSnapshot {
        &self.basis
    }

    /// Conservative deadline for consumers that store whole Unix seconds.
    pub fn expires_at_seconds(&self) -> Result<i64, ApiError> {
        Ok(parse_now(&self.basis.expires_at)?.div_euclid(1000))
    }

    fn check_message(&self, message: &Message, scope: &ExecutionScope) -> Result<(), ApiError> {
        if scope.action != "chat.send"
            || scope.origin_id != self.route.chat_id
            || scope.route_ref != self.route.id
            || message.chat_id != self.route.chat_id
            || message.route_id.as_ref() != Some(&self.route.id)
            || message.source != "user"
            || scope.actor_id.is_empty()
            || message.author_id.as_ref() != Some(&scope.actor_id)
            || message.id.is_empty()
            || message.revision < 1
            || scope.target_id != message.id
            || scope.target_version != message.revision.to_string()
            || scope.content_ref != format!("{}@{}", message.id, message.revision)
        {
            return Err(ambiguous("许可、消息版本与选择的路由不一致。"));
        }
        Ok(())
    }
}

fn refresh_id(tx: &Transaction<'_>, route: &SessionRoute) -> Result<String, ApiError> {
    registry::latest_refresh(tx, &route.scope_id, None)
        .map_err(|e| invalid(e.to_string()))?
        .filter(|(_, id)| id.as_ref() == Some(&route.capabilities_id))
        .map(|(request, _)| request)
        .ok_or_else(|| stale("目录核实记录已变化。"))
}

fn require_model(snapshot: &EnvironmentSnapshot, route: &SessionRoute) -> Result<(), ApiError> {
    if snapshot.model_id.is_none()
        || snapshot.model_id != route.model_id
        || snapshot.capabilities_id.as_ref() != Some(&route.capabilities_id)
        || !snapshot.actions.contains(&route.mode)
        || !snapshot.actions.iter().any(|a| a == "send")
    {
        return Err(unsupported("须核实当前档案下该模型的会话方式与发送能力。"));
    }
    Ok(())
}

impl<P, W> crate::Core<P, W> {
    /// Preview an explicit model for ordinary conversation. Rejecting a
    /// stale or unverified model rolls back the route and its sequence.
    pub fn harness_preview_model(
        &mut self,
        now: &str,
        req: &PreviewSessionRoute,
        allowed: &[(&str, &Path)],
        client: &ClientObservation<'_>,
    ) -> Result<ModelSelection, ApiError> {
        let now_ms = parse_now(now)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        let route = route::preview(&tx, now_ms, req)?
            .route
            .ok_or_else(|| unsupported("请明确选择模型。"))?;
        let current =
            Discovery::current(&tx, now_ms, &req.chat_id, &req.harness_id, &req.scope_id)?;
        let basis = current.observe(&tx, now_ms, allowed, client, None)?;
        require_model(&basis, &route)?;
        let refresh = refresh_id(&tx, &route)?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(ModelSelection {
            route,
            basis,
            read_grant: current.grant.id,
            refresh,
        })
    }

    /// Without a message this is a read-only selection check. With a
    /// freshly verified message/scope/grant, also check the exact send.
    /// Chat still owns its selection counter and dispatch spends authority.
    pub fn harness_check_model(
        &self,
        now: &str,
        selection: &ModelSelection,
        allowed: &[(&str, &Path)],
        client: &ClientObservation<'_>,
        send: Option<(&Message, &ExecutionScope, &ExecutionGrant)>,
    ) -> Result<EnvironmentSnapshot, ApiError> {
        let now_ms = parse_now(now)?;
        let tx = self
            .db
            .unchecked_transaction()
            .map_err(|e| invalid(e.to_string()))?;
        let route = selection.route();
        let current = Discovery::current(
            &tx,
            now_ms,
            &route.chat_id,
            &route.harness_id,
            &route.scope_id,
        )?;
        let basis = selection.basis();
        if now_ms < parse_now(&basis.verified_at)? || now_ms >= parse_now(&basis.expires_at)? {
            return Err(expired("选择依据不在有效期内，须重新预览。"));
        }
        let stored = sessions::route(&tx, &route.id).map_err(|e| invalid(e.to_string()))?;
        if current.grant.id != selection.read_grant
            || refresh_id(&tx, route)? != selection.refresh
            || !stored.is_some_and(|r| {
                r.generation == basis.scope.generation && super::read::route_to_public(&r) == *route
            })
        {
            return Err(stale("路由、读权或目录已变化，须重新预览。"));
        }
        let authority = if let Some((message, scope, grant)) = send {
            selection.check_message(message, scope)?;
            Some((scope, grant))
        } else {
            None
        };
        let mut checked = current.observe(&tx, now_ms, allowed, client, authority)?;
        require_model(&checked, route)?;
        if checked.scope != basis.scope
            || checked.harness.source_id != basis.harness.source_id
            || checked.harness.account_id != basis.harness.account_id
            || checked.harness.profile_id != basis.harness.profile_id
            || checked.capability_revision != basis.capability_revision
        {
            return Err(stale("选择的环境或目录修订不一致。"));
        }
        if send.is_some() && !checked.executable {
            return Err(ApiError::new(
                handoff::api::code::NOT_PERMITTED,
                "发送许可或路由条件已失效。",
                None,
                &["重新核实目标与许可"],
            ));
        }
        checked.limit_expiry(&basis.expires_at)?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(checked)
    }
}
