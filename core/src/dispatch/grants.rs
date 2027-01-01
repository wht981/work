use super::access::{
    begin, db_err, expired, hidden, invalid, not_permitted, parse_now, passed, require_perm, stale,
    target_mismatch, uncertain, visible_scope,
};
use super::events::emit_grant_changed;
use super::request::{check_request, fingerprint, insert_request, ok_outcome, replay_id, Dedup};
use super::scope::grant_to_public;
use super::submit::TaskCheck;
use super::{
    store, ApprovalRequestView, DispatchCaller, GrantDecisionView, GrantRevokeView, DECISION_ALLOW,
    DECISION_DENY,
};
use handoff::api::execution::{
    DecideExecutionGrant, RequestExecutionApproval, RevokeExecutionGrant,
};
use handoff::api::ApiError;

/// The single purpose a grant issued for one frozen scope carries. Contract
/// permissions map directly; any other action label is an external dispatch
/// purpose and therefore requires the independent `execute` permission.
fn scope_permission(action: &str) -> &str {
    match action {
        "disclose" => "disclose",
        "approve" => "approve",
        "read" => "read",
        "write" => "write",
        "external_read" => "external_read",
        _ => "execute",
    }
}

impl<P, W> crate::Core<P, W> {
    /// RequestExecutionApproval (write/write).
    pub fn execution_request_approval(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &RequestExecutionApproval,
    ) -> Result<ApprovalRequestView, ApiError> {
        let now_ms = parse_now(now)?;
        require_perm(caller, "write")?;
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let scope = store::scope(&tx, &req.scope_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if !visible_scope(caller, &scope) || caller.actor_id != scope.actor_id {
            return Err(hidden());
        }
        if req.expected_revision != scope.revision {
            return Err(stale("预期修订与当前范围修订不符。"));
        }
        if passed(now_ms, scope.expires_at_ms) {
            return Err(expired("范围已过有效期，重新预览并申请。"));
        }
        let current = store::target_version(&tx, &scope.target_id).map_err(db_err)?;
        if current.as_deref() != Some(scope.target_version.as_str()) {
            return Err(stale("目标版本已变化或无法核实。"));
        }
        let params = fingerprint(&serde_json::json!({
            "scopeId": req.scope_id,
            "expectedRevision": req.expected_revision,
        }))?;
        match check_request(
            &tx,
            &req.request_id,
            "RequestExecutionApproval",
            caller,
            &params,
        )? {
            Dedup::Pending => return Err(uncertain("上次同标识请求状态不明。")),
            Dedup::Replay(outcome) => {
                let id = replay_id(&outcome)?;
                let scope = store::scope(&tx, &id).map_err(db_err)?.ok_or_else(hidden)?;
                tx.commit().map_err(db_err)?;
                return Ok(ApprovalRequestView {
                    request_id: req.request_id.clone(),
                    scope_id: scope.id.clone(),
                    scope_revision: scope.revision,
                    state: scope.approval_state.clone(),
                    replayed: true,
                });
            }
            Dedup::None => {}
        }
        match scope.approval_state.as_str() {
            "approved" => return Err(invalid("该范围已批准，不重复申请。")),
            "denied" => return Err(invalid("该范围已被拒绝，需新预览。")),
            "pending" => {}
            _ => store::scope_set_approval_state(&tx, &scope.id, "pending").map_err(db_err)?,
        }
        insert_request(
            &tx,
            &req.request_id,
            "RequestExecutionApproval",
            caller,
            &params,
            &ok_outcome("scope", &scope.id),
        )?;
        tx.commit().map_err(db_err)?;
        Ok(ApprovalRequestView {
            request_id: req.request_id.clone(),
            scope_id: scope.id,
            scope_revision: scope.revision,
            state: "pending".to_string(),
            replayed: false,
        })
    }

    /// DecideExecutionGrant (approve/approve). Only the actor can decide;
    /// denial never spends or applies, approval issues one single-purpose grant.
    pub fn execution_decide_grant(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &DecideExecutionGrant,
    ) -> Result<GrantDecisionView, ApiError> {
        self.decide_grant(caller, now, req, None)
    }

    pub(crate) fn decide_grant(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &DecideExecutionGrant,
        task: Option<&TaskCheck<'_>>,
    ) -> Result<GrantDecisionView, ApiError> {
        let now_ms = parse_now(now)?;
        if caller.manager {
            return Err(not_permitted("manager 不能代他人批准许可。"));
        }
        require_perm(caller, "approve")?;
        if req.decision != DECISION_ALLOW && req.decision != DECISION_DENY {
            return Err(invalid("decision 只能是 allow 或 deny。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let scope = store::scope(&tx, &req.scope_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if caller.source_id != scope.source_id
            || caller.account_id != scope.account_id
            || caller.profile_id != scope.profile_id
            || caller.actor_id != scope.actor_id
        {
            return Err(hidden());
        }
        if req.expected_revision != scope.revision {
            return Err(stale("预期修订与当前范围修订不符。"));
        }
        if passed(now_ms, scope.expires_at_ms) {
            return Err(expired("范围已过有效期，重新预览后再决定。"));
        }
        let current = store::target_version(&tx, &scope.target_id).map_err(db_err)?;
        if current.as_deref() != Some(scope.target_version.as_str()) {
            return Err(stale("目标版本已变化或无法核实。"));
        }
        if req.decision == DECISION_ALLOW {
            match (scope.action == Self::TASK_EXECUTE, task) {
                (true, Some(check)) => {
                    check(&tx, now_ms, None)?;
                }
                (false, None) => {}
                _ => return Err(hidden()),
            }
        }
        let params = fingerprint(&serde_json::json!({
            "scopeId": req.scope_id,
            "expectedRevision": req.expected_revision,
            "decision": req.decision,
        }))?;
        match check_request(
            &tx,
            &req.request_id,
            "DecideExecutionGrant",
            caller,
            &params,
        )? {
            Dedup::Pending => return Err(uncertain("上次同标识决定状态不明。")),
            Dedup::Replay(outcome) => {
                let id = replay_id(&outcome)?;
                let scope = store::scope(&tx, &req.scope_id)
                    .map_err(db_err)?
                    .ok_or_else(hidden)?;
                let granted = scope.approval_state == "approved";
                let grant = if granted {
                    store::grant(&tx, &id)
                        .map_err(db_err)?
                        .as_ref()
                        .map(grant_to_public)
                } else {
                    None
                };
                let decision = if granted {
                    DECISION_ALLOW
                } else {
                    DECISION_DENY
                };
                tx.commit().map_err(db_err)?;
                return Ok(GrantDecisionView {
                    scope_id: scope.id,
                    scope_revision: scope.revision,
                    decision: decision.to_string(),
                    grant,
                    replayed: true,
                });
            }
            Dedup::None => {}
        }
        if scope.approval_state != "none" && scope.approval_state != "pending" {
            return Err(target_mismatch("该范围修订已有决定，不重复决定。"));
        }
        if req.decision == DECISION_DENY {
            store::scope_set_approval_state(&tx, &scope.id, "denied").map_err(db_err)?;
            insert_request(
                &tx,
                &req.request_id,
                "DecideExecutionGrant",
                caller,
                &params,
                &ok_outcome("scope", &scope.id),
            )?;
            tx.commit().map_err(db_err)?;
            return Ok(GrantDecisionView {
                scope_id: scope.id,
                scope_revision: scope.revision,
                decision: DECISION_DENY.to_string(),
                grant: None,
                replayed: false,
            });
        }
        let grant_id = store::next_id(&tx, "grant", "grant").map_err(db_err)?;
        let grant = store::GrantRow {
            id: grant_id.clone(),
            revision: 1,
            scope_id: scope.id.clone(),
            scope_revision: scope.revision,
            authority_id: caller.actor_id.clone(),
            permission: scope_permission(&scope.action).to_string(),
            expires_at: scope.expires_at.clone(),
            expires_at_ms: scope.expires_at_ms,
            revoked: false,
            spent_by: None,
        };
        store::grant_insert(&tx, &grant).map_err(db_err)?;
        store::scope_set_approval_state(&tx, &scope.id, "approved").map_err(db_err)?;
        emit_grant_changed(&tx, now, &grant.id, 1)?;
        let mut outcome = ok_outcome("grant", &grant.id);
        if scope.action == "chat.send" {
            if let Some(pin) = self.compose_bot_approval(&scope.id).map_err(db_err)? {
                outcome = serde_json::json!({
                    "ok": {"kind": "grant", "id": grant.id},
                    "chatBot": pin,
                })
                .to_string();
            }
        }
        insert_request(
            &tx,
            &req.request_id,
            "DecideExecutionGrant",
            caller,
            &params,
            &outcome,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(GrantDecisionView {
            scope_id: scope.id,
            scope_revision: scope.revision,
            decision: DECISION_ALLOW.to_string(),
            grant: Some(grant_to_public(&grant)),
            replayed: false,
        })
    }

    /// RevokeExecutionGrant (write/write). The actor or an authorized manager
    /// may revoke; spent facts are preserved and the revision increments.
    pub fn execution_revoke_grant(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &RevokeExecutionGrant,
    ) -> Result<GrantRevokeView, ApiError> {
        let _now_ms = parse_now(now)?;
        require_perm(caller, "write")?;
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let grant = store::grant(&tx, &req.grant_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let scope = store::scope(&tx, &grant.scope_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if caller.source_id != scope.source_id
            || caller.account_id != scope.account_id
            || caller.profile_id != scope.profile_id
            || (!caller.manager && caller.actor_id != scope.actor_id)
        {
            return Err(hidden());
        }
        let params = fingerprint(&serde_json::json!({
            "grantId": req.grant_id,
            "expectedRevision": req.expected_revision,
        }))?;
        match check_request(
            &tx,
            &req.request_id,
            "RevokeExecutionGrant",
            caller,
            &params,
        )? {
            Dedup::Pending => return Err(uncertain("上次同标识撤权状态不明。")),
            Dedup::Replay(outcome) => {
                let id = replay_id(&outcome)?;
                let grant = store::grant(&tx, &id).map_err(db_err)?.ok_or_else(hidden)?;
                tx.commit().map_err(db_err)?;
                return Ok(GrantRevokeView {
                    grant: grant_to_public(&grant),
                    replayed: true,
                });
            }
            Dedup::None => {}
        }
        if req.expected_revision != grant.revision {
            return Err(stale("预期修订与当前许可修订不符。"));
        }
        if grant.revoked {
            return Err(target_mismatch("许可已撤回，不重复撤回。"));
        }
        let Some(new_revision) =
            store::grant_revoke(&tx, &grant.id, grant.revision).map_err(db_err)?
        else {
            return Err(stale("许可修订已变化，重读后再撤回。"));
        };
        let updated = store::grant(&tx, &grant.id)
            .map_err(db_err)?
            .unwrap_or(grant);
        emit_grant_changed(&tx, now, &updated.id, new_revision)?;
        insert_request(
            &tx,
            &req.request_id,
            "RevokeExecutionGrant",
            caller,
            &params,
            &ok_outcome("grant", &updated.id),
        )?;
        tx.commit().map_err(db_err)?;
        // Revocation keeps spent facts; it never pretends to interrupt runs.
        Ok(GrantRevokeView {
            grant: grant_to_public(&updated),
            replayed: false,
        })
    }
}
