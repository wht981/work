//! Narrow port adapters connecting the eight domain modules on one `Core`
//! SQLite connection. Adapters hold shared `&Connection` / `&Core` borrows and
//! bind the current trusted `SessionPrincipal`; none opens a second file or a
//! second connection, and none trusts caller-reported `actor` strings.

use std::cell::RefCell;

use handoff::api::ApiError;
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::Value;

use crate::chat::{
    self, ChatExecutionPort, ChatHarnessPort, DispatchResult, FrozenSend, GrantKey, GrantState,
    IncomingReceipt, MaterialInfo, MaterialState, ReceiptKind, RouteSnapshot,
};
use crate::coordination::ActorContext;
use crate::delivery::DeliveryApi;
use crate::dispatch::{DispatchCaller, ExecutionPort, ReconcilePort};
use crate::events::{
    AccessGrant, LinkFact, LinkReadRequest, PairRead, ProjectionReadRequest, Reader, RowFact,
    RowsRead, SnapshotReadPort, SourceReadRequest, ViewAccessPort,
};
use crate::materials::{
    AccessPort, AccessRequest, AccessVerdict, ScopeAccessPort, ScopeQuery, ScopeVerdict,
};
use crate::project::{
    AcceptanceFact, AcceptanceQuery, DecisionFact, DeliveryEvidencePort, DeliveryFact,
    DeliveryQuery, EndpointAccessPort, PortOutcome, ReturnFact, ReturnQuery, TargetCatalogPort,
    TargetFact,
};
use handoff::api::execution::{ReconcileRun, SubmitRun};

use super::SessionPrincipal;

pub(crate) fn now_ms_of(secs: i64) -> i64 {
    secs.saturating_mul(1000)
}

/// Effective external read grant from the mirrored canonical table:
/// prefers a live unrevoked/unexpired row; otherwise latest row. Returns
/// `(revoked, expires_at_ms, revision)`.
pub(crate) fn effective_read_grant(
    db: &Connection,
    source: Option<&str>,
    account: &str,
    profile: &str,
    now_ms: i64,
) -> Option<(bool, i64, i64)> {
    if !crate::ledger::table_exists(db, "dispatch_read_grant") {
        return None;
    }
    match source {
        Some(src) => db
            .query_row(
                "SELECT revoked, expires_at_ms, revision FROM dispatch_read_grant
                 WHERE source_id=?1 AND account_id=?2 AND profile_id=?3
                 ORDER BY (revoked=0 AND expires_at_ms>?4) DESC, expires_at_ms DESC, rowid DESC LIMIT 1",
                params![src, account, profile, now_ms],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .ok()
            .flatten(),
        None => db
            .query_row(
                "SELECT revoked, expires_at_ms, revision FROM dispatch_read_grant
                 WHERE account_id=?1 AND profile_id=?2
                 ORDER BY (revoked=0 AND expires_at_ms>?3) DESC, expires_at_ms DESC, rowid DESC LIMIT 1",
                params![account, profile, now_ms],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .ok()
            .flatten(),
    }
}

pub(crate) fn caller_for_session(session: &SessionPrincipal, source_id: &str) -> DispatchCaller {
    DispatchCaller {
        source_id: source_id.to_string(),
        actor_id: session.actor_id.clone(),
        account_id: session.account_id.clone(),
        profile_id: session.profile_id.clone(),
        permissions: session.permissions.iter().cloned().collect(),
        manager: session.manager,
    }
}

// ---------------------------------------------------------------------------
// ChatHarnessPort.
// ---------------------------------------------------------------------------

pub struct ChatHarnessAdapter<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
    pub(crate) now: i64,
}

impl ChatHarnessAdapter<'_> {
    fn best_binding(
        &self,
        db: &Connection,
        key: &GrantKey,
        require_fresh: bool,
    ) -> Option<(String, String)> {
        let model_key = key.model_id.clone().unwrap_or_default();
        let now_ms = now_ms_of(self.now);
        let extra = if require_fresh {
            "AND g.revoked=0 AND g.spent_by IS NULL AND g.expires_at_ms>?4"
        } else {
            ""
        };
        let sql = format!(
            "SELECT b.grant_id, b.scope_id FROM compose_grant_binding b
             JOIN dispatch_grant g ON g.id=b.grant_id
             WHERE b.harness_id=?1 AND b.model_id=?2 AND b.generation=?3 {extra}
             ORDER BY (g.spent_by IS NULL AND g.revoked=0 AND g.expires_at_ms>?4) DESC, b.rowid ASC
             LIMIT 1"
        );
        if require_fresh {
            db.query_row(
                &sql,
                params![key.harness_id, model_key, key.generation, now_ms],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .ok()
            .flatten()
        } else {
            db.query_row(
                &sql,
                params![key.harness_id, model_key, key.generation, now_ms],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .ok()
            .flatten()
        }
    }
}

impl ChatHarnessPort for ChatHarnessAdapter<'_> {
    fn route(&self, route_id: &str) -> Option<RouteSnapshot> {
        if !crate::ledger::table_exists(self.db, "harness_route") {
            return None;
        }
        let row: Option<(RouteSnapshot, i64, String)> = self
            .db
            .query_row(
                "SELECT r.id, r.chat_id, r.harness_id, e.source_id, e.account_id, e.profile_id,
                        r.model_id, r.generation, e.generation, r.scope_id
                 FROM harness_route r JOIN harness_env e ON e.id=r.harness_id
                 WHERE r.id=?1",
                [route_id],
                |r| {
                    Ok((
                        RouteSnapshot {
                            route_id: r.get(0)?,
                            chat_id: r.get(1)?,
                            harness_id: r.get(2)?,
                            source_id: r.get(3)?,
                            account_id: r.get(4)?,
                            profile_id: r.get(5)?,
                            model_id: r.get(6)?,
                            generation: r.get(7)?,
                            locations: Vec::new(),
                        },
                        r.get::<_, i64>(8)?,
                        r.get::<_, String>(9)?,
                    ))
                },
            )
            .optional()
            .ok()
            .flatten();
        let (mut snap, env_gen, scope_id) = row?;
        if snap.generation != env_gen {
            return None;
        }
        if let Ok(loc) = self.db.query_row(
            "SELECT location_id FROM harness_scope WHERE id=?1",
            [&scope_id],
            |r| r.get::<_, Option<String>>(0),
        ) {
            if let Some(loc) = loc.filter(|l| !l.trim().is_empty()) {
                snap.locations.push(loc);
            }
        }
        Some(snap)
    }

    fn grant(&self, key: &GrantKey) -> Option<GrantState> {
        if !self.session.has("execute") {
            return None;
        }
        let (grant_id, _) = self.best_binding(self.db, key, false)?;
        let (revoked, expires_ms, spent): (bool, i64, Option<String>) = self
            .db
            .query_row(
                "SELECT revoked, expires_at_ms, spent_by FROM dispatch_grant WHERE id=?1",
                [grant_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .ok()
            .flatten()?;
        if revoked {
            Some(GrantState::Revoked)
        } else if spent.is_some() {
            Some(GrantState::Spent)
        } else if now_ms_of(self.now) >= expires_ms {
            Some(GrantState::Expired)
        } else {
            Some(GrantState::Fresh)
        }
    }

    fn spend_grant(&self, tx: &Transaction<'_>, key: &GrantKey) -> bool {
        if !self.session.has("execute") {
            return false;
        }
        let Some((grant_id, scope_id)) = self.best_binding(tx, key, true) else {
            return false;
        };
        tx.execute(
            "INSERT INTO compose_key_reservation(harness_id, model_id, generation, grant_id, scope_id)
             VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(harness_id, model_id, generation) DO UPDATE SET
                grant_id=excluded.grant_id, scope_id=excluded.scope_id",
            params![
                key.harness_id,
                key.model_id.clone().unwrap_or_default(),
                key.generation,
                grant_id,
                scope_id
            ],
        )
        .is_ok()
    }

    fn now(&self) -> i64 {
        self.now
    }

    fn online(&self) -> bool {
        self.session.online
    }

    fn read_live(&self, key: &GrantKey) -> bool {
        if !self.session.has("external_read") || !self.session.online {
            return false;
        }
        let env_info: Option<(i64, String)> = self
            .db
            .query_row(
                "SELECT generation, source_id FROM harness_env WHERE id=?1",
                [&key.harness_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        let Some((env_gen, env_source)) = env_info else {
            return false;
        };
        if env_gen != key.generation {
            return false;
        }
        match effective_read_grant(
            self.db,
            Some(&env_source),
            &self.session.account_id,
            &self.session.profile_id,
            now_ms_of(self.now),
        ) {
            Some((revoked, expires_ms, _)) => !revoked && expires_ms > now_ms_of(self.now),
            None => false,
        }
    }

    fn material(&self, material_id: &str) -> Option<MaterialInfo> {
        if !crate::ledger::table_exists(self.db, "files_materials") {
            return None;
        }
        self.db
            .query_row(
                "SELECT s.state, m.version_id FROM files_materials m
                 JOIN files_sources s ON s.id=m.source_id WHERE m.id=?1",
                [material_id],
                |r| {
                    let state: String = r.get(0)?;
                    Ok(MaterialInfo {
                        state: match state.as_str() {
                            "available" => MaterialState::Available,
                            "revoked" => MaterialState::Withdrawn,
                            _ => MaterialState::Missing,
                        },
                        current_version_id: r.get(1)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }

    fn material_version(&self, material_id: &str, version_id: &str) -> MaterialState {
        if !crate::ledger::table_exists(self.db, "files_versions") {
            return MaterialState::Missing;
        }
        self.db
            .query_row(
                "SELECT s.state FROM files_versions v
                 JOIN files_materials m ON m.id=v.material_id
                 JOIN files_sources s ON s.id=m.source_id
                 WHERE v.material_id=?1 AND v.id=?2",
                params![material_id, version_id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .map(|s| match s.as_str() {
                "available" => MaterialState::Available,
                "revoked" => MaterialState::Withdrawn,
                _ => MaterialState::Missing,
            })
            .unwrap_or(MaterialState::Missing)
    }
}

// ---------------------------------------------------------------------------
// ChatExecutionPort (calls dispatch on &Core, single spend, links chat attempt).
// ---------------------------------------------------------------------------

pub struct ChatExecAdapter<'a, P, W> {
    pub(crate) core: &'a crate::Core<P, W>,
    pub(crate) session: &'a SessionPrincipal,
    pub(crate) now: i64,
    pub(crate) exec_port: RefCell<Option<&'a mut dyn ExecutionPort>>,
    pub(crate) reconcile_port: RefCell<Option<&'a mut dyn ReconcilePort>>,
}

impl<P, W> ChatExecutionPort for ChatExecAdapter<'_, P, W> {
    fn submit(&mut self, frozen: &FrozenSend) -> DispatchResult {
        let dispatch_req_id = format!("{}:submit", frozen.request_id);
        let mut guard = self.exec_port.borrow_mut();
        let Some(port) = guard.as_deref_mut() else {
            return DispatchResult::NotSent;
        };
        if !self.session.has("execute") {
            return DispatchResult::NotSent;
        }
        let model_key = frozen.model_id.clone().unwrap_or_default();
        let row: Option<(String, i64)> = self
            .core
            .db
            .query_row(
                "SELECT r.scope_id, s.revision
                 FROM compose_key_reservation r
                 JOIN dispatch_scope s ON s.id=r.scope_id
                 WHERE r.harness_id=?1 AND r.model_id=?2 AND r.generation=?3
                   AND s.account_id=?4 AND s.profile_id=?5",
                params![
                    frozen.harness_id,
                    model_key,
                    frozen.generation,
                    self.session.account_id,
                    self.session.profile_id
                ],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        let Some((scope_id, scope_rev)) = row else {
            return DispatchResult::NotSent;
        };
        let caller = caller_for_session(self.session, &frozen.source_id);
        let req = SubmitRun {
            request_id: dispatch_req_id.clone(),
            expected_revision: scope_rev,
            scope_id,
        };
        let meta = crate::dispatch::ChatRunLinkMeta {
            chat_request_id: &frozen.request_id,
            chat_id: &frozen.chat_id,
            message_id: &frozen.message_id,
            harness_id: &frozen.harness_id,
        };
        let outcome = self.core.execution_submit_run_for_chat(
            &caller,
            &chat::iso8601(self.now),
            &req,
            port,
            &meta,
        );
        match outcome {
            Ok(view) => {
                if view.run.state == crate::dispatch::RUN_NOT_SENT {
                    DispatchResult::NotSent
                } else {
                    DispatchResult::Sent
                }
            }
            Err(_) => {
                let exists: bool = self
                    .core
                    .db
                    .prepare("SELECT 1 FROM dispatch_run WHERE request_id=?1")
                    .and_then(|mut s| s.exists([dispatch_req_id]))
                    .unwrap_or(false);
                if exists {
                    DispatchResult::Sent
                } else {
                    DispatchResult::NotSent
                }
            }
        }
    }

    fn reconcile(&mut self, frozen: &FrozenSend, query_id: &str) -> Option<IncomingReceipt> {
        if !self.session.has("external_read") || !self.session.has("read") {
            return None;
        }
        let run_id: String = self
            .core
            .db
            .query_row(
                "SELECT run_id FROM compose_attempt_link WHERE chat_request_id=?1",
                [&frozen.request_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()?;
        let run_rev: i64 = self
            .core
            .db
            .query_row(
                "SELECT revision FROM dispatch_run WHERE id=?1",
                [&run_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()?;
        let rec_req = ReconcileRun {
            request_id: format!("{}:reconcile:{}", frozen.request_id, query_id),
            expected_revision: run_rev,
            run_id: run_id.clone(),
        };
        let caller = caller_for_session(self.session, &frozen.source_id);
        let now_iso = chat::iso8601(self.now);
        {
            let mut guard = self.reconcile_port.borrow_mut();
            let port = guard.as_deref_mut()?;
            self.core
                .execution_reconcile_run(&caller, &now_iso, &rec_req, port)
                .ok()?;
        }
        let receipts = self.core.execution_receipts(&run_id).ok()?;
        let latest = receipts.into_iter().max_by_key(|r| r.run_revision)?;
        let kind = match latest.kind.as_str() {
            "accepted" | "progress" => ReceiptKind::Ack,
            "succeeded" => ReceiptKind::Succeeded,
            "failed" => ReceiptKind::Failed,
            "interrupted" => ReceiptKind::Interrupted,
            _ => return None,
        };
        Some(IncomingReceipt {
            request_id: frozen.request_id.clone(),
            chat_id: frozen.chat_id.clone(),
            message_id: frozen.message_id.clone(),
            route_id: frozen.route_id.clone(),
            selection: frozen.selection,
            generation: frozen.generation,
            thread: frozen.thread.clone(),
            revision: latest.run_revision.max(1),
            kind,
            harness_id: frozen.harness_id.clone(),
            source_id: frozen.source_id.clone(),
            account_id: frozen.account_id.clone(),
            profile_id: frozen.profile_id.clone(),
            evidence_id: latest.evidence_id,
        })
    }
}

// ---------------------------------------------------------------------------
// Project ports: EndpointAccessPort, TargetCatalogPort, DeliveryEvidencePort.
// ---------------------------------------------------------------------------

pub struct ProjectAccessAdapter<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
}

impl ProjectAccessAdapter<'_> {
    fn bot_visible(&self, id: &str) -> Option<(bool, bool)> {
        self.db
            .query_row(
                "SELECT state FROM coordination_bot WHERE id=?1",
                [id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .map(|state| match state.as_str() {
                "deleted" => (false, false),
                "enabled" => (self.session.has("read"), self.session.has("write")),
                _ => (self.session.has("read"), false),
            })
    }
}

impl EndpointAccessPort for ProjectAccessAdapter<'_> {
    fn visible(&self, kind: &str, id: &str) -> bool {
        if !self.session.has("read") {
            return false;
        }
        match kind {
            "Chat" => self
                .db
                .query_row(
                    "SELECT 1 FROM chat_chats c WHERE c.id=?1 AND NOT EXISTS (SELECT 1 FROM chat_tombstones t WHERE t.id=c.id)",
                    [id],
                    |_| Ok(()),
                )
                .optional()
                .ok()
                .flatten()
                .is_some(),
            "Bot" => self.bot_visible(id).is_some_and(|(v, _)| v),
            "User" => self.session.actor_id == id || id == self.session.user_id,
            _ => false,
        }
    }

    fn writable(&self, kind: &str, id: &str) -> bool {
        if !self.visible(kind, id) || !self.session.has("write") {
            return false;
        }
        match kind {
            "Chat" => self
                .db
                .query_row("SELECT state FROM chat_chats WHERE id=?1", [id], |r| {
                    r.get::<_, String>(0)
                })
                .optional()
                .ok()
                .flatten()
                .is_some_and(|s| s == "active"),
            "Bot" => self.bot_visible(id).is_some_and(|(_, w)| w),
            "User" => self.session.actor_id == id || id == self.session.user_id,
            _ => false,
        }
    }
}

pub struct TargetCatalogAdapter<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
}

impl TargetCatalogPort for TargetCatalogAdapter<'_> {
    fn target(&self, kind: &str, id: &str) -> Option<TargetFact> {
        if !self.session.has("read") {
            return None;
        }
        match kind {
            "Source" => self
                .db
                .query_row(
                    "SELECT revision, state FROM files_sources WHERE id=?1",
                    [id],
                    |r| {
                        Ok(TargetFact {
                            revision: r.get(0)?,
                            state: r.get(1)?,
                        })
                    },
                )
                .optional()
                .ok()
                .flatten(),
            "Chat" => {
                let tombstoned: bool = self
                    .db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM chat_tombstones WHERE id=?1)",
                        [id],
                        |r| r.get(0),
                    )
                    .unwrap_or(true);
                if tombstoned {
                    return None;
                }
                self.db
                    .query_row(
                        "SELECT revision, state FROM chat_chats WHERE id=?1",
                        [id],
                        |r| {
                            Ok(TargetFact {
                                revision: r.get(0)?,
                                state: r.get(1)?,
                            })
                        },
                    )
                    .optional()
                    .ok()
                    .flatten()
            }
            _ => None,
        }
    }
}

pub struct DeliveryEvidenceAdapter<'a> {
    pub(crate) api: &'a DeliveryApi,
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
}

impl<'a> DeliveryEvidenceAdapter<'a> {
    pub fn for_core<P, W>(
        core: &'a crate::Core<P, W>,
        api: &'a DeliveryApi,
        session: &'a SessionPrincipal,
    ) -> Self {
        Self {
            api,
            db: &core.db,
            session,
        }
    }
}

impl DeliveryEvidencePort for DeliveryEvidenceAdapter<'_> {
    fn check_delivery(&self, query: &DeliveryQuery) -> PortOutcome<DeliveryFact> {
        if !self.session.has("read") || !self.session.has("write") {
            return PortOutcome::Rejected("会话读写权限已撤回".to_string());
        }
        match self.api.evidence_delivery(self.db, &query.delivery_id) {
            Err(_) => PortOutcome::Unavailable,
            Ok(None) => PortOutcome::Rejected("交付不存在".to_string()),
            Ok(Some(row)) => {
                if row.superseded {
                    return PortOutcome::Rejected("交付已被替代".to_string());
                }
                if row.revision != query.delivery_revision {
                    return PortOutcome::Rejected("交付修订不匹配".to_string());
                }
                if row.version != query.version {
                    return PortOutcome::Rejected("交付版本不匹配".to_string());
                }
                if !row.task_ids.iter().any(|t| t == &query.task_id) {
                    return PortOutcome::Rejected("交付不含该任务".to_string());
                }
                PortOutcome::Verified(DeliveryFact {
                    revision: row.revision,
                    version: row.version,
                    task_ids: row.task_ids,
                    criteria: row.criteria,
                })
            }
        }
    }

    fn check_acceptance(&self, query: &AcceptanceQuery) -> PortOutcome<AcceptanceFact> {
        if !self.session.has("read") || !self.session.has("write") {
            return PortOutcome::Rejected("会话读写权限已撤回".to_string());
        }
        let delivery = match self.api.evidence_delivery(self.db, &query.delivery_id) {
            Err(_) => return PortOutcome::Unavailable,
            Ok(None) => return PortOutcome::Rejected("交付不存在".to_string()),
            Ok(Some(row)) => row,
        };
        if delivery.superseded
            || delivery.version != query.version
            || !delivery.task_ids.iter().any(|t| t == &query.task_id)
        {
            return PortOutcome::Rejected("交付版本/任务不匹配或已被替代".to_string());
        }
        let mut criteria: Vec<String> = Vec::new();
        for c in [query.criteria.clone(), delivery.criteria.clone()] {
            if !c.trim().is_empty() && !criteria.contains(&c) {
                criteria.push(c);
            }
        }
        let mut decisions = Vec::new();
        for crit in criteria {
            match self
                .api
                .evidence_points_for_criterion(self.db, &query.delivery_id, &crit)
            {
                Err(_) => return PortOutcome::Unavailable,
                Ok((total, rows)) => {
                    if total == 0 {
                        return PortOutcome::Rejected(format!("标准 {crit} 无判断点"));
                    }
                    if rows.len() as i64 != total {
                        return PortOutcome::Rejected(format!("标准 {crit} 存在未判断的点"));
                    }
                    for row in rows {
                        let accepted = row.is_current
                            && !row.superseded_decision
                            && row.point_state == "accepted"
                            && row.action == "accept";
                        decisions.push(DecisionFact {
                            point_id: row.point_id,
                            point_revision: row.point_revision,
                            decision_id: row.decision_id,
                            decision_revision: row.decision_revision,
                            criterion: row.criterion,
                            accepted,
                        });
                    }
                }
            }
        }
        PortOutcome::Verified(AcceptanceFact {
            delivery_revision: delivery.revision,
            decisions,
        })
    }

    fn check_return(&self, query: &ReturnQuery) -> PortOutcome<ReturnFact> {
        if !self.session.has("read") || !self.session.has("write") {
            return PortOutcome::Rejected("会话读写权限已撤回".to_string());
        }
        let delivery = match self.api.evidence_delivery(self.db, &query.delivery_id) {
            Err(_) => return PortOutcome::Unavailable,
            Ok(None) => return PortOutcome::Rejected("交付不存在".to_string()),
            Ok(Some(row)) => row,
        };
        if !delivery.task_ids.iter().any(|t| t == &query.task_id) {
            return PortOutcome::Verified(ReturnFact {
                decision_revision: 0,
                point_id: String::new(),
                returned: false,
            });
        }
        match self
            .api
            .evidence_decision_by_id(self.db, &query.decision_id)
        {
            Err(_) => PortOutcome::Unavailable,
            Ok(None) => PortOutcome::Rejected("决定不存在".to_string()),
            Ok(Some(dec)) => {
                let returned = dec.is_current
                    && !dec.superseded_decision
                    && dec.delivery_id == query.delivery_id
                    && dec.action == "return"
                    && dec.point_state == "returned"
                    && (dec.version == query.version || delivery.version == query.version);
                PortOutcome::Verified(ReturnFact {
                    decision_revision: dec.decision_revision,
                    point_id: dec.point_id,
                    returned,
                })
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Materials ports: AccessPort & ScopeAccessPort (session + dispatch_grant).
// ---------------------------------------------------------------------------

pub struct MaterialsAccessAdapter<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
    pub(crate) now: i64,
}

impl<'a> MaterialsAccessAdapter<'a> {
    /// Public constructor usable by host crates without touching `Core.db`.
    pub fn for_core<P, W>(
        core: &'a crate::Core<P, W>,
        session: &'a SessionPrincipal,
        now: i64,
    ) -> Self {
        Self {
            db: &core.db,
            session,
            now,
        }
    }
}

impl AccessPort for MaterialsAccessAdapter<'_> {
    fn authorize(&self, request: &AccessRequest) -> AccessVerdict {
        if request.actor != self.session.actor_id {
            return AccessVerdict::Denied;
        }
        if !self.session.has(&request.permission) {
            return AccessVerdict::Denied;
        }
        // Narrow fine-grained `dispatch_grant` rows to this request's scope/target
        // context so scope A's grant cannot shadow scope B's explicit revocation
        // and an unrelated scope's revoked grant cannot globally poison the subject.
        if crate::ledger::table_exists(self.db, "dispatch_grant") {
            type GrantCtx = (i64, bool, i64, String, String, String, Option<String>);
            let rows: Vec<GrantCtx> = {
                let mut stmt = match self.db.prepare(
                    "SELECT g.revision, g.revoked, g.expires_at_ms, s.id, s.target_id, s.route_ref, s.limits_ref
                     FROM dispatch_grant g JOIN dispatch_scope s ON s.id=g.scope_id
                     WHERE g.permission=?1 AND s.account_id=?2 AND s.profile_id=?3 AND s.actor_id=?4",
                ) {
                    Ok(s) => s,
                    Err(_) => return AccessVerdict::Unknown,
                };
                let mapped = match stmt.query_map(
                    params![
                        request.permission,
                        self.session.account_id,
                        self.session.profile_id,
                        self.session.actor_id,
                    ],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, bool>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, String>(5)?,
                            r.get::<_, Option<String>>(6)?,
                        ))
                    },
                ) {
                    Ok(m) => m,
                    Err(_) => return AccessVerdict::Unknown,
                };
                mapped.filter_map(|x| x.ok()).collect()
            };
            let scope_req = request.scope_id.as_deref().filter(|s| !s.trim().is_empty());
            let target_req = request
                .object_id
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    request
                        .source_id
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                });
            let matching: Vec<&GrantCtx> = rows
                .iter()
                .filter(|(_, _, _, s_id, s_target, s_route, s_limits)| {
                    let scope_ok = scope_req.is_none_or(|want| {
                        want == s_id || want == s_route || s_limits.as_deref() == Some(want)
                    });
                    let target_ok = target_req.is_none_or(|want| s_target == want);
                    scope_ok && target_ok
                })
                .collect();
            if !matching.is_empty() {
                let now_ms = now_ms_of(self.now);
                let live: Vec<i64> = matching
                    .iter()
                    .filter(|(_, revoked, exp, _, _, _, _)| !*revoked && *exp > now_ms)
                    .map(|(rev, _, _, _, _, _, _)| *rev)
                    .collect();
                if let Some(rev) = live.into_iter().max() {
                    return AccessVerdict::Granted {
                        account_id: self.session.account_id.clone(),
                        revision: rev.max(1),
                    };
                }
                if matching.iter().any(|(_, revoked, _, _, _, _, _)| *revoked) {
                    // Explicit revocation in the matching scope/target never falls
                    // back to a coarse session allow.
                    return AccessVerdict::Revoked;
                }
                return AccessVerdict::Expired;
            }
        }
        // Host session permission trust boundary: when no fine-grained grant row
        // matches the requested scope/target, fall back to the host-verified
        // session's effective permission set (revision = session grant revision).
        AccessVerdict::Granted {
            account_id: self.session.account_id.clone(),
            revision: self.session.grant_revision.max(1),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ScopeGrantFact {
    pub scope_id: String,
    pub host_id: String,
    pub root_id: String,
    pub directory_id: Option<String>,
    pub revision: i64,
}

pub struct MaterialsScopeAdapter<'a> {
    pub(crate) session: &'a SessionPrincipal,
    pub(crate) grants: &'a [ScopeGrantFact],
}

impl<'a> MaterialsScopeAdapter<'a> {
    pub fn new(session: &'a SessionPrincipal, grants: &'a [ScopeGrantFact]) -> Self {
        Self { session, grants }
    }
}

impl ScopeAccessPort for MaterialsScopeAdapter<'_> {
    fn check(&self, query: &ScopeQuery) -> ScopeVerdict {
        if query.actor != self.session.actor_id || !self.session.has("external_read") {
            return ScopeVerdict::Denied;
        }
        self.grants
            .iter()
            .find(|g| {
                g.scope_id == query.scope_id
                    && g.host_id == query.host_id
                    && g.root_id == query.root_id
                    && g.directory_id
                        .as_deref()
                        .is_none_or(|d| d == query.directory_id)
            })
            .map(|g| ScopeVerdict::Granted {
                revision: g.revision,
            })
            .unwrap_or(ScopeVerdict::Denied)
    }
}

// ---------------------------------------------------------------------------
// Events ports: ViewAccessPort & SnapshotReadPort.
// ---------------------------------------------------------------------------

pub struct EventsAccessAdapter<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
    pub(crate) now: i64,
}

impl<'a> EventsAccessAdapter<'a> {
    pub fn for_core<P, W>(
        core: &'a crate::Core<P, W>,
        session: &'a SessionPrincipal,
        now: i64,
    ) -> Self {
        Self {
            db: &core.db,
            session,
            now,
        }
    }

    /// Strictly requires `present=1` Participation for an existing live Project;
    /// missing/removed project or nonexistent id returns `false` (never fail-open).
    fn project_participation_present(&self, project_id: &str, user_id: &str) -> bool {
        if !crate::ledger::table_exists(self.db, "project_projects") {
            return false;
        }
        let status: Option<bool> = self
            .db
            .query_row(
                "SELECT removed FROM project_projects WHERE id=?1",
                [project_id],
                |r| r.get::<_, bool>(0),
            )
            .optional()
            .ok()
            .flatten();
        match status {
            Some(false) => {}
            _ => return false,
        }
        self.db
            .query_row(
                "SELECT present FROM coordination_participation
                 WHERE subject_kind='User' AND subject_id=?1 AND container_kind='Project' AND container_id=?2",
                params![user_id, project_id],
                |r| r.get::<_, bool>(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false)
    }

    /// Explicit anchor type classification: live Project -> Participation check;
    /// live non-tombstoned Chat -> session read check; unknown/nonexistent anchor -> false.
    fn anchor_permitted(&self, anchor: &str, user_id: &str) -> bool {
        if anchor.trim().is_empty() {
            return false;
        }
        let is_project: bool = self
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM project_projects WHERE id=?1)",
                [anchor],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if is_project {
            return self.project_participation_present(anchor, user_id);
        }
        if crate::ledger::table_exists(self.db, "chat_chats") {
            let chat_live: bool = self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM chat_chats c WHERE c.id=?1 AND NOT EXISTS (SELECT 1 FROM chat_tombstones t WHERE t.id=c.id))",
                    [anchor],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            if chat_live {
                return self.session.has("read");
            }
        }
        // Unknown anchor (including a nonexistent project id) never grants access.
        false
    }

    fn task_linked_projects(&self, task_id: &str) -> Vec<String> {
        if !crate::ledger::table_exists(self.db, "project_links") {
            return Vec::new();
        }
        let mut stmt = match self.db.prepare(
            "SELECT project_id FROM project_links WHERE target_kind='Task' AND target_id=?1 AND linked=1 ORDER BY project_id",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let mapped = stmt.query_map([task_id], |r| r.get::<_, String>(0));
        match mapped {
            Ok(it) => it.filter_map(|x| x.ok()).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn row_permitted_with(&self, reader: &Reader, row: &RowFact, check_link_live: bool) -> bool {
        if reader.principal != self.session.actor_id
            || reader.account != self.session.account_id
            || reader.scope != self.session.scope
            || reader.purpose != self.session.purpose
            || !self.session.has("read")
            || !self.read_grant_live(&reader.account)
        {
            return false;
        }
        if row.scope_id.as_deref() != Some(reader.scope.as_str()) {
            return false;
        }
        let Some(anchor) = row.anchor_id.as_deref() else {
            return false;
        };
        if !self.anchor_permitted(anchor, self.session.user_id.as_str()) {
            return false;
        }
        if row.source_kind == "TaskLink" {
            let Some(rest) = row.source_id.strip_prefix("TaskLink|") else {
                return false;
            };
            let Some((task_id, rest2)) = rest.split_once('|') else {
                return false;
            };
            let Some((target_kind, target_id)) = rest2.split_once('|') else {
                return false;
            };
            let linked_projects = self.task_linked_projects(task_id);
            if !linked_projects.iter().any(|p| p == anchor) {
                return false;
            }
            if check_link_live {
                let live: bool = self
                    .db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM project_task_links WHERE task_id=?1 AND target_kind=?2 AND target_id=?3 AND mark IS NOT NULL)",
                        params![task_id, target_kind, target_id],
                        |r| r.get(0),
                    )
                    .unwrap_or(false);
                if !live {
                    return false;
                }
            }
        } else if row.source_kind == "Task" {
            let linked_projects = self.task_linked_projects(&row.source_id);
            if !linked_projects.iter().any(|p| p == anchor) {
                return false;
            }
        }
        true
    }

    fn read_grant_live(&self, account: &str) -> bool {
        match effective_read_grant(
            self.db,
            None,
            account,
            &self.session.profile_id,
            now_ms_of(self.now),
        ) {
            Some((revoked, exp_ms, _)) => !revoked && exp_ms > now_ms_of(self.now),
            None => true,
        }
    }
}

impl ViewAccessPort for EventsAccessAdapter<'_> {
    fn grant(
        &self,
        reader: &Reader,
        now: i64,
        query: Option<&handoff::api::events::ViewQuery>,
    ) -> AccessGrant {
        let identity_ok =
            reader.principal == self.session.actor_id && reader.archive == self.session.archive;
        if !identity_ok {
            return AccessGrant {
                allowed: false,
                identity_verified: false,
                revision: self.session.grant_revision,
                expires_at: self.session.grant_expires_at,
            };
        }
        let context_ok = reader.account == self.session.account_id
            && reader.scope == self.session.scope
            && reader.purpose == self.session.purpose;
        let mut allowed =
            context_ok && self.session.has("read") && self.read_grant_live(&reader.account);
        let mut revision = self.session.grant_revision;
        if allowed {
            if let Some((_, _, rev)) = effective_read_grant(
                self.db,
                None,
                &reader.account,
                &self.session.profile_id,
                now_ms_of(now),
            ) {
                revision = rev;
            }
        }
        if let Some(q) = query {
            if !self.anchor_permitted(&q.anchor_id, &self.session.user_id) {
                allowed = false;
            }
        }
        AccessGrant {
            allowed,
            identity_verified: true,
            revision,
            expires_at: self.session.grant_expires_at,
        }
    }

    fn row_permitted(&self, reader: &Reader, _archive: &str, row: &RowFact) -> bool {
        self.row_permitted_with(reader, row, true)
    }

    fn row_permitted_for_removal(&self, reader: &Reader, _archive: &str, row: &RowFact) -> bool {
        // Removal logs must still reach authorized subscribers after unlink,
        // while live query rows go through row_permitted's mark IS NOT NULL check.
        self.row_permitted_with(reader, row, false)
    }
}

fn base_row(
    row_id: String,
    source_kind: &str,
    source_id: String,
    revision: i64,
    updated_at: Option<String>,
    summary: String,
    modes: Vec<String>,
    anchor_id: Option<String>,
    scope_id: Option<String>,
) -> RowFact {
    RowFact {
        row_id: row_id.clone(),
        source_kind: source_kind.to_string(),
        source_id: source_id.clone(),
        revision,
        source_revision: revision,
        updated_at,
        summary,
        provenance: vec![format!("{source_kind}:{source_id}")],
        gaps: Vec::new(),
        allowed: Vec::new(),
        version: None,
        deleted: false,
        summary_visible: true,
        audience: vec!["Chat".into(), "Task".into(), "Director".into()],
        modes,
        due_day: None,
        anchor_id,
        scope_id,
    }
}

pub struct EventsSnapshotsAdapter<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
}

impl<'a> EventsSnapshotsAdapter<'a> {
    pub fn for_core<P, W>(core: &'a crate::Core<P, W>, session: &'a SessionPrincipal) -> Self {
        Self {
            db: &core.db,
            session,
        }
    }
}

impl EventsSnapshotsAdapter<'_> {
    fn task_project_anchors(&self, task_id: &str) -> Vec<String> {
        if !crate::ledger::table_exists(self.db, "project_links") {
            return Vec::new();
        }
        let mut stmt = match self.db.prepare(
            "SELECT project_id FROM project_links WHERE target_kind='Task' AND target_id=?1 AND linked=1 ORDER BY project_id",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let m = stmt.query_map([task_id], |r| r.get::<_, String>(0));
        match m {
            Ok(it) => it.filter_map(|x| x.ok()).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn row_for_event(&self, req: &SourceReadRequest) -> Option<Vec<RowFact>> {
        let p = &req.payload;
        let str_field = |k: &str| p.get(k).and_then(Value::as_str);
        let scope = Some(self.session.scope.clone());
        let broad_modes = || vec!["progress".into(), "unresolved".into(), "links".into()];
        match (req.source.as_str(), req.kind.as_str()) {
            ("project", "ProjectChanged") => {
                let pid = str_field("projectId")?;
                let (name, rev): (String, i64) = self
                    .db
                    .query_row(
                        "SELECT name, revision FROM project_projects WHERE id=?1 AND removed=0",
                        [pid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                Some(vec![base_row(
                    format!("Project:{pid}"),
                    "Project",
                    pid.to_string(),
                    rev,
                    Some(chat::iso8601(1_700_000_000 + rev)),
                    name,
                    vec!["progress".into()],
                    Some(pid.to_string()),
                    scope,
                )])
            }
            ("project", "TaskChanged") => {
                let tid = str_field("taskId")?;
                let (title, rev, phase): (String, i64, String) = self
                    .db
                    .query_row(
                        "SELECT title, revision, phase FROM project_tasks WHERE id=?1 AND removed=0",
                        [tid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                let anchors = self.task_project_anchors(tid);
                if anchors.is_empty() {
                    return Some(vec![base_row(
                        format!("Task:{tid}"),
                        "Task",
                        tid.to_string(),
                        rev,
                        Some(chat::iso8601(1_700_000_000 + rev)),
                        format!("{title} ({phase})"),
                        vec!["progress".into(), "unresolved".into()],
                        None,
                        scope,
                    )]);
                }
                let multi = anchors.len() > 1;
                Some(
                    anchors
                        .into_iter()
                        .map(|a| {
                            let rid = if multi {
                                format!("Task:{tid}@{a}")
                            } else {
                                format!("Task:{tid}")
                            };
                            base_row(
                                rid,
                                "Task",
                                tid.to_string(),
                                rev,
                                Some(chat::iso8601(1_700_000_000 + rev)),
                                format!("{title} ({phase})"),
                                vec!["progress".into(), "unresolved".into()],
                                Some(a),
                                scope.clone(),
                            )
                        })
                        .collect(),
                )
            }
            ("project", "TaskLinkChanged") => {
                let tid = str_field("taskId")?;
                let tk = str_field("targetKind")?;
                let tid2 = str_field("targetId")?;
                let min_rev = req.revision.max(0);
                match self.read_link_pair(&LinkReadRequest {
                    archive: req.archive.clone(),
                    source: req.source.clone(),
                    account: req.account.clone(),
                    task_id: tid.to_string(),
                    target_kind: tk.to_string(),
                    target_id: tid2.to_string(),
                    min_revision: min_rev,
                }) {
                    PairRead::Present(f) => {
                        let base = crate::events::link_key(tid, tk, tid2);
                        let mut anchors = f.anchor_ids.clone();
                        anchors.sort();
                        anchors.dedup();
                        Some(
                            anchors
                                .iter()
                                .map(|a| {
                                    base_row(
                                        crate::events::link_anchor_row_key(&base, a),
                                        "TaskLink",
                                        base.clone(),
                                        f.revision,
                                        Some(f.updated_at.clone()),
                                        f.mark.clone(),
                                        vec!["links".to_string()],
                                        Some(a.clone()),
                                        f.scope_id.clone().or_else(|| scope.clone()),
                                    )
                                })
                                .collect(),
                        )
                    }
                    _ => None,
                }
            }
            ("execution", "RunChanged") | ("execution", "ReceiptRecorded") => {
                let rid = str_field("runId")?;
                let (state, rev, gen): (String, i64, i64) = self
                    .db
                    .query_row(
                        "SELECT state, revision, generation FROM dispatch_run WHERE id=?1",
                        [rid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                Some(vec![base_row(
                    format!("Run:{rid}"),
                    "Run",
                    rid.to_string(),
                    rev,
                    Some(chat::iso8601(1_700_000_000 + gen)),
                    format!("run {rid} {state}"),
                    broad_modes(),
                    None,
                    scope,
                )])
            }
            ("files", "SourceChanged") => {
                let sid = str_field("sourceId")?;
                let (rev, state): (i64, String) = self
                    .db
                    .query_row(
                        "SELECT revision, state FROM files_sources WHERE id=?1",
                        [sid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                Some(vec![base_row(
                    format!("Source:{sid}"),
                    "Source",
                    sid.to_string(),
                    rev,
                    Some(chat::iso8601(1_700_000_000 + rev)),
                    format!("source {state}"),
                    broad_modes(),
                    None,
                    scope,
                )])
            }
            ("files", "MaterialVersionObserved") => {
                let mid = str_field("materialId")?;
                let (rev, vid): (i64, Option<String>) = self
                    .db
                    .query_row(
                        "SELECT revision, version_id FROM files_materials WHERE id=?1",
                        [mid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                Some(vec![base_row(
                    format!("Material:{mid}"),
                    "Material",
                    mid.to_string(),
                    rev,
                    Some(chat::iso8601(1_700_000_000 + rev)),
                    format!("material {}", vid.unwrap_or_default()),
                    broad_modes(),
                    None,
                    scope,
                )])
            }
            ("chat", "CheckpointSaved") => {
                let cid = str_field("checkpointId")?;
                let (chat_id, draft_rev): (String, i64) = self
                    .db
                    .query_row(
                        "SELECT chat_id, draft_revision FROM chat_checkpoints WHERE id=?1",
                        [cid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                Some(vec![base_row(
                    format!("Checkpoint:{cid}"),
                    "Checkpoint",
                    cid.to_string(),
                    draft_rev,
                    Some(chat::iso8601(1_700_000_000 + draft_rev)),
                    format!("checkpoint draft rev {draft_rev}"),
                    vec!["progress".into()],
                    Some(chat_id),
                    scope,
                )])
            }
            ("chat", "MessageSaved") => {
                let cid = str_field("chatId")?;
                let mid = str_field("messageId")?;
                let (chat_id, rev, chat_gone): (String, i64, bool) = self
                    .db
                    .query_row(
                        "SELECT m.chat_id, m.revision,
                                EXISTS(SELECT 1 FROM chat_tombstones t WHERE t.id=m.chat_id)
                         FROM chat_messages m WHERE m.id=?1 AND m.chat_id=?2",
                        params![mid, cid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                if chat_gone {
                    return None;
                }
                Some(vec![base_row(
                    format!("Message:{mid}"),
                    "Message",
                    mid.to_string(),
                    rev,
                    Some(chat::iso8601(1_700_000_000 + rev)),
                    format!("message rev {rev}"),
                    vec!["progress".into()],
                    Some(chat_id),
                    scope,
                )])
            }
            ("chat", "ChatChanged") => {
                let chat_id = str_field("chatId")?;
                let (title, rev): (String, i64) = self
                    .db
                    .query_row(
                        "SELECT title, revision FROM chat_chats WHERE id=?1",
                        [chat_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                Some(vec![base_row(
                    format!("Chat:{chat_id}"),
                    "Chat",
                    chat_id.to_string(),
                    rev,
                    Some(chat::iso8601(1_700_000_000 + rev)),
                    title,
                    vec!["progress".into()],
                    Some(chat_id.to_string()),
                    scope,
                )])
            }
            ("coordination", "ParticipantChanged") => {
                let rows = self.participation_rows(None);
                if rows.is_empty() {
                    None
                } else {
                    Some(rows)
                }
            }
            ("coordination", "DirectorChanged") => {
                let uid = str_field("userId")?;
                Some(vec![base_row(
                    format!("Director:{uid}"),
                    "Director",
                    uid.to_string(),
                    req.revision,
                    Some(chat::iso8601(1_700_000_000 + req.revision)),
                    "director changed".into(),
                    broad_modes(),
                    None,
                    scope,
                )])
            }
            ("coordination", "CoordinationChanged") => {
                let pid = str_field("proposalId")?;
                Some(vec![base_row(
                    format!("Proposal:{pid}"),
                    "Coordination",
                    pid.to_string(),
                    req.revision,
                    Some(chat::iso8601(1_700_000_000 + req.revision)),
                    "proposal changed".into(),
                    broad_modes(),
                    None,
                    scope,
                )])
            }
            ("coordination", "InvitationChanged") => {
                let pid = str_field("proposalId")?;
                Some(vec![base_row(
                    format!("Invitation:{pid}"),
                    "Invitation",
                    pid.to_string(),
                    req.revision,
                    Some(chat::iso8601(1_700_000_000 + req.revision)),
                    "invitation changed".into(),
                    broad_modes(),
                    None,
                    scope,
                )])
            }
            _ => None,
        }
    }

    fn participation_rows(&self, project_filter: Option<&str>) -> Vec<RowFact> {
        if !crate::ledger::table_exists(self.db, "coordination_participation") {
            return Vec::new();
        }
        let mut stmt = match self.db.prepare(
            "SELECT subject_kind, subject_id, container_kind, container_id, revision, updated_at
             FROM coordination_participation
             WHERE present=1 AND container_kind='Project' ORDER BY container_id, subject_id",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let mapped = match stmt.query_map([], |r| {
            let sk: String = r.get(0)?;
            let sid: String = r.get(1)?;
            let ck: String = r.get(2)?;
            let cid: String = r.get(3)?;
            let rev: i64 = r.get(4)?;
            let at: String = r.get(5)?;
            Ok((sk, sid, ck, cid, rev, at))
        }) {
            Ok(m) => m,
            Err(_) => return Vec::new(),
        };
        mapped
            .filter_map(|x| x.ok())
            .filter(|(_, _, _, cid, _, _)| project_filter.is_none_or(|f| f == cid))
            .map(|(sk, sid, ck, cid, rev, at)| {
                base_row(
                    format!("Membership|{sk}|{sid}|{ck}|{cid}"),
                    "Membership",
                    sid,
                    rev,
                    Some(at),
                    format!("{sk} member of {ck}"),
                    vec!["members".into()],
                    Some(cid),
                    Some(self.session.scope.clone()),
                )
            })
            .collect()
    }
}

impl SnapshotReadPort for EventsSnapshotsAdapter<'_> {
    fn read_rows(&self, req: &SourceReadRequest) -> RowsRead {
        if req.account != self.session.account_id {
            return RowsRead::Unavailable("账户与当前会话不符".to_string());
        }
        match self.row_for_event(req) {
            Some(rows) => RowsRead::Rows(rows),
            None => {
                RowsRead::Unsupported(format!("未接线的来源事件 {} / {}", req.source, req.kind))
            }
        }
    }

    fn read_link_pair(&self, req: &LinkReadRequest) -> PairRead {
        if !crate::ledger::table_exists(self.db, "project_task_link_history") {
            return PairRead::Unsupported("项目关联表未建".to_string());
        }
        let row: Option<(i64, bool, Option<String>, String)> = self
            .db
            .query_row(
                "SELECT revision, linked, mark, at FROM project_task_link_history
                 WHERE task_id=?1 AND target_kind=?2 AND target_id=?3
                 ORDER BY revision DESC, seq DESC LIMIT 1",
                params![req.task_id, req.target_kind, req.target_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .ok()
            .flatten();
        let Some((rev, linked, mark, at)) = row else {
            // Never fabricate a deletion: an unknown exact pair returns Missing.
            return PairRead::Missing;
        };
        if rev < req.min_revision {
            return PairRead::Stale { revision: rev };
        }
        if linked {
            match mark {
                Some(mark) => PairRead::Present(LinkFact {
                    task_id: req.task_id.clone(),
                    target_kind: req.target_kind.clone(),
                    target_id: req.target_id.clone(),
                    mark,
                    revision: rev,
                    updated_at: at,
                    provenance: vec![format!("project_task_link:{}", req.task_id)],
                    anchor_ids: self.task_project_anchors(&req.task_id),
                    scope_id: Some(self.session.scope.clone()),
                }),
                None => PairRead::Incomplete("已链接关联缺 mark".to_string()),
            }
        } else {
            PairRead::ConfirmedAbsent { revision: rev }
        }
    }

    fn read_projection(&self, req: &ProjectionReadRequest) -> RowsRead {
        if !self.session.has("read") {
            return RowsRead::Unavailable("读权不可用".to_string());
        }
        let scope = Some(self.session.scope.clone());
        let mut rows: Vec<RowFact> = Vec::new();
        if req.query.mode == "members" {
            rows.extend(self.participation_rows(Some(&req.query.anchor_id)));
        } else {
            // Project rows carry anchor_id = project id.
            if let Ok(mut stmt) = self.db.prepare(
                "SELECT id, name, revision FROM project_projects WHERE removed=0 ORDER BY id",
            ) {
                let mapped = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                });
                if let Ok(m) = mapped {
                    for item in m.flatten() {
                        rows.push(base_row(
                            format!("Project:{}", item.0),
                            "Project",
                            item.0.clone(),
                            item.2,
                            Some(chat::iso8601(1_700_000_000 + item.2)),
                            item.1,
                            vec!["progress".into()],
                            Some(item.0),
                            scope.clone(),
                        ));
                    }
                }
            }
            // Task rows fan out per linked project so only linked projects see them.
            if let Ok(mut stmt) = self.db.prepare(
                "SELECT id, title, revision, phase FROM project_tasks WHERE removed=0 ORDER BY id",
            ) {
                let mapped = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                });
                if let Ok(m) = mapped {
                    for item in m.flatten() {
                        let anchors = self.task_project_anchors(&item.0);
                        if anchors.is_empty() {
                            rows.push(base_row(
                                format!("Task:{}", item.0),
                                "Task",
                                item.0.clone(),
                                item.2,
                                Some(chat::iso8601(1_700_000_000 + item.2)),
                                format!("{} ({})", item.1, item.3),
                                vec!["progress".into(), "unresolved".into()],
                                None,
                                scope.clone(),
                            ));
                        } else {
                            let multi = anchors.len() > 1;
                            for a in anchors {
                                let rid = if multi {
                                    format!("Task:{}@{a}", item.0)
                                } else {
                                    format!("Task:{}", item.0)
                                };
                                rows.push(base_row(
                                    rid,
                                    "Task",
                                    item.0.clone(),
                                    item.2,
                                    Some(chat::iso8601(1_700_000_000 + item.2)),
                                    format!("{} ({})", item.1, item.3),
                                    vec!["progress".into(), "unresolved".into()],
                                    Some(a),
                                    scope.clone(),
                                ));
                            }
                        }
                    }
                }
            }
            // TaskLink rows for links mode carry the owning project anchor.
            if let Ok(mut stmt) = self.db.prepare(
                "SELECT task_id, target_kind, target_id, mark, revision FROM project_task_links WHERE mark IS NOT NULL ORDER BY task_id, target_kind, target_id",
            ) {
                let mapped = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                });
                if let Ok(m) = mapped {
                    for item in m.flatten() {
                        let anchors = self.task_project_anchors(&item.0);
                        let base_key = crate::events::link_key(&item.0, &item.1, &item.2);
                        for a in anchors {
                            let rid = crate::events::link_anchor_row_key(&base_key, &a);
                            rows.push(base_row(
                                rid,
                                "TaskLink",
                                format!("{base_key}"),
                                item.4,
                                Some(chat::iso8601(1_700_000_000 + item.4)),
                                item.3.clone(),
                                vec!["links".into()],
                                Some(a),
                                scope.clone(),
                            ));
                        }
                    }
                }
            }
        }
        // Strict binding: never let an unanchored row match an arbitrary anchor/scope.
        rows.retain(|r| {
            r.anchor_id.as_deref() == Some(req.query.anchor_id.as_str())
                && r.scope_id.as_deref() == Some(req.query.scope_id.as_str())
        });
        RowsRead::Rows(rows)
    }
}
// ---------------------------------------------------------------------------
// Coordination Facts port & Execution bridge (#71).
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct CoordHostInputs {
    pub users: Vec<handoff::api::coordination::User>,
    pub readable_scopes: std::collections::HashSet<String>,
    /// Host-trusted explicit container ids the session is authorized to manage (never coarse scope ids).
    pub manageable_containers: std::collections::HashSet<String>,
    /// Host-verified `(container_kind, container_id) -> scope_ref` ownership mapping.
    pub container_scope_bindings: std::collections::HashMap<(String, String), String>,
    pub writable_scopes: std::collections::HashSet<String>,
    pub config_drafts: std::collections::HashMap<String, crate::coordination::BotConfigDraft>,
    pub memory_drafts: std::collections::HashMap<String, crate::coordination::MemoryDraft>,
    pub proposal_drafts: std::collections::HashMap<String, crate::coordination::ProposalDraft>,
    pub trusted_origins: std::collections::HashSet<(String, String)>,
    pub return_scopes: std::collections::HashSet<String>,
    pub allowed_returns: Vec<(String, String, String, String, String, String)>,
    pub step_deliveries: std::collections::HashMap<String, crate::coordination::StepDeliveryFact>,
    pub limits: std::collections::HashMap<String, crate::coordination::LimitFact>,
    pub targets: std::collections::HashMap<String, crate::coordination::TargetRefFact>,
    pub rules: std::collections::HashSet<(String, String, String)>,
    pub automations: std::collections::HashMap<String, Vec<String>>,
    pub reminder_blocks: std::collections::HashMap<String, String>,
}

pub struct CoordFactsAdapter<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
    pub(crate) inputs: &'a CoordHostInputs,
}

impl<'a> CoordFactsAdapter<'a> {
    pub fn for_core<P, W>(
        core: &'a crate::Core<P, W>,
        session: &'a SessionPrincipal,
        inputs: &'a CoordHostInputs,
    ) -> Self {
        Self {
            db: &core.db,
            session,
            inputs,
        }
    }
}

impl CoordFactsAdapter<'_> {
    fn actor_ok(&self, actor: &ActorContext) -> bool {
        actor.verified
            && actor.user_id == self.session.user_id
            && actor.has("read")
            && self.session.has("read")
    }

    fn has_perm(&self, actor: &ActorContext, perm: &str) -> bool {
        self.actor_ok(actor) && actor.has(perm) && self.session.has(perm)
    }

    fn participation_present_row(&self, user_id: &str, project_id: &str) -> Option<bool> {
        self.db
            .query_row(
                "SELECT present FROM coordination_participation
                 WHERE subject_kind='User' AND subject_id=?1 AND container_kind='Project' AND container_id=?2",
                params![user_id, project_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    fn can_read_scope_inner(&self, actor: &ActorContext, scope_ref: &str) -> bool {
        if !self.has_perm(actor, "read") {
            return false;
        }
        if scope_ref == self.session.scope {
            return true;
        }
        let is_project: bool = crate::ledger::table_exists(self.db, "project_projects")
            && self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM project_projects WHERE id=?1 AND removed=0)",
                    [scope_ref],
                    |r| r.get(0),
                )
                .unwrap_or(false);
        if is_project {
            // Project Participation governs
            // project scope reads; generic scope allowlists never override it.
            return self
                .participation_present_row(&actor.user_id, scope_ref)
                .unwrap_or(false);
        }
        self.inputs.readable_scopes.contains(scope_ref)
    }
}

impl crate::coordination::CoordinationFactsPort for CoordFactsAdapter<'_> {
    fn verified_user(&self, user_id: &str) -> Option<handoff::api::coordination::User> {
        self.inputs
            .users
            .iter()
            .find(|u| u.id == user_id)
            .cloned()
            .or_else(|| {
                if user_id == self.session.user_id && self.session.actor_kind == "user" {
                    Some(handoff::api::coordination::User {
                        id: user_id.to_string(),
                        name: user_id.to_string(),
                        revision: 1,
                    })
                } else {
                    None
                }
            })
    }

    fn can_create_bot(&self, actor: &ActorContext) -> bool {
        self.has_perm(actor, "write") && actor.actor_kind == "user"
    }

    fn can_manage_bot(&self, actor: &ActorContext, owner_id: &str) -> bool {
        self.has_perm(actor, "write") && actor.user_id == owner_id
    }

    fn can_enable_bot(&self, actor: &ActorContext, _bot_id: &str) -> bool {
        self.has_perm(actor, "write")
    }

    fn can_manage_team(&self, actor: &ActorContext, owner_id: &str) -> bool {
        self.has_perm(actor, "write") && actor.user_id == owner_id
    }

    fn can_manage_participation(
        &self,
        actor: &ActorContext,
        _subject_kind: &str,
        _subject_id: &str,
        container_kind: &str,
        container_id: &str,
    ) -> bool {
        if !self.has_perm(actor, "write") {
            return false;
        }
        // Explicit management qualification: host-listed container id or a
        // session explicitly bound to this exact container id (non-deleted).
        if self.inputs.manageable_containers.contains(container_id) {
            return true;
        }
        if !container_id.trim().is_empty() && container_id == self.session.scope {
            if let Some(f) = self.container_fact(container_kind, container_id) {
                if !f.deleted {
                    return true;
                }
            }
        }
        if container_kind == "Team" {
            return self
                .db
                .query_row(
                    "SELECT owner_id FROM coordination_team WHERE id=?1",
                    [container_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten()
                .is_some_and(|owner| owner == actor.user_id);
        }
        false
    }

    fn can_read_scope(&self, actor: &ActorContext, scope_ref: &str) -> bool {
        self.can_read_scope_inner(actor, scope_ref)
    }

    fn can_write_scope(&self, actor: &ActorContext, scope_ref: &str) -> bool {
        self.can_read_scope_inner(actor, scope_ref)
            && self.has_perm(actor, "write")
            && (scope_ref == self.session.scope || self.inputs.writable_scopes.contains(scope_ref))
    }

    fn can_propose_for(&self, actor: &ActorContext, user_id: &str, scope_ref: &str) -> bool {
        self.can_read_scope_inner(actor, scope_ref) && actor.user_id == user_id
    }

    fn object_visible(&self, actor: &ActorContext, kind: &str, id: &str) -> bool {
        if !self.has_perm(actor, "read") {
            return false;
        }
        match kind {
            "Bot" => self
                .db
                .query_row(
                    "SELECT state FROM coordination_bot WHERE id=?1",
                    [id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten()
                .is_some_and(|s| s != "deleted"),
            "CoordinationProposal" => self
                .db
                .query_row(
                    "SELECT user_id, scope_ref FROM coordination_proposal WHERE id=?1",
                    [id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()
                .ok()
                .flatten()
                .is_some_and(|(owner, scope)| {
                    owner == actor.user_id || self.can_read_scope_inner(actor, &scope)
                }),
            _ => self.can_read_scope_inner(actor, id),
        }
    }

    fn can_read_bot_config(&self, actor: &ActorContext, bot_id: &str) -> bool {
        self.object_visible(actor, "Bot", bot_id)
    }

    fn in_scope(&self, container_kind: &str, container_id: &str, scope_ref: &str) -> bool {
        // Membership-of-scope fact: only an explicit container-id match (or a
        // host container->scope binding from container_scope_bindings). Never
        // return a blanket true merely because scope_ref == session.scope.
        if container_id == scope_ref {
            return true;
        }
        self.inputs
            .container_scope_bindings
            .get(&(container_kind.to_string(), container_id.to_string()))
            .is_some_and(|bound_scope| bound_scope == scope_ref)
    }

    fn container_fact(
        &self,
        container_kind: &str,
        container_id: &str,
    ) -> Option<crate::coordination::ContainerFact> {
        match container_kind {
            "Project" => self
                .db
                .query_row(
                    "SELECT revision, removed FROM project_projects WHERE id=?1",
                    [container_id],
                    |r| {
                        Ok(crate::coordination::ContainerFact {
                            revision: r.get(0)?,
                            deleted: r.get::<_, bool>(1)?,
                        })
                    },
                )
                .optional()
                .ok()
                .flatten(),
            "Chat" => self
                .db
                .query_row(
                    "SELECT c.revision FROM chat_chats c WHERE c.id=?1 AND NOT EXISTS (SELECT 1 FROM chat_tombstones t WHERE t.id=c.id)",
                    [container_id],
                    |r| {
                        Ok(crate::coordination::ContainerFact {
                            revision: r.get(0)?,
                            deleted: false,
                        })
                    },
                )
                .optional()
                .ok()
                .flatten(),
            _ => None,
        }
    }

    fn scope_contains(&self, outer_scope: &str, inner_scope: &str) -> bool {
        outer_scope == inner_scope || outer_scope == self.session.scope
    }

    fn bot_config_draft(&self, config_ref: &str) -> Option<crate::coordination::BotConfigDraft> {
        self.inputs.config_drafts.get(config_ref).cloned()
    }

    fn model_in_harness(&self, harness_id: &str, model_ref: &str) -> bool {
        let caps: Option<String> = self
            .db
            .query_row(
                "SELECT model_ids FROM harness_caps WHERE harness_id=?1 ORDER BY revision DESC, rowid DESC LIMIT 1",
                [harness_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        caps.and_then(|c| serde_json::from_str::<Vec<String>>(&c).ok())
            .is_some_and(|ids| ids.iter().any(|m| m == model_ref))
    }

    fn memory_draft(&self, draft_ref: &str) -> Option<crate::coordination::MemoryDraft> {
        self.inputs.memory_drafts.get(draft_ref).cloned()
    }

    fn source_access(
        &self,
        actor: &ActorContext,
        source_ref: &str,
        scope_ref: &str,
    ) -> crate::coordination::SourceAccess {
        let denied = crate::coordination::SourceAccess {
            readable: false,
            versioned: false,
            revoked: false,
        };
        if !self.can_read_scope_inner(actor, scope_ref) {
            return denied;
        }
        self.db
            .query_row(
                "SELECT state, revision FROM files_sources WHERE id=?1",
                [source_ref],
                |r| {
                    let state: String = r.get(0)?;
                    let rev: i64 = r.get(1)?;
                    Ok(crate::coordination::SourceAccess {
                        readable: state == "available" && self.session.has("read"),
                        versioned: rev >= 1,
                        revoked: state == "revoked",
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(denied)
    }

    fn can_write_memory(&self, actor: &ActorContext, _bot_id: &str, owner_id: &str) -> bool {
        self.has_perm(actor, "write") && actor.user_id == owner_id
    }

    fn can_read_memory(&self, actor: &ActorContext, _bot_id: &str, scope_ref: &str) -> bool {
        self.can_read_scope_inner(actor, scope_ref)
    }

    fn proposal_draft(&self, draft_ref: &str) -> Option<crate::coordination::ProposalDraft> {
        self.inputs.proposal_drafts.get(draft_ref).cloned()
    }

    fn verify_origin(
        &self,
        actor: &ActorContext,
        origin_kind: &str,
        origin_ref: &str,
        _bot_id: Option<&str>,
    ) -> bool {
        if !self.actor_ok(actor) {
            return false;
        }
        if self
            .inputs
            .trusted_origins
            .contains(&(origin_kind.to_string(), origin_ref.to_string()))
        {
            return true;
        }
        if matches!(origin_kind, "tool" | "director") {
            return self.origin_run_id(origin_ref).is_some();
        }
        origin_kind == "local" && actor.actor_kind == "user"
    }

    fn origin_run_id(&self, origin_ref: &str) -> Option<String> {
        let db_hit: Option<String> = self
            .db
            .query_row(
                "SELECT id FROM dispatch_run WHERE id=?1 OR native_run_id=?1 LIMIT 1",
                [origin_ref],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        db_hit
    }

    fn evidence_readable(&self, actor: &ActorContext, evidence_ref: &str) -> bool {
        if !self.has_perm(actor, "read") {
            return false;
        }
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM dapi_evidence WHERE id=?1) OR EXISTS(SELECT 1 FROM files_references WHERE id=?1)",
                [evidence_ref],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
    }

    fn input_ref_version(
        &self,
        actor: &ActorContext,
        input_ref: &str,
    ) -> Option<crate::coordination::InputRefFact> {
        if !self.has_perm(actor, "read") {
            return None;
        }
        let via_ref: Option<(String, String)> = self
            .db
            .query_row(
                "SELECT r.version_id, s.state FROM files_references r
                 JOIN files_sources s ON s.id=r.source_id WHERE r.id=?1 AND r.state != 'removed'",
                [input_ref],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        if let Some((version, state)) = via_ref {
            return Some(crate::coordination::InputRefFact {
                version,
                readable: state == "available",
                revoked: state == "revoked",
            });
        }
        self.db
            .query_row(
                "SELECT v.id, s.state FROM files_versions v
                 JOIN files_materials m ON m.id=v.material_id
                 JOIN files_sources s ON s.id=m.source_id WHERE v.id=?1",
                [input_ref],
                |r| {
                    Ok(crate::coordination::InputRefFact {
                        version: r.get(0)?,
                        readable: r.get::<_, String>(1)? == "available",
                        revoked: false,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }

    fn limit_fact(&self, limit_ref: &str) -> Option<crate::coordination::LimitFact> {
        if let Ok(rem) = self.db.query_row(
            "SELECT remaining FROM dispatch_scope_limit WHERE scope_id=?1",
            [limit_ref],
            |r| r.get::<_, i64>(0),
        ) {
            return Some(crate::coordination::LimitFact {
                valid: rem > 0,
                remaining_attempts: rem,
                chain_remaining_attempts: rem,
            });
        }
        if let Ok(rem) = self.db.query_row(
            "SELECT remaining FROM dispatch_budget_pool WHERE pool_id=?1",
            [limit_ref],
            |r| r.get::<_, i64>(0),
        ) {
            return Some(crate::coordination::LimitFact {
                valid: rem > 0,
                remaining_attempts: rem,
                chain_remaining_attempts: rem,
            });
        }
        self.inputs.limits.get(limit_ref).cloned()
    }

    fn target_fact(
        &self,
        actor: &ActorContext,
        target_ref: &str,
    ) -> Option<crate::coordination::TargetRefFact> {
        if !self.actor_ok(actor) {
            return None;
        }
        let version: Option<String> = self
            .db
            .query_row(
                "SELECT current_version FROM dispatch_target WHERE target_id=?1",
                [target_ref],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
            .or_else(|| {
                self.db
                    .query_row(
                        "SELECT version FROM project_tasks WHERE id=?1 AND removed=0",
                        [target_ref],
                        |r| r.get::<_, Option<String>>(0),
                    )
                    .optional()
                    .ok()
                    .flatten()
                    .flatten()
            });
        if let Some(v) = version {
            return Some(crate::coordination::TargetRefFact {
                valid: true,
                version: Some(v),
            });
        }
        self.inputs.targets.get(target_ref).cloned()
    }

    fn return_scope_valid(&self, return_scope_ref: &str) -> bool {
        !return_scope_ref.trim().is_empty()
            && (return_scope_ref == self.session.scope
                || self.inputs.return_scopes.contains(return_scope_ref))
    }

    fn return_scope_allows(
        &self,
        return_scope_ref: &str,
        req: &handoff::api::execution::ReturnToolResult,
    ) -> bool {
        self.inputs.allowed_returns.iter().any(|t| {
            t.0 == return_scope_ref
                && t.1 == req.run_id
                && t.2 == req.call_id
                && t.3 == req.review_run_id
                && t.4 == req.delivery_id
                && t.5 == req.version
        })
    }

    fn step_delivery(&self, step_id: &str) -> Option<crate::coordination::StepDeliveryFact> {
        self.inputs.step_deliveries.get(step_id).cloned()
    }

    fn delivery_version(&self, delivery_id: &str) -> Option<String> {
        self.db
            .query_row(
                "SELECT version FROM dapi_deliveries WHERE id=?1",
                [delivery_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    fn rule_authorized(&self, trigger_ref: &str, delivery_id: &str, version: &str) -> bool {
        self.inputs.rules.contains(&(
            trigger_ref.to_string(),
            delivery_id.to_string(),
            version.to_string(),
        ))
    }

    fn bot_inflight_runs(&self, bot_id: &str) -> Vec<String> {
        let mut stmt = match self.db.prepare(
            "SELECT id FROM dispatch_run WHERE bot_id=?1 AND state IN ('unknown','accepted') ORDER BY id",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let m = stmt.query_map([bot_id], |r| r.get::<_, String>(0));
        match m {
            Ok(it) => it.filter_map(|x| x.ok()).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn bot_unhandled_tasks(&self, bot_id: &str) -> Vec<String> {
        let mut stmt = match self.db.prepare(
            "SELECT l.task_id FROM project_task_links l
             JOIN project_tasks t ON t.id=l.task_id
             WHERE l.target_kind='Bot' AND l.target_id=?1 AND l.mark='assigned'
               AND t.removed=0 AND t.phase NOT IN ('completed','cancelled') ORDER BY l.task_id",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let m = stmt.query_map([bot_id], |r| r.get::<_, String>(0));
        match m {
            Ok(it) => it.filter_map(|x| x.ok()).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn bot_automations(&self, bot_id: &str) -> Vec<String> {
        self.inputs
            .automations
            .get(bot_id)
            .cloned()
            .unwrap_or_default()
    }

    fn proposal_reminder_blocked(
        &self,
        _actor: &ActorContext,
        proposal_id: &str,
    ) -> Option<String> {
        self.inputs.reminder_blocks.get(proposal_id).cloned()
    }
}

/// Execution bridge for coordination's three-phase plans. Holds shared `&Core`
/// and port handles only in short phases (between precheck and commit).
pub struct CoreExecutionBridge<'a, P, W> {
    pub(crate) core: &'a crate::Core<P, W>,
    pub(crate) session: &'a SessionPrincipal,
    pub(crate) now: i64,
    pub(crate) exec_port: RefCell<Option<&'a mut dyn ExecutionPort>>,
    pub(crate) reconcile_port: RefCell<Option<&'a mut dyn ReconcilePort>>,
}

impl<P, W> CoreExecutionBridge<'_, P, W> {
    fn caller_from_actor(
        &self,
        actor: &ActorContext,
        extra_perm: &str,
    ) -> Result<DispatchCaller, ApiError> {
        if !actor.verified
            || actor.user_id != self.session.user_id
            || !self.session.has(extra_perm)
            || !actor.has(extra_perm)
        {
            return Err(ApiError::new(
                handoff::api::code::NOT_PERMITTED,
                "桥接主体或权限与受信会话不一致。",
                None,
                &["由当前会话本人操作"],
            ));
        }
        let perms: Vec<String> = actor
            .permissions
            .iter()
            .filter(|p| self.session.has(p))
            .cloned()
            .collect();
        Ok(DispatchCaller {
            source_id: actor.source_id.clone(),
            actor_id: actor.user_id.clone(),
            account_id: actor.account_id.clone(),
            profile_id: actor.profile_id.clone(),
            permissions: perms,
            manager: false,
        })
    }
}

impl<P, W> crate::coordination::ExecutionCoordinationPort for CoreExecutionBridge<'_, P, W> {
    fn run(&self, run_id: &str) -> Option<handoff::api::execution::Run> {
        if !self.session.has("read") {
            return None;
        }
        if let Some((revoked, exp_ms, _)) = effective_read_grant(
            &self.core.db,
            None,
            &self.session.account_id,
            &self.session.profile_id,
            now_ms_of(self.now),
        ) {
            if revoked || exp_ms <= now_ms_of(self.now) {
                return None;
            }
        }
        let caller = caller_for_session(self.session, &self.session.source_id);
        let view = self
            .core
            .execution_read_run(
                &caller,
                &handoff::api::execution::ReadRun {
                    request_id: None,
                    run_id: Some(run_id.to_string()),
                    message_id: None,
                },
            )
            .ok()?;
        view.runs.into_iter().find(|r| r.id == run_id)
    }

    fn link_run_origin(&mut self, child_run_id: &str, parent_run_id: &str) -> Result<(), ApiError> {
        self.core
            .execution_link_run_origin(child_run_id, parent_run_id, None)
    }

    fn return_tool_result(
        &mut self,
        actor: &ActorContext,
        now: &str,
        req: &handoff::api::execution::ReturnToolResult,
    ) -> Result<handoff::api::execution::ToolReturn, ApiError> {
        let caller = self.caller_from_actor(actor, "disclose")?;
        let mut r = req.clone();
        r.request_id = format!("{}:return", req.request_id);
        let mut guard = self.exec_port.borrow_mut();
        let port = guard.as_deref_mut().ok_or_else(|| {
            ApiError::new(
                handoff::api::code::CAPABILITY_MISSING,
                "交还执行端口未接入。",
                None,
                &["保留报告"],
            )
        })?;
        self.core
            .execution_return_tool_result(&caller, now, &r, port)
            .map(|v| v.tool_return)
    }

    fn reconcile_tool_return(
        &mut self,
        actor: &ActorContext,
        now: &str,
        req: &handoff::api::execution::ReconcileToolReturn,
    ) -> Result<crate::coordination::ReturnReconcileOutcome, ApiError> {
        let caller = self.caller_from_actor(actor, "external_read")?;
        let mut r = req.clone();
        r.request_id = format!("{}:reconcile-return", req.request_id);
        let mut guard = self.reconcile_port.borrow_mut();
        let port = guard.as_deref_mut().ok_or_else(|| {
            ApiError::new(
                handoff::api::code::CAPABILITY_MISSING,
                "交还核对端口未接入。",
                None,
                &["保持未知"],
            )
        })?;
        self.core
            .execution_reconcile_tool_return(&caller, now, &r, port)
            .map(|v| crate::coordination::ReturnReconcileOutcome {
                tool_return: v.tool_return,
                queried: v.queried,
            })
    }
}

// ---------------------------------------------------------------------------
// Materials ProjectFactPort backed by real project/link rows (N4).
// ---------------------------------------------------------------------------

pub struct ProjectFactAdapter<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
}

impl<'a> ProjectFactAdapter<'a> {
    pub fn for_core<P, W>(core: &'a crate::Core<P, W>, session: &'a SessionPrincipal) -> Self {
        Self {
            db: &core.db,
            session,
        }
    }
}

impl crate::materials::ProjectFactPort for ProjectFactAdapter<'_> {
    fn check_source(
        &self,
        actor: &str,
        project_id: &str,
        source_id: &str,
    ) -> crate::materials::ProjectVerdict {
        use crate::materials::ProjectVerdict;
        if actor != self.session.actor_id || !self.session.has("read") {
            return ProjectVerdict::Unknown;
        }
        let proj: Option<i64> = self
            .db
            .query_row(
                "SELECT revision FROM project_projects WHERE id=?1 AND removed=0",
                [project_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        let Some(proj_rev) = proj else {
            return ProjectVerdict::Unknown;
        };
        let linked: Option<bool> = self
            .db
            .query_row(
                "SELECT linked FROM project_links WHERE project_id=?1 AND target_kind='Source' AND target_id=?2",
                params![project_id, source_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        match linked {
            Some(true) => ProjectVerdict::Linked {
                revision: proj_rev.max(1),
            },
            _ => ProjectVerdict::NotLinked,
        }
    }
}
