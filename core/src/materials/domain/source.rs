//! 来源撤回和可信状态变化必须同步清理不可见的外读结果。
use super::access::{require_source_owner, AccessTarget};
use super::catalog::fetch_source;
use super::events::emit_event;
use super::requests::{
    decode_result, encode_result, frozen_value, load_request, peek_request_actor,
    request_identity_check,
};
use super::{begin, check_id, check_revision, db_err};
use crate::materials::{
    conflict, invalid, stale, store, Failure, MaterialsDomain, PortResult, RevokeOutcome,
    STATE_AVAILABLE, STATE_REVOKED, STATE_SELECTED, STATE_UNAVAILABLE,
};
use handoff::api::files::{RevokeSource, Source};
use rusqlite::params;
use serde_json::json;

impl MaterialsDomain<'_> {
    pub fn revoke_source(&self, req: &RevokeSource) -> PortResult<RevokeOutcome> {
        let request_id = check_id(&req.request_id, "requestId")?;
        let source_id = check_id(&req.source_id, "sourceId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        let frozen = frozen_value(req)?;
        let account_id = self.authorize(
            "RevokeSource",
            "write",
            AccessTarget {
                source_id: Some(&source_id),
                object_id: Some(&source_id),
                ..Default::default()
            },
        )?;
        if let Some(actor) = peek_request_actor(self.db, &request_id)? {
            if actor != self.actor {
                return conflict(format!("requestId {request_id} 属于其他主体"));
            }
        }
        let tx = begin(self.db)?;
        request_identity_check(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "RevokeSource",
            &frozen,
        )?;
        let source =
            fetch_source(&tx, &source_id)?.ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        require_source_owner(&tx, &source.id, &self.actor, &account_id)?;
        if let Some(json) = load_request(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "RevokeSource",
            &frozen,
        )? {
            return decode_result(&json);
        }
        if source.state == STATE_REVOKED {
            return Err(Failure::Revoked);
        }
        if source.revision != req.expected_revision {
            return stale("来源修订已变化");
        }
        let mut stmt = tx
            .prepare("SELECT id FROM files_references WHERE source_id=?1 AND state=?2 ORDER BY id")
            .map_err(db_err)?;
        let affected: Vec<String> = stmt
            .query_map(params![source.id, STATE_SELECTED], |r| r.get(0))
            .map_err(db_err)?
            .collect::<std::result::Result<_, _>>()
            .map_err(db_err)?;
        drop(stmt);
        let cleared_versions = tx
            .execute(
                "UPDATE files_versions SET content=NULL
                 WHERE content IS NOT NULL AND material_id IN
                   (SELECT id FROM files_materials WHERE source_id=?1)",
                [&source.id],
            )
            .map_err(db_err)?;
        // B2：清除该来源的 F3 派生台账结果（正文、位置、Git 路径等），
        // 撤权后不可从旧缓存恢复；清理失败保持事务回滚并隔离待处理说明。
        let cleared_lookups = tx
            .execute(
                "UPDATE files_lookups SET result=NULL
                 WHERE (source_id=?1 OR source_id='') AND result IS NOT NULL",
                [&source.id],
            )
            .map_err(db_err)?;
        let mut stmt = tx
            .prepare(
                "SELECT request_key FROM files_lookups
                 WHERE (source_id=?1 OR source_id='') AND result IS NOT NULL ORDER BY request_key",
            )
            .map_err(db_err)?;
        let pending_cleanup: Vec<String> = stmt
            .query_map([&source.id], |r| r.get(0))
            .map_err(db_err)?
            .collect::<std::result::Result<_, _>>()
            .map_err(db_err)?;
        drop(stmt);
        // 交付前已登记，撤权可能先于回执入库。保留当时的风险说明，
        // 不把在途或中断当成未交付，也不对外部副本作删除承诺。
        let mut stmt = tx
            .prepare(
                "SELECT d.id,d.destination_id,d.state FROM files_disclosures d
                 JOIN files_references r ON d.reference_id=r.id
                 WHERE r.source_id=?1 AND d.state IN ('delivered','unknown','pending')
                 ORDER BY d.id",
            )
            .map_err(db_err)?;
        let retained: Vec<String> = stmt
            .query_map([&source.id], |r| {
                let id: String = r.get(0)?;
                let destination: String = r.get(1)?;
                let state: String = r.get(2)?;
                Ok(if state == "delivered" {
                    format!("{id}:{destination}")
                } else {
                    format!("{id}:{destination}（回执未知，可能留存）")
                })
            })
            .map_err(db_err)?
            .collect::<std::result::Result<_, _>>()
            .map_err(db_err)?;
        drop(stmt);
        let revision = source.revision + 1;
        let now = store::rfc3339(store::now_epoch());
        tx.execute(
            "UPDATE files_sources SET state=?1,revision=?2,checked_at=?3 WHERE id=?4",
            params![STATE_REVOKED, revision, now, source.id],
        )
        .map_err(db_err)?;
        emit_event(
            &tx,
            "SourceChanged",
            &source.id,
            revision,
            json!({
                "sourceId": source.id,
                "revision": revision,
                "state": STATE_REVOKED,
                "at": now,
            }),
        )?;
        let outcome = RevokeOutcome {
            source: Source {
                revision,
                state: STATE_REVOKED.to_string(),
                checked_at: now,
                ..source
            },
            affected_references: affected,
            cache_cleared: cleared_versions + cleared_lookups,
            retained,
            pending_cleanup,
        };
        tx.execute(
            "INSERT INTO files_requests(request_id,actor,account_id,action,frozen,result)
             VALUES(?1,?2,?3,'RevokeSource',?4,?5)",
            params![
                request_id,
                self.actor,
                account_id,
                frozen.to_string(),
                encode_result(&Ok(outcome.clone()))
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(outcome)
    }

    // ---- 可信来源状态观测 --------------------------------------------

    pub fn observe_source_state(
        &self,
        source_id: &str,
        expected_revision: i64,
        state: &str,
    ) -> PortResult<Source> {
        let source_id = check_id(source_id, "sourceId")?;
        check_revision(expected_revision, "expectedRevision")?;
        if !matches!(state, STATE_AVAILABLE | STATE_UNAVAILABLE) {
            return invalid("来源可信观测只接受 available 或 unavailable");
        }
        let account_id = self.authorize(
            "ObserveSourceState",
            "write",
            AccessTarget {
                source_id: Some(&source_id),
                object_id: Some(&source_id),
                ..Default::default()
            },
        )?;
        let tx = begin(self.db)?;
        let source =
            fetch_source(&tx, &source_id)?.ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        require_source_owner(&tx, &source.id, &self.actor, &account_id)?;
        if source.state == STATE_REVOKED {
            return Err(Failure::Revoked);
        }
        if source.revision != expected_revision {
            return stale("来源修订已变化");
        }
        if source.state == state {
            return Ok(source);
        }
        let revision = source.revision + 1;
        let now = store::rfc3339(store::now_epoch());
        tx.execute(
            "UPDATE files_sources SET state=?1,revision=?2,checked_at=?3 WHERE id=?4",
            params![state, revision, now, source.id],
        )
        .map_err(db_err)?;
        if state == STATE_UNAVAILABLE {
            // 暂时不可核实时不保留来源派生 F3 结果，恢复 available 后旧键也不回放旧正文/位置。
            tx.execute(
                "UPDATE files_lookups SET result=NULL
                 WHERE (source_id=?1 OR source_id='') AND result IS NOT NULL",
                [&source.id],
            )
            .map_err(db_err)?;
        }
        emit_event(
            &tx,
            "SourceChanged",
            &source.id,
            revision,
            json!({
                "sourceId": source.id,
                "revision": revision,
                "state": state,
                "at": now,
            }),
        )?;
        tx.commit().map_err(db_err)?;
        Ok(Source {
            revision,
            state: state.to_string(),
            checked_at: now,
            ..source
        })
    }
}
