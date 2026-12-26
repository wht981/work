use super::access::{
    begin, db_err, expired, hidden, invalid, not_permitted, passed, visible_run, withdrawn,
};
use super::time::parse_rfc3339_millis;
use super::{store, DispatchCaller};
use handoff::api::ApiError;
use rusqlite::Transaction;

impl<P, W> crate::Core<P, W> {
    /// Trusted seam: register one independent read authority for external
    /// reconciliation. It never grants send rights.
    pub fn execution_register_read_grant(
        &self,
        id: &str,
        source_id: &str,
        account_id: &str,
        profile_id: &str,
        expires_at: &str,
    ) -> Result<(), ApiError> {
        if id.trim().is_empty()
            || source_id.trim().is_empty()
            || account_id.trim().is_empty()
            || profile_id.trim().is_empty()
        {
            return Err(invalid("读权标识、来源与账户必须非空。"));
        }
        let expires_at_ms = parse_rfc3339_millis(expires_at)
            .ok_or_else(|| invalid("读权有效期必须是合法 RFC3339 时间戳。"))?;
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        if store::read_grant(&tx, id).map_err(db_err)?.is_some() {
            return Err(invalid("读权标识已存在。"));
        }
        store::read_grant_insert(
            &tx,
            &store::ReadGrantRow {
                id: id.to_string(),
                source_id: source_id.to_string(),
                account_id: account_id.to_string(),
                profile_id: profile_id.to_string(),
                expires_at: expires_at.to_string(),
                expires_at_ms,
                revoked: false,
                revision: 1,
            },
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub fn execution_revoke_read_grant(&self, id: &str) -> Result<bool, ApiError> {
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let changed = store::read_grant_revoke(&tx, id).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(changed)
    }

    /// Revoke every read grant for one `(source, account, profile)` subject in
    /// both read-grant tables atomically. Distinct from per-id revoke.
    pub fn execution_revoke_read_grants_for_subject(
        &self,
        source_id: &str,
        account_id: &str,
        profile_id: &str,
    ) -> Result<usize, ApiError> {
        if source_id.trim().is_empty()
            || account_id.trim().is_empty()
            || profile_id.trim().is_empty()
        {
            return Err(invalid("读权主体标识必须非空。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let n = store::read_grant_revoke_subject(&tx, source_id, account_id, profile_id)
            .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(n)
    }
}

/// Both reconciliation paths must re-authorize *before* returning cached data.
pub(super) fn authorize_lookup(
    tx: &Transaction<'_>,
    caller: &DispatchCaller,
    run: &store::RunRow,
    now_ms: i64,
) -> Result<(), ApiError> {
    if !visible_run(caller, run) {
        return Err(hidden());
    }
    // Independent read authority; checked before the dedup cache.
    match store::read_grant_effective(tx, &run.source_id, &run.account_id, &run.profile_id, now_ms)
        .map_err(db_err)?
    {
        None => return Err(not_permitted("缺少独立的外部核对读权。")),
        Some(grant) if grant.revoked => {
            return Err(withdrawn("读权已撤回，停止核对并零查询。"));
        }
        Some(grant) if passed(now_ms, grant.expires_at_ms) => {
            return Err(expired("读权已过期，不延长权限。"));
        }
        Some(_) => {}
    }
    let grant = store::grant(tx, &run.grant_id)
        .map_err(db_err)?
        .ok_or_else(hidden)?;
    if grant.revoked {
        return Err(withdrawn("许可已撤回，停止核对并零查询。"));
    }
    Ok(())
}
