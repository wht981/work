use super::access::{ambiguous, hidden, invalid, stale};
use super::read::env_to_public;
use super::store::{grants, reads, registry};
use super::time::parse_rfc3339_millis;
use super::{catalog, store, HarnessPort, ReadGrantInput, ScopeFacts, ScopeSnapshot};
use handoff::api::harness::{Harness, HarnessCapabilitiesChanged};
use handoff::api::ApiError;
use rusqlite::TransactionBehavior;

impl<P, W> crate::Core<P, W> {
    /// Register or re-register a harness. A new (source, account, profile)
    /// key is a new record; re-registration with the same id bumps the
    /// revision only when client/protocol versions change, and requires the
    /// caller's expected revision to match. Re-registration never moves an
    /// old record to a different account or profile.
    pub fn harness_register(
        &mut self,
        harness: &Harness,
        expected_revision: Option<i64>,
    ) -> Result<Harness, ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(format!("存储不可用：{e}")))?;
        store::ensure(&tx).map_err(|e| invalid(format!("存储初始化失败：{e}")))?;
        if ![
            &harness.id,
            &harness.source_id,
            &harness.account_id,
            &harness.profile_id,
            &harness.client_version,
            &harness.protocol_version,
        ]
        .into_iter()
        .all(|id| catalog::reference(id))
        {
            return Err(invalid("环境须使用有效的来源、账户、档案与版本引用。"));
        }
        let existing = registry::env(&tx, &harness.id).map_err(|e| invalid(e.to_string()))?;
        let row = match (existing, expected_revision) {
            (Some(old), expected) => {
                if let Some(exp) = expected {
                    if exp != old.revision {
                        return Err(stale(format!(
                            "预期修订 {exp} 与当前修订 {} 不一致。",
                            old.revision
                        )));
                    }
                }
                if old.source_id != harness.source_id
                    || old.account_id != harness.account_id
                    || old.profile_id != harness.profile_id
                {
                    return Err(ambiguous("换账号或档案必须另行登记，不能把旧记录改属。"));
                }
                let upgraded = old.client_version != harness.client_version
                    || old.protocol_version != harness.protocol_version;
                if upgraded {
                    // No adapter here. Stop delivery now and let the next
                    // port-equipped sweep release the retained handles.
                    invalidate_generation(&tx, &old.id, old.generation, None)?;
                }
                let changed = upgraded || old.display_name != harness.display_name;
                let row = registry::EnvRow {
                    generation: old.generation + i64::from(upgraded),
                    revision: old.revision + i64::from(changed),
                    display_name: harness.display_name.clone(),
                    client_version: harness.client_version.clone(),
                    protocol_version: harness.protocol_version.clone(),
                    ..old
                };
                tx.execute(
                    "UPDATE harness_env SET revision=?, display_name=?, client_version=?, protocol_version=?, generation=? WHERE id=?",
                    rusqlite::params![
                        row.revision,
                        row.display_name,
                        row.client_version,
                        row.protocol_version,
                        row.generation,
                        row.id
                    ],
                )
                .map_err(|e| invalid(e.to_string()))?;
                row
            }
            (None, _) => {
                let row = registry::EnvRow {
                    id: harness.id.clone(),
                    revision: 1,
                    display_name: harness.display_name.clone(),
                    source_id: harness.source_id.clone(),
                    account_id: harness.account_id.clone(),
                    profile_id: harness.profile_id.clone(),
                    client_version: harness.client_version.clone(),
                    protocol_version: harness.protocol_version.clone(),
                    generation: 1,
                };
                registry::env_insert(&tx, &row).map_err(|e| invalid(e.to_string()))?;
                row
            }
        };
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(env_to_public(&row))
    }

    /// Register a read grant (minimal 09 seam; #70 replaces the issuer).
    pub fn harness_register_read_grant(&mut self, grant: &ReadGrantInput) -> Result<(), ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        if ![
            &grant.id,
            &grant.source_id,
            &grant.account_id,
            &grant.profile_id,
        ]
        .into_iter()
        .all(|id| catalog::reference(id))
        {
            return Err(invalid("读权须使用有效的主体与登记引用。"));
        }
        let expires_at_ms = parse_rfc3339_millis(&grant.expires_at)
            .ok_or_else(|| invalid("读权有效期必须是合法 RFC3339 时间戳。"))?;
        grants::grant_insert(
            &tx,
            &grants::GrantRow {
                id: grant.id.clone(),
                source_id: grant.source_id.clone(),
                account_id: grant.account_id.clone(),
                profile_id: grant.profile_id.clone(),
                expires_at: grant.expires_at.clone(),
                expires_at_ms,
                revoked: false,
                revision: 1,
            },
        )
        .map_err(|e| invalid(e.to_string()))?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(())
    }

    /// Withdraw a read grant. Later external reads make zero port calls.
    pub fn harness_revoke_read_grant(&mut self, grant_id: &str) -> Result<(), ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        grants::grant_revoke(&tx, grant_id).map_err(|e| invalid(e.to_string()))?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(())
    }

    /// Withdraw all read grants for one `(source, account, profile)` subject
    /// across both mirrored read-grant tables in one transaction.
    pub fn harness_revoke_read_grants_for_subject(
        &mut self,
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
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let n = grants::grant_revoke_subject(&tx, source_id, account_id, profile_id)
            .map_err(|e| invalid(e.to_string()))?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(n)
    }

    /// Freeze one trusted selection snapshot. Every selection, change of
    /// target or window reopen takes a new sequence number.
    pub fn harness_select_scope(
        &mut self,
        chat_id: &str,
        harness_id: &str,
        location_id: Option<String>,
        facts: ScopeFacts,
    ) -> Result<ScopeSnapshot, ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let env = registry::env(&tx, harness_id).map_err(|e| invalid(e.to_string()))?;
        let Some(env) = env else {
            return Err(hidden());
        };
        let selection = registry::scope_latest(&tx, chat_id)
            .map_err(|e| invalid(e.to_string()))?
            .map(|s| s.selection + 1)
            .unwrap_or(1);
        let row = registry::ScopeRow {
            id: store::next_id(&tx, "scope", "hscope").map_err(|e| invalid(e.to_string()))?,
            chat_id: chat_id.to_string(),
            harness_id: harness_id.to_string(),
            selection,
            generation: env.generation,
            location_id,
            facts: serde_json::to_string(&facts).map_err(|e| invalid(e.to_string()))?,
        };
        registry::scope_insert(&tx, &row).map_err(|e| invalid(e.to_string()))?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(ScopeSnapshot {
            scope_id: row.id,
            chat_id: row.chat_id,
            harness_id: row.harness_id,
            selection: row.selection,
            generation: row.generation,
            location_id: row.location_id,
        })
    }

    /// A connection or native instance generation ended. Old-generation
    /// capability snapshots, routes and subscription handles stop being
    /// usable as a basis for anything; active subscriptions stop without
    /// auto-resubscribing.
    pub fn harness_advance_generation(
        &mut self,
        harness_id: &str,
        port: Option<&mut dyn HarnessPort>,
        _now: &str,
    ) -> Result<i64, ApiError> {
        let mut released: Vec<String> = Vec::new();
        let generation = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| invalid(e.to_string()))?;
            store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
            let Some(env) = registry::env(&tx, harness_id).map_err(|e| invalid(e.to_string()))?
            else {
                return Err(hidden());
            };
            let generation = env.generation + 1;
            tx.execute(
                "UPDATE harness_env SET generation=? WHERE id=?",
                rusqlite::params![generation, harness_id],
            )
            .map_err(|e| invalid(e.to_string()))?;
            invalidate_generation(&tx, harness_id, env.generation, Some(&mut released))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            generation
        };
        if let Some(port) = port {
            for handle in released {
                port.unsubscribe(&handle);
            }
        }
        Ok(generation)
    }
}

fn invalidate_generation(
    tx: &rusqlite::Transaction<'_>,
    harness_id: &str,
    generation: i64,
    mut released: Option<&mut Vec<String>>,
) -> Result<(), ApiError> {
    for sub in
        reads::subscriptions_of_harness(tx, harness_id).map_err(|e| invalid(e.to_string()))?
    {
        if let Some(handles) = &mut released {
            reads::subscription_set_state_clear_handle(tx, &sub.id, "stopped")
                .map_err(|e| invalid(e.to_string()))?;
            if let Some(handle) = sub.handle {
                handles.push(handle);
            }
        } else {
            reads::subscription_set_state(tx, &sub.id, "stopped")
                .map_err(|e| invalid(e.to_string()))?;
        }
    }
    for caps in
        registry::latest_per_scope(tx, Some(harness_id)).map_err(|e| invalid(e.to_string()))?
    {
        if caps.generation != generation {
            continue;
        }
        let payload = HarnessCapabilitiesChanged {
            event_id: store::next_id(tx, "event", "hevent").map_err(|e| invalid(e.to_string()))?,
            harness_id: harness_id.to_string(),
            scope_id: caps.scope_id.clone(),
            revision: caps.revision,
            reason: "generation".to_string(),
        };
        store::event_insert(
            tx,
            &store::EventRow {
                event_id: payload.event_id.clone(),
                revision: caps.revision,
                kind: "HarnessCapabilitiesChanged".to_string(),
                payload: serde_json::to_string(&payload).map_err(|e| invalid(e.to_string()))?,
            },
        )
        .map_err(|e| invalid(e.to_string()))?;
    }
    Ok(())
}
