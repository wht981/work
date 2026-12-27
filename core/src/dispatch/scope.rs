use super::access::{
    begin, db_err, hidden, invalid, parse_now, passed, require_perm, stale, visible_scope,
};
use super::time::parse_rfc3339_millis;
use super::{store, DispatchCaller, ScopeView};
use handoff::api::execution::{ExecutionGrant, ExecutionScope, ReadExecutionScope};
use handoff::api::ApiError;

fn scope_to_public(row: &store::ScopeRow) -> ExecutionScope {
    ExecutionScope {
        id: row.id.clone(),
        revision: row.revision,
        actor_id: row.actor_id.clone(),
        origin_id: row.origin_id.clone(),
        action: row.action.clone(),
        account_id: row.account_id.clone(),
        profile_id: row.profile_id.clone(),
        target_id: row.target_id.clone(),
        target_version: row.target_version.clone(),
        content_ref: row.content_ref.clone(),
        route_ref: row.route_ref.clone(),
        capability_revision: row.capability_revision,
        limits_ref: row.limits_ref.clone(),
        expires_at: row.expires_at.clone(),
    }
}

pub(super) fn grant_to_public(row: &store::GrantRow) -> ExecutionGrant {
    ExecutionGrant {
        id: row.id.clone(),
        revision: row.revision,
        scope_id: row.scope_id.clone(),
        scope_revision: row.scope_revision,
        authority_id: row.authority_id.clone(),
        permission: row.permission.clone(),
        expires_at: row.expires_at.clone(),
        revoked: row.revoked,
        spent_by: row.spent_by.clone(),
    }
}

impl<P, W> crate::Core<P, W> {
    /// Freeze one immutable execution scope preview. Trusted wiring (#66/#68/#69)
    /// supplies the verified actor, target version, content and route refs.
    pub fn execution_freeze_scope(
        &self,
        caller: &DispatchCaller,
        scope: &ExecutionScope,
        generation: i64,
    ) -> Result<ExecutionScope, ApiError> {
        require_perm(caller, "write")?;
        let required = [
            &scope.id,
            &scope.actor_id,
            &scope.origin_id,
            &scope.action,
            &scope.account_id,
            &scope.profile_id,
            &scope.target_id,
            &scope.target_version,
            &scope.content_ref,
            &scope.route_ref,
            &scope.limits_ref,
        ];
        if required.iter().any(|s| s.trim().is_empty()) {
            return Err(invalid("执行范围的必要字段必须非空。"));
        }
        if scope.revision < 1 || scope.capability_revision < 0 || generation < 1 {
            return Err(invalid("执行范围修订必须为正安全整数。"));
        }
        let expires_at_ms = parse_rfc3339_millis(&scope.expires_at)
            .ok_or_else(|| invalid("范围有效期必须是合法 RFC3339 时间戳。"))?;
        if scope.actor_id != caller.actor_id
            || scope.account_id != caller.account_id
            || scope.profile_id != caller.profile_id
            || caller.source_id.trim().is_empty()
        {
            return Err(hidden());
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        if store::scope(&tx, &scope.id).map_err(db_err)?.is_some() {
            return Err(invalid("范围预览不可变；调整范围请生成新的 scopeId。"));
        }
        match store::generation(&tx, &scope.route_ref).map_err(db_err)? {
            Some(current) if current != generation => {
                return Err(stale("路由连接代次已变化，重新冻结范围。"));
            }
            Some(_) => {}
            None => store::generation_set(&tx, &scope.route_ref, generation).map_err(db_err)?,
        }
        let row = store::ScopeRow {
            id: scope.id.clone(),
            revision: scope.revision,
            actor_id: scope.actor_id.clone(),
            origin_id: scope.origin_id.clone(),
            action: scope.action.clone(),
            account_id: scope.account_id.clone(),
            profile_id: scope.profile_id.clone(),
            target_id: scope.target_id.clone(),
            target_version: scope.target_version.clone(),
            content_ref: scope.content_ref.clone(),
            route_ref: scope.route_ref.clone(),
            capability_revision: scope.capability_revision,
            limits_ref: scope.limits_ref.clone(),
            expires_at: scope.expires_at.clone(),
            expires_at_ms,
            source_id: caller.source_id.clone(),
            generation,
            approval_state: "none".to_string(),
        };
        store::scope_insert(&tx, &row).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(scope_to_public(&row))
    }

    /// Trusted seam: update the current version of an execution target. #74
    /// wires chat message revisions, material versions and deliveries here.
    pub fn execution_set_target_version(
        &self,
        target_id: &str,
        version: &str,
    ) -> Result<(), ApiError> {
        if target_id.trim().is_empty() || version.trim().is_empty() {
            return Err(invalid("目标标识与版本必须非空。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        store::target_set(&tx, target_id, version).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// Re-registering the current connection is idempotent. An old reconnect
    /// notification must never revive a previous generation's authority.
    pub fn execution_register_route_generation(
        &self,
        route_ref: &str,
        generation: i64,
    ) -> Result<(), ApiError> {
        if route_ref.trim().is_empty() || generation < 1 {
            return Err(invalid("路由引用与代次非法。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        if store::generation(&tx, route_ref)
            .map_err(db_err)?
            .is_some_and(|current| generation < current)
        {
            return Err(stale("不能回退路由连接代次。"));
        }
        store::generation_set(&tx, route_ref, generation).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub fn execution_advance_route_generation(&self, route_ref: &str) -> Result<i64, ApiError> {
        if route_ref.trim().is_empty() {
            return Err(invalid("路由引用必须非空。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let next = store::generation_advance(&tx, route_ref).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(next)
    }

    /// ReadExecutionScope (read/read).
    pub fn execution_read_scope(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &ReadExecutionScope,
    ) -> Result<ScopeView, ApiError> {
        let now_ms = parse_now(now)?;
        require_perm(caller, "read")?;
        store::ensure(&self.db).map_err(db_err)?;
        let scope = store::scope(&self.db, &req.scope_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if !visible_scope(caller, &scope) {
            return Err(hidden());
        }
        let grants = store::grants_for_scope(&self.db, &scope.id).map_err(db_err)?;
        let mut limitations = Vec::new();
        if passed(now_ms, scope.expires_at_ms) {
            limitations.push("scope_expired".to_string());
        }
        match scope.approval_state.as_str() {
            "pending" => limitations.push("awaiting_approval".to_string()),
            "denied" => limitations.push("approval_denied".to_string()),
            "none" => limitations.push("approval_not_requested".to_string()),
            _ => {}
        }
        if grants.is_empty() {
            limitations.push("no_grant".to_string());
        }
        for grant in &grants {
            if grant.revoked {
                limitations.push(format!("grant_revoked:{}", grant.id));
            } else if passed(now_ms, grant.expires_at_ms) {
                limitations.push(format!("grant_expired:{}", grant.id));
            } else if grant.spent_by.is_some() {
                limitations.push(format!("grant_spent:{}", grant.id));
            }
        }
        Ok(ScopeView {
            scope: scope_to_public(&scope),
            pending_approval: scope.approval_state == "pending",
            approved: scope.approval_state == "approved",
            grants: grants.iter().map(grant_to_public).collect(),
            differences: vec![
                format!("action:{}", scope.action),
                format!("target:{}@{}", scope.target_id, scope.target_version),
                format!("content:{}", scope.content_ref),
                format!("route:{}", scope.route_ref),
            ],
            limitations,
        })
    }
}
