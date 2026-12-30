//! Local evidence for one validated read. Keep the public replay value under
//! "ok" unchanged. Prior journal entries can still be read by older callers.
use super::super::access::{hidden, invalid, require_grant, stale, unsupported};
use super::super::store::{registry, sessions};
use super::super::{catalog, NativeKey};
use handoff::api::ApiError;
use rusqlite::{params, Connection};
use serde::Serialize;

#[derive(PartialEq, Serialize)]
pub(in crate::harness) struct Basis {
    pub key: NativeKey,
    pub generation: i64,
    #[serde(skip)]
    pub observed_from: i64,
    session_id: String,
    session_revision: i64,
    scope_id: String,
    grant_id: String,
    grant_revision: i64,
    withdrawals: i64,
}

impl Basis {
    pub(in crate::harness) fn current(
        db: &Connection,
        row: &sessions::SessionRow,
        scope_id: &str,
        now_ms: i64,
        action: &str,
    ) -> Result<Self, ApiError> {
        let env = registry::env(db, &row.harness_id)
            .map_err(|e| invalid(e.to_string()))?
            .ok_or_else(hidden)?;
        let grant = require_grant(db, &env, now_ms)?;
        let key = row.verified_key(&env).ok_or_else(hidden)?;
        let scope = catalog::current_scope(db, &env, &row.chat_id, scope_id)?;
        let facts = catalog::online(&scope)?;
        let caps = catalog::current_catalog(db, &scope)?;
        let observed_from = catalog::fresh(&caps, now_ms)?;
        let safe = match action {
            "subscribe" => facts.subscribe_side_effect_free,
            "inspect" => facts.inspect_side_effect_free,
            _ => false,
        };
        if !safe || !caps.actions.iter().any(|a| a == action) {
            return Err(unsupported("不能证明本次读取无副作用。"));
        }

        // Even when another overlapping grant stays live, a withdrawal must
        // invalidate the old observer. Scope this counter to the full subject.
        let withdrawals = db
            .query_row(
                "SELECT count(*) FROM harness_read_grant
             WHERE source_id=? AND account_id=? AND profile_id=? AND revoked<>0",
                params![key.source_id, key.account_id, key.profile_id],
                |r| r.get(0),
            )
            .map_err(|e| invalid(e.to_string()))?;
        Ok(Self {
            key,
            generation: env.generation,
            observed_from,
            session_id: row.id.clone(),
            session_revision: row.revision,
            scope_id: scope.id,
            grant_id: grant.id,
            grant_revision: grant.revision,
            withdrawals,
        })
    }

    /// Seal only on first validation. An identical replay is read-only.
    pub(in crate::harness) fn verify(
        &self,
        tx: &rusqlite::Transaction<'_>,
        request_id: &str,
        outcome: &str,
        allow_first: bool,
    ) -> Result<(), ApiError> {
        let mut record: serde_json::Value =
            serde_json::from_str(outcome).map_err(|_| invalid("读取登记损坏。"))?;
        let current = serde_json::to_value(self).map_err(|e| invalid(e.to_string()))?;
        match record.get("observationBasis") {
            Some(original) if *original == current => Ok(()),
            None if allow_first && record.get("ok").is_some() => {
                record["observationBasis"] = current;
                super::super::journal::dedup_finish(tx, request_id, &record.to_string())
            }
            _ => Err(stale("原会话、线程、读权或代次已变化，请重新核对。")),
        }
    }
}
