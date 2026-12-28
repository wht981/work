use super::{db_err, AccessGrant, DResult, EventsDomain, Failure, Reader};
use handoff::api::events::ViewQuery;

impl EventsDomain<'_> {
    fn close_reader_subscriptions(&self, reader: &Reader) -> DResult<()> {
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        tx.execute(
            "UPDATE events_subscriptions SET state='closed'
             WHERE archive=?1 AND principal=?2 AND account=?3 AND scope=?4 AND purpose=?5
               AND state != 'closed'",
            rusqlite::params![
                reader.archive,
                reader.principal,
                reader.account,
                reader.scope,
                self.handle_purpose(reader)
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    fn close_query_subscriptions(&self, reader: &Reader, query_id: &str) -> DResult<()> {
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        // 范围缩小：关闭该查询订阅是一次性状态迁移（已 closed 不重复写），
        // 后续重放统一 Denied；不删除批次/游标缓存。
        tx.execute(
            "UPDATE events_subscriptions SET state='closed'
             WHERE archive=?1 AND query_id=?2 AND purpose=?3 AND state != 'closed'",
            rusqlite::params![reader.archive, query_id, self.handle_purpose(reader)],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// 身份可验证但撤权/过期时关闭该主体订阅并统一 denied；身份不可验证
    /// 一律拒绝且零副作用（不读写任何账本/订阅）。
    pub(crate) fn precheck_reader(&self, reader: &Reader) -> DResult<AccessGrant> {
        let grant = self.access.grant(reader, self.now, None);
        if !grant.identity_verified {
            return Err(Failure::Denied);
        }
        if !grant.allowed || self.now >= grant.expires_at {
            self.close_reader_subscriptions(reader).ok();
            return Err(Failure::Denied);
        }
        Ok(grant)
    }

    /// 整体权限允许后的查询级范围检查：拒绝时按裁定关闭该查询订阅（一次性
    /// 状态迁移）并返回 Denied；身份不可验证仍零副作用拒绝。
    pub(super) fn precheck_query(
        &self,
        reader: &Reader,
        query: &ViewQuery,
    ) -> DResult<AccessGrant> {
        let grant = self.access.grant(reader, self.now, Some(query));
        if !grant.identity_verified {
            return Err(Failure::Denied);
        }
        if !grant.allowed || self.now >= grant.expires_at {
            self.close_query_subscriptions(reader, &query.id).ok();
            return Err(Failure::Denied);
        }
        Ok(grant)
    }
}
