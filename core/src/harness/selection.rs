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
use std::sync::Arc;

/// For single-path observations, keep the verified target with the local
/// choice. Never serialize it or expose it via preview/selection diagnostics.
/// Same-path file replacement still needs the host's installation pin.
#[derive(PartialEq)]
struct SelectedExecutable(std::path::PathBuf);

impl std::fmt::Debug for SelectedExecutable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SelectedExecutable(..)")
    }
}

#[derive(Debug)]
pub struct ModelSelection {
    route: SessionRoute,
    executable: SelectedExecutable,
    binding: Option<super::mode::Binding>,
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

fn refresh_id(tx: &Transaction<'_>, scope_id: &str, caps: &str) -> Result<String, ApiError> {
    registry::latest_refresh(tx, scope_id, None)
        .map_err(|e| invalid(e.to_string()))?
        .filter(|(_, id)| id.as_deref() == Some(caps))
        .map(|(request, _)| request)
        .ok_or_else(|| stale("目录核实记录已变化。"))
}

fn require_model(
    snapshot: &EnvironmentSnapshot,
    req: &PreviewSessionRoute,
    caps: &str,
) -> Result<(), ApiError> {
    if !snapshot.installed {
        return Err(unsupported("未核实当前来源的安装路径或版本。"));
    }
    if !snapshot.authenticated {
        return Err(unsupported("当前账号、档案、实例代次或核实时效不符。"));
    }
    if !snapshot.readable {
        return Err(super::access::offline());
    }
    if snapshot.model_id.is_none()
        || snapshot.model_id != req.model_id
        || snapshot.capabilities_id.as_deref() != Some(caps)
        || !snapshot.actions.contains(&req.mode)
        || !snapshot.actions.iter().any(|a| a == "send")
    {
        return Err(unsupported("须核实当前档案下该模型的会话方式与发送能力。"));
    }
    Ok(())
}

/// Keep one slot per chooser. An old confirmation cannot consume a later
/// preview, including an identical choice after A -> B -> A.
#[derive(Default)]
pub struct SessionChoice {
    pending: Option<Arc<SessionPreview>>,
}

impl SessionChoice {
    pub fn cancel(&mut self, preview: &Arc<SessionPreview>) -> Result<(), ApiError> {
        if !self
            .pending
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(p, preview))
        {
            return Err(stale("预览已取消、改选或确认，请重新预览。"));
        }
        self.pending = None;
        Ok(())
    }
}

/// Process-local immutable view. There is no route ID to submit until
/// confirmation, and no native handle is exposed to the caller.
#[derive(Debug)]
pub struct SessionPreview {
    request: PreviewSessionRoute,
    executable: SelectedExecutable,
    candidate: route::Candidate,
    basis: EnvironmentSnapshot,
    read_grant: String,
    refresh: String,
}

impl SessionPreview {
    pub fn request(&self) -> &PreviewSessionRoute {
        &self.request
    }

    pub fn basis(&self) -> &EnvironmentSnapshot {
        &self.basis
    }

    pub fn differences(&self) -> &[String] {
        &self.candidate.assessment.differences
    }

    fn evaluate(
        tx: &Transaction<'_>,
        now_ms: i64,
        req: &PreviewSessionRoute,
        allowed: &[(&str, &Path)],
        client: &ClientObservation<'_>,
    ) -> Result<Self, ApiError> {
        let candidate = route::evaluate(tx, now_ms, req)?;
        let current = Discovery::current(tx, now_ms, &req.chat_id, &req.harness_id, &req.scope_id)?;
        let basis = current.observe(tx, now_ms, allowed, client, None)?;
        require_model(&basis, req, &candidate.capabilities_id)?;
        let executable = client
            .executable
            .ok_or_else(|| unsupported("未核实安装目标。"))?;
        let refresh = refresh_id(tx, &req.scope_id, &candidate.capabilities_id)?;
        Ok(Self {
            request: req.clone(),
            executable: SelectedExecutable(executable.to_owned()),
            candidate,
            basis,
            read_grant: current.grant.id,
            refresh,
        })
    }

    fn publish(self, tx: &Transaction<'_>) -> Result<ModelSelection, ApiError> {
        let route = self.candidate.publish(tx, &self.request)?;
        Ok(ModelSelection {
            route,
            executable: self.executable,
            binding: self.candidate.assessment.binding,
            basis: self.basis,
            read_grant: self.read_grant,
            refresh: self.refresh,
        })
    }
}

fn check_time(basis: &EnvironmentSnapshot, now_ms: i64) -> Result<(), ApiError> {
    if now_ms < parse_now(&basis.verified_at)? || now_ms >= parse_now(&basis.expires_at)? {
        return Err(expired("选择依据不在有效期内，须重新预览。"));
    }
    Ok(())
}

impl<P, W> crate::Core<P, W> {
    /// Replacing a preview invalidates the previous one even if this
    /// request fails. Nothing in the database is changed.
    pub fn harness_preview_session(
        &self,
        now: &str,
        choice: &mut SessionChoice,
        req: &PreviewSessionRoute,
        allowed: &[(&str, &Path)],
        client: &ClientObservation<'_>,
    ) -> Result<Arc<SessionPreview>, ApiError> {
        choice.pending = None;
        let now_ms = parse_now(now)?;
        let tx = self
            .db
            .unchecked_transaction()
            .map_err(|e| invalid(e.to_string()))?;
        let preview = Arc::new(SessionPreview::evaluate(&tx, now_ms, req, allowed, client)?);
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        choice.pending = Some(Arc::clone(&preview));
        Ok(preview)
    }

    /// Consume only this chooser's current preview. Recheck the same
    /// selection in the transaction that publishes the immutable route.
    pub fn harness_confirm_session(
        &mut self,
        now: &str,
        choice: &mut SessionChoice,
        preview: &Arc<SessionPreview>,
        allowed: &[(&str, &Path)],
        client: &ClientObservation<'_>,
    ) -> Result<ModelSelection, ApiError> {
        choice.cancel(preview)?;
        let now_ms = parse_now(now)?;
        check_time(&preview.basis, now_ms)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        let mut current =
            SessionPreview::evaluate(&tx, now_ms, preview.request(), allowed, client)?;
        if current.candidate != preview.candidate
            || current.executable != preview.executable
            || current.basis.scope != preview.basis.scope
            || current.basis.harness != preview.basis.harness
            || current.basis.capability_revision != preview.basis.capability_revision
            || current.basis.actions != preview.basis.actions
            || current.read_grant != preview.read_grant
            || current.refresh != preview.refresh
        {
            return Err(stale("线程归属、环境、能力或读权已变化，请重新预览。"));
        }
        current.basis.limit_expiry(&preview.basis.expires_at)?;
        let selected = current.publish(&tx)?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(selected)
    }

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
        let preview = SessionPreview::evaluate(&tx, now_ms, req, allowed, client)?;
        let selected = preview.publish(&tx)?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(selected)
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
        check_time(basis, now_ms)?;
        let stored = sessions::route(&tx, &route.id)
            .map_err(|e| invalid(e.to_string()))?
            .ok_or_else(|| stale("路由已失效，须重新预览。"))?;
        if current.grant.id != selection.read_grant
            || refresh_id(&tx, &route.scope_id, &route.capabilities_id)? != selection.refresh
            || stored.generation != basis.scope.generation
            || super::read::route_to_public(&stored) != *route
        {
            return Err(stale("路由、读权或目录已变化，须重新预览。"));
        }
        let req = stored.into_request();
        if selection.binding.is_some()
            && route::evaluate(&tx, now_ms, &req)?.assessment.binding != selection.binding
        {
            return Err(stale("原生线程或 Session 修订已变化，须重新预览。"));
        }
        let authority = if let Some((message, scope, grant)) = send {
            selection.check_message(message, scope)?;
            Some((scope, grant))
        } else {
            None
        };
        let mut checked = current.observe(&tx, now_ms, allowed, client, authority)?;
        require_model(&checked, &req, &route.capabilities_id)?;
        if client.executable != Some(selection.executable.0.as_path())
            || checked.scope != basis.scope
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
