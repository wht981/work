//! 外读台账。先核身份，再按当前可见性决定是否回放。先提交外调标记再访问端口。
use super::access::{require_source_owner, scope_verdict, AccessTarget};
use super::catalog::fetch_source;
use super::requests::{encode_result, StoredIdentity};
use super::{begin, db_err};
use crate::materials::{
    conflict, invalid, Failure, MaterialsDomain, PortResult, ScopeAccessPort, ScopeQuery,
    STATE_REVOKED, STATE_UNAVAILABLE,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;

fn peek_lookup_actor(db: &Connection, request_key: &str) -> PortResult<Option<String>> {
    db.query_row(
        "SELECT actor FROM files_lookups WHERE request_key=?1",
        [request_key],
        |r| r.get(0),
    )
    .optional()
    .map_err(db_err)
}

pub(super) fn request_key_check(value: &str) -> PortResult<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return invalid("request key 为空");
    }
    Ok(trimmed.to_string())
}

struct LookupRow {
    identity: StoredIdentity,
    result: Option<String>,
    external: i64,
}

/// 同一笔外读从查重到写回只绑定一次，禁止两次检查之间换键、账户或输入。
pub(super) struct Lookup<'a> {
    domain: &'a MaterialsDomain<'a>,
    key: &'a str,
    pub(super) account_id: &'a str,
    action: &'static str,
    frozen: &'a Value,
}

impl<'a> Lookup<'a> {
    /// 首次授权后先排除跨主体。ReadMaterial 仍在随后核实引用，再查完整身份。
    pub(super) fn open(
        domain: &'a MaterialsDomain<'a>,
        key: &'a str,
        account_id: &'a str,
        action: &'static str,
        frozen: &'a Value,
    ) -> PortResult<Self> {
        if let Some(actor) = peek_lookup_actor(domain.db, key)? {
            if actor != domain.actor {
                return conflict(format!("request key {key} 属于其他主体"));
            }
        }
        Ok(Self {
            domain,
            key,
            account_id,
            action,
            frozen,
        })
    }

    fn check(&self, identity: &StoredIdentity) -> PortResult<()> {
        identity.check(
            &format!("request key {}", self.key),
            &self.domain.actor,
            self.account_id,
            self.action,
            self.frozen,
        )
    }

    pub(super) fn check_identity(&self) -> PortResult<()> {
        let row = self
            .domain
            .db
            .query_row(
                "SELECT actor,account_id,action,frozen FROM files_lookups WHERE request_key=?1",
                [self.key],
                StoredIdentity::from_row,
            )
            .optional()
            .map_err(db_err)?;
        if let Some(identity) = row {
            self.check(&identity)?;
        }
        Ok(())
    }

    fn load(&self, db: &Connection) -> PortResult<Option<LookupRow>> {
        db.query_row(
            "SELECT actor,account_id,action,frozen,result,external
                 FROM files_lookups WHERE request_key=?1",
            [self.key],
            |r| {
                Ok(LookupRow {
                    identity: StoredIdentity::from_row(r)?,
                    result: r.get(4)?,
                    external: r.get(5)?,
                })
            },
        )
        .optional()
        .map_err(db_err)
    }

    pub(super) fn cached(&self) -> PortResult<Option<String>> {
        let Some(row) = self.load(self.domain.db)? else {
            return Ok(None);
        };
        self.check(&row.identity)?;
        match row.result {
            Some(json) => Ok(Some(json)),
            // 外读标记已提交而结果缺失，禁止自动重发。
            None if row.external != 0 => Err(Failure::Unknown),
            None => Ok(None),
        }
    }

    pub(super) fn claim(&self, source_id: &str) -> PortResult<()> {
        let key = self.key;
        let tx = begin(self.domain.db)?;
        // 在写事务内重读，只有同一笔尚未外调且无结果的记录可以认领。
        match self.load(&tx)? {
            Some(LookupRow {
                identity,
                result: None,
                external: 0,
            }) if self.check(&identity).is_ok() => {
                let changed = tx
                    .execute(
                        "UPDATE files_lookups SET external=1,source_id=?1
                         WHERE request_key=?2 AND result IS NULL AND external=0",
                        params![source_id, key],
                    )
                    .map_err(db_err)?;
                if changed != 1 {
                    return conflict(format!("request key {key} 状态已变化"));
                }
            }
            Some(_) => return conflict(format!("request key {key} 已登记")),
            None => {
                tx.execute(
                    "INSERT INTO files_lookups(request_key,actor,account_id,action,frozen,
                        result,external,source_id)
                     VALUES(?1,?2,?3,?4,?5,NULL,1,?6)",
                    params![
                        key,
                        self.domain.actor,
                        self.account_id,
                        self.action,
                        self.frozen.to_string(),
                        source_id
                    ],
                )
                .map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub(super) fn finish_tx<T: Serialize>(
        &self,
        tx: &rusqlite::Transaction<'_>,
        result: &PortResult<T>,
    ) -> PortResult<()> {
        tx.execute(
            "UPDATE files_lookups SET result=?1
             WHERE request_key=?2 AND actor=?3 AND account_id=?4",
            params![
                encode_result(result),
                self.key,
                self.domain.actor,
                self.account_id
            ],
        )
        .map_err(db_err)?;
        Ok(())
    }

    /// 外调返回后写回台账前，重新核对主体权限/账户、来源所有者与状态
    /// （revoked/unavailable）及范围；失效即丢弃结果且不复活已清台账。
    pub(super) fn finish_checked<T: Serialize>(
        &self,
        source_id: &str,
        object_id: &str,
        scope: &dyn ScopeAccessPort,
        query: &ScopeQuery,
        result: &PortResult<T>,
    ) -> PortResult<()> {
        let current_account = self.domain.authorize(
            self.action,
            "external_read",
            AccessTarget {
                source_id: Some(source_id),
                scope_id: Some(&query.scope_id),
                object_id: Some(object_id),
                ..Default::default()
            },
        )?;
        if current_account != self.account_id {
            return Err(Failure::Denied);
        }
        require_source_owner(
            self.domain.db,
            source_id,
            &self.domain.actor,
            self.account_id,
        )?;
        let source = fetch_source(self.domain.db, source_id)?
            .ok_or_else(|| Failure::Unavailable("来源当前不可核实".into()))?;
        match source.state.as_str() {
            STATE_REVOKED => return Err(Failure::Revoked),
            STATE_UNAVAILABLE => return Err(Failure::Unavailable("来源当前不可核实".into())),
            _ => {}
        }
        scope_verdict(scope, query)?;
        let tx = begin(self.domain.db)?;
        self.finish_tx(&tx, result)?;
        tx.commit().map_err(db_err)
    }
}
