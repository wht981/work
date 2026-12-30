use super::access::{ambiguous, invalid, parse_now, passed};
use super::store::{reads, registry, sessions};
use super::{session::Basis, store, HarnessPort, SubscriptionView, SESSION_BOUND};
use handoff::api::harness::HarnessCapabilitiesChanged;
use handoff::api::ApiError;
use rusqlite::TransactionBehavior;

pub(super) fn stop_session(
    tx: &rusqlite::Transaction<'_>,
    session_id: &str,
) -> Result<(), ApiError> {
    tx.execute(
        "UPDATE harness_subscription SET state='stopped' WHERE session_id=? AND state='active'",
        [session_id],
    )
    .map_err(|e| invalid(e.to_string()))?;
    Ok(())
}

fn usable(handle: &str) -> bool {
    !handle.trim().is_empty()
}

// compose_subscribe_native_session calls this before opening a cursor.
// Direct Harness users must poll before treating a returned wire as live.
fn validate(
    tx: &rusqlite::Transaction<'_>,
    row: &reads::SubscriptionRow,
    now_ms: i64,
) -> Result<bool, ApiError> {
    if !row.handle.as_deref().is_some_and(usable) || passed(now_ms, row.until_ms) {
        return Ok(false);
    }
    let Some(session) =
        sessions::session(tx, &row.session_id).map_err(|e| invalid(e.to_string()))?
    else {
        return Ok(false);
    };
    if session.state != SESSION_BOUND {
        return Ok(false);
    }
    let basis = match Basis::current(tx, &session, &row.scope_id, now_ms, "subscribe") {
        Ok(basis) if basis.generation == row.generation => basis,
        Err(e) if e.code == handoff::api::code::INVALID => return Err(e),
        _ => return Ok(false),
    };
    let Some(log) = reads::read_log(tx, &row.request_id).map_err(|e| invalid(e.to_string()))?
    else {
        return Ok(false);
    };
    if log.action != "SubscribeNativeSession" {
        return Ok(false);
    }
    let Ok(req) =
        serde_json::from_str::<handoff::api::harness::SubscribeNativeSession>(&log.params)
    else {
        return Ok(false);
    };
    let Ok(view) = super::journal::replay_as::<SubscriptionView, _>(&log.outcome, |v| v) else {
        return Ok(false);
    };
    if req.request_id != row.request_id
        || req.session_id != row.session_id
        || req.scope_id != row.scope_id
        || view.subscription_id != row.id
        || view.session_id != row.session_id
        || view.until != row.until
        || parse_now(&row.until)? != row.until_ms
    {
        return Ok(false);
    }
    match basis.verify(tx, &row.request_id, &log.outcome, false) {
        Ok(()) => Ok(true),
        Err(e) if e.code == handoff::api::code::REVISION_MISMATCH => Ok(false),
        Err(e) => Err(e),
    }
}

impl<P, W> crate::Core<P, W> {
    /// Cancel a subscription: local delivery stops immediately and the
    /// observation resource is released exactly once.
    pub fn harness_cancel_subscription(
        &mut self,
        port: &mut dyn HarnessPort,
        subscription_id: &str,
    ) -> Result<bool, ApiError> {
        let handle = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| invalid(e.to_string()))?;
            store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
            let Some(row) =
                reads::subscription(&tx, subscription_id).map_err(|e| invalid(e.to_string()))?
            else {
                return Err(ambiguous("未知订阅句柄。"));
            };
            let handle = if row.state == "active" {
                reads::subscription_set_state_clear_handle(&tx, &row.id, "cancelled")
                    .map_err(|e| invalid(e.to_string()))?;
                row.handle.filter(|h| usable(h))
            } else {
                None
            };
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            handle
        };
        if let Some(handle) = &handle {
            port.unsubscribe(handle);
        }
        Ok(handle.is_some())
    }

    /// Never infer creation-time authority from a later poll, even for legacy rows.
    /// Revalidate a subscription before each delivery: identity,
    /// generation, read grant and deadline. Any failure stops the
    /// subscription without auto-resubscribing. Old-generation or closed
    /// handles report their terminal state.
    pub fn harness_poll_subscription(
        &mut self,
        port: &mut dyn HarnessPort,
        subscription_id: &str,
        now: &str,
    ) -> Result<String, ApiError> {
        let now_ms = parse_now(now)?;
        let release = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| invalid(e.to_string()))?;
            store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
            let Some(row) =
                reads::subscription(&tx, subscription_id).map_err(|e| invalid(e.to_string()))?
            else {
                return Err(ambiguous("未知订阅句柄。"));
            };
            if row.state != "active" {
                return Ok(row.state.clone());
            }
            if validate(&tx, &row, now_ms)? {
                tx.commit().map_err(|e| invalid(e.to_string()))?;
                return Ok("active".into());
            }
            reads::subscription_set_state_clear_handle(&tx, &row.id, "stopped")
                .map_err(|e| invalid(e.to_string()))?;
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            row.handle.filter(|h| usable(h))
        };
        if let Some(handle) = release {
            port.unsubscribe(&handle);
        }
        Ok("stopped".into())
    }

    /// Emit expiry events for accepted catalogs whose deadline passed and
    /// stop subscriptions past their deadline. Returns the number of
    /// events recorded. With a port, the expired subscriptions' external
    /// handles are released exactly once after the stop commits — the same
    /// symmetry cancel, poll and generation advance already have; handles
    /// left pending by an earlier port-less sweep are released on this
    /// pass at most once. Without a port the stop is local only and the
    /// pending handle stays recorded for a later port-equipped sweep.
    pub fn harness_sweep(
        &mut self,
        now: &str,
        port: Option<&mut dyn HarnessPort>,
    ) -> Result<usize, ApiError> {
        let now_ms = parse_now(now)?;
        let has_port = port.is_some();
        let mut released: Vec<String> = Vec::new();
        let count = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| invalid(e.to_string()))?;
            store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
            let mut count = 0;
            for caps in registry::latest_per_scope(&tx, None).map_err(|e| invalid(e.to_string()))? {
                if !passed(now_ms, caps.expires_at_ms) {
                    continue;
                }
                let payload = HarnessCapabilitiesChanged {
                    event_id: store::next_id(&tx, "event", "hevent")
                        .map_err(|e| invalid(e.to_string()))?,
                    harness_id: caps.harness_id.clone(),
                    scope_id: caps.scope_id.clone(),
                    revision: caps.revision,
                    reason: "expired".to_string(),
                };
                let json = serde_json::to_string(&payload).map_err(|e| invalid(e.to_string()))?;
                // Dedup on the stable fields (harness, scope, revision, reason);
                // the eventId differs per emission and must not take part.
                let mut stmt = tx
                    .prepare(
                        "SELECT payload FROM harness_event WHERE kind='HarnessCapabilitiesChanged'",
                    )
                    .map_err(|e| invalid(e.to_string()))?;
                let payloads: Vec<String> = stmt
                    .query_map([], |row| row.get(0))
                    .map_err(|e| invalid(e.to_string()))?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(|e| invalid(e.to_string()))?;
                drop(stmt);
                let already = payloads.iter().any(|old| {
                    serde_json::from_str::<HarnessCapabilitiesChanged>(old)
                        .map(|e| {
                            e.harness_id == payload.harness_id
                                && e.scope_id == payload.scope_id
                                && e.revision == payload.revision
                                && e.reason == payload.reason
                        })
                        .unwrap_or(false)
                });
                if already {
                    continue;
                }
                store::event_insert(
                    &tx,
                    &store::EventRow {
                        event_id: payload.event_id.clone(),
                        revision: caps.revision,
                        kind: "HarnessCapabilitiesChanged".to_string(),
                        payload: json,
                    },
                )
                .map_err(|e| invalid(e.to_string()))?;
                count += 1;
            }
            let mut stmt = tx
                .prepare(
                    "SELECT id,handle FROM harness_subscription WHERE state='active' AND until_ms<=?1",
                )
                .map_err(|e| invalid(e.to_string()))?;
            let expired_subs: Vec<(String, Option<String>)> = stmt
                .query_map([now_ms], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(|e| invalid(e.to_string()))?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| invalid(e.to_string()))?;
            drop(stmt);
            for (id, handle) in expired_subs {
                if has_port {
                    if let Some(handle) = handle {
                        released.push(handle);
                    }
                    reads::subscription_set_state_clear_handle(&tx, &id, "stopped")
                        .map_err(|e| invalid(e.to_string()))?;
                } else {
                    reads::subscription_set_state(&tx, &id, "stopped")
                        .map_err(|e| invalid(e.to_string()))?;
                }
            }
            if has_port {
                for (id, handle) in
                    reads::stopped_subscription_handles(&tx).map_err(|e| invalid(e.to_string()))?
                {
                    reads::subscription_set_state_clear_handle(&tx, &id, "stopped")
                        .map_err(|e| invalid(e.to_string()))?;
                    released.push(handle);
                }
            }
            tx.commit().map_err(|e| invalid(e.to_string()))?;
            count
        };
        if let Some(port) = port {
            for handle in released.into_iter().filter(|h| usable(h)) {
                port.unsubscribe(&handle);
            }
        }
        Ok(count)
    }
}
