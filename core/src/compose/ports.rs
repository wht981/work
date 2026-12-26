//! Narrow port adapters connecting the eight domain modules on one `Core`
//! SQLite connection. Adapters hold shared `&Connection` / `&Core` borrows and
//! bind the current trusted `SessionPrincipal`; none opens a second file or a
//! second connection, and none trusts caller-reported `actor` strings.

mod chat_harness;
pub use chat_harness::ChatHarnessAdapter;
mod project;
pub use project::{DeliveryEvidenceAdapter, ProjectAccessAdapter, TargetCatalogAdapter};
mod materials;
pub use materials::{
    MaterialsAccessAdapter, MaterialsScopeAdapter, ProjectFactAdapter, ScopeGrantFact,
};
mod events_access;
pub use events_access::EventsAccessAdapter;
mod snapshots;
pub use snapshots::EventsSnapshotsAdapter;
mod coordination;
pub use coordination::{CoordFactsAdapter, CoordHostInputs};
mod bridge;
pub use bridge::CoreExecutionBridge;

use crate::chat;
use crate::chat::ChatExecutionPort;
use crate::chat::DispatchResult;
use crate::chat::FrozenSend;
use crate::chat::IncomingReceipt;
use crate::chat::ReceiptKind;
use crate::compose::SessionPrincipal;
use crate::dispatch::DispatchCaller;
use crate::dispatch::ExecutionPort;
use crate::dispatch::ReconcilePort;
use handoff::api::execution::ReconcileRun;
use handoff::api::execution::SubmitRun;
use rusqlite::params;
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use std::cell::RefCell;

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
