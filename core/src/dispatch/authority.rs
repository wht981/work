use super::access::{
    begin, busy, db_err, expired, hidden, invalid, not_permitted, passed, spent_err, stale,
    withdrawn,
};
use super::store;
use handoff::api::ApiError;
use rusqlite::{OptionalExtension, Transaction};

pub(super) struct GrantSpend {
    pub run_id: String,
    pub grant_id: String,
}

impl<P, W> crate::Core<P, W> {
    /// Atomic single-use grant spend on a caller-owned transaction. Never
    /// opens a second connection; commits or rolls back with the caller's tx.
    pub fn execution_spend_grant_in_tx(
        &self,
        tx: &Transaction<'_>,
        grant_id: &str,
        expected_revision: i64,
        run_id: &str,
    ) -> Result<(), ApiError> {
        if store::grant_spend(tx, grant_id, expected_revision, run_id).map_err(db_err)? {
            Ok(())
        } else {
            Err(spent_err())
        }
    }

    /// Trusted seam: set a shared budget pool's remaining attempts. Multiple
    /// scopes bound to one pool share this single counter.
    pub fn execution_set_budget_pool(&self, pool_id: &str, remaining: i64) -> Result<(), ApiError> {
        if pool_id.trim().is_empty() || remaining < 0 {
            return Err(invalid("共享额度池标识非空且剩余次数非负。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        tx.execute(
            "INSERT INTO dispatch_budget_pool VALUES(?1, ?2) ON CONFLICT(pool_id) DO UPDATE SET remaining=excluded.remaining",
            rusqlite::params![pool_id, remaining],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// Bind a scope to a shared budget pool (or unbind with None pool_id).
    pub fn execution_bind_scope_pool(
        &self,
        scope_id: &str,
        pool_id: Option<&str>,
    ) -> Result<(), ApiError> {
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        if store::scope(&tx, scope_id).map_err(db_err)?.is_none() {
            return Err(hidden());
        }
        match pool_id {
            Some(pid) if !pid.trim().is_empty() => {
                tx.execute(
                    "INSERT INTO dispatch_scope_pool VALUES(?1, ?2) ON CONFLICT(scope_id) DO UPDATE SET pool_id=excluded.pool_id",
                    rusqlite::params![scope_id, pid],
                )
                .map_err(db_err)?;
            }
            _ => {
                tx.execute(
                    "DELETE FROM dispatch_scope_pool WHERE scope_id=?1",
                    [scope_id],
                )
                .map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// Trusted seam: optional remaining budget units for one scope. Absence
    /// means the wiring does not meter this scope; presence is enforced
    /// atomically with the single send registration.
    pub fn execution_set_scope_limit(
        &self,
        scope_id: &str,
        remaining: i64,
    ) -> Result<(), ApiError> {
        if remaining < 0 {
            return Err(invalid("剩余限额不能为负。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        if store::scope(&tx, scope_id).map_err(db_err)?.is_none() {
            return Err(hidden());
        }
        store::scope_limit_set(&tx, scope_id, remaining).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// Validate, exclude other writers and spend in this order. Any error
    /// aborts the caller's attempt registration, including the budget debit.
    pub(super) fn spend_for_attempt(
        &self,
        tx: &Transaction<'_>,
        scope: &store::ScopeRow,
        expected_revision: i64,
        now_ms: i64,
        exclude_chat_request: Option<&str>,
    ) -> Result<GrantSpend, ApiError> {
        if expected_revision != scope.revision {
            return Err(stale("预期修订与当前范围修订不符。"));
        }
        if passed(now_ms, scope.expires_at_ms) {
            return Err(expired("范围已过有效期，重新预览并获批。"));
        }
        let current = store::target_version(tx, &scope.target_id).map_err(db_err)?;
        if current.as_deref() != Some(scope.target_version.as_str()) {
            return Err(stale("目标版本已变化或无法核实。"));
        }
        if store::generation(tx, &scope.route_ref).map_err(db_err)? != Some(scope.generation) {
            return Err(stale("原路由代次已变化或无法核实，重新冻结范围。"));
        }
        let grant = store::grant_for_scope(tx, &scope.id, scope.revision)
            .map_err(db_err)?
            .ok_or_else(|| not_permitted("该范围尚无有效许可。"))?;
        if grant.permission != "execute" {
            return Err(not_permitted("许可目的不是 execute，不能提交执行。"));
        }
        if grant.revoked {
            return Err(withdrawn("许可已撤回，停止提交。"));
        }
        if passed(now_ms, grant.expires_at_ms) {
            return Err(expired("许可已过有效期，不恢复旧批准。"));
        }
        if grant.spent_by.is_some() {
            return Err(spent_err());
        }

        let pool_id = check_budget(tx, scope)?;
        require_idle(tx, scope, exclude_chat_request)?;
        let run_id = store::next_id(tx, "run", "run").map_err(db_err)?;
        self.execution_spend_grant_in_tx(tx, &grant.id, grant.revision, &run_id)?;
        if let Some(pid) = pool_id.as_deref() {
            if tx
                .execute(
                    "UPDATE dispatch_budget_pool SET remaining=remaining-1 WHERE pool_id=?1 AND remaining>=1",
                    rusqlite::params![pid],
                )
                .map_err(db_err)?
                != 1
            {
                return Err(not_permitted("超出已批准共享限额。"));
            }
        } else if store::scope_limit(tx, &scope.id).map_err(db_err)?.is_some()
            && !store::scope_limit_decrement(tx, &scope.id, 1).map_err(db_err)?
        {
            return Err(not_permitted("超出已批准限额。"));
        }

        Ok(GrantSpend {
            run_id,
            grant_id: grant.id,
        })
    }
}

fn check_budget(tx: &Transaction<'_>, scope: &store::ScopeRow) -> Result<Option<String>, ApiError> {
    let pool_id: Option<String> = tx
        .query_row(
            "SELECT pool_id FROM dispatch_scope_pool WHERE scope_id=?1",
            [&scope.id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    if let Some(pid) = pool_id.as_deref() {
        let rem: Option<i64> = tx
            .query_row(
                "SELECT remaining FROM dispatch_budget_pool WHERE pool_id=?1",
                [pid],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if rem.unwrap_or(0) <= 0 {
            return Err(not_permitted("超出已批准共享限额。"));
        }
    } else if let Some(remaining) = store::scope_limit(tx, &scope.id).map_err(db_err)? {
        if remaining <= 0 {
            return Err(not_permitted("超出已批准限额。"));
        }
    }
    Ok(pool_id)
}

fn require_idle(
    tx: &Transaction<'_>,
    scope: &store::ScopeRow,
    exclude_chat_request: Option<&str>,
) -> Result<(), ApiError> {
    if store::writer_by_route(
        tx,
        &scope.source_id,
        &scope.account_id,
        &scope.profile_id,
        &scope.route_ref,
    )
    .map_err(db_err)?
    {
        return Err(busy());
    }
    if store::writer_by_action(tx, scope).map_err(db_err)? {
        return Err(busy());
    }
    if crate::ledger::cross_writer_busy_excluding(
        tx,
        &scope.source_id,
        &scope.account_id,
        &scope.profile_id,
        &scope.route_ref,
        None,
        exclude_chat_request,
    )
    .map_err(db_err)?
    {
        return Err(busy());
    }
    Ok(())
}
