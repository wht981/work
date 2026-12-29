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
use crate::dispatch::ExecutionPort;
use crate::dispatch::ReconcilePort;
use crate::dispatch::{AcquireRequest, ChatRunLinkMeta, DispatchCaller};
use handoff::api::execution::ReconcileRun;
use handoff::api::execution::SubmitRun;
use rusqlite::params;
use rusqlite::OptionalExtension;
use rusqlite::{Connection, Transaction};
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

fn submission<'a>(
    db: &Connection,
    session: &SessionPrincipal,
    now: i64,
    frozen: &'a FrozenSend,
) -> Option<(DispatchCaller, SubmitRun, ChatRunLinkMeta<'a>)> {
    if frozen.source_id != session.source_id
        || frozen.account_id != session.account_id
        || frozen.profile_id != session.profile_id
        || !session.online
        || session.manager
        || now >= session.grant_expires_at
        || !session.has("read")
        || !session.has("external_read")
        || !session.has("execute")
        || !session.has("disclose")
    {
        return None;
    }
    // A model key is shared by many Chats. Match the immutable approval
    // to this thread and message, never the last reservation for the key.
    // Only an explicit retry pins a grant in this attempt's frozen input.
    // Narrow the eligible set before checking uniqueness, never fall back.
    let row: Option<(String, i64)> = db
        .query_row(
            "SELECT s.id, s.revision FROM compose_grant_binding b
             JOIN dispatch_grant g ON g.id=b.grant_id AND g.scope_id=b.scope_id
             JOIN dispatch_scope s ON s.id=b.scope_id AND s.revision=g.scope_revision
             JOIN chat_attempts a ON a.request_id=?12
             WHERE b.harness_id=?1 AND b.model_id=?2 AND b.generation=?3
               AND b.source_id=?4 AND b.account_id=?5 AND b.profile_id=?6
               AND s.actor_id=?7 AND s.route_ref=?8
               AND g.revoked=0 AND g.spent_by IS NULL AND g.expires_at_ms>?9
               AND (s.action<>'chat.send' OR (s.target_id=?10 AND s.target_version=?11))
               AND (json_type(a.frozen,'$.retry') IS NULL OR
                    (s.action='chat.send' AND b.grant_id=json_extract(a.frozen,'$.retry.grantId')))
             GROUP BY b.harness_id HAVING count(*)=1",
            params![
                frozen.harness_id,
                frozen.model_id,
                frozen.generation,
                frozen.source_id,
                frozen.account_id,
                frozen.profile_id,
                session.actor_id,
                frozen.thread,
                now_ms_of(now),
                frozen.message_id,
                frozen.message_revision.to_string(),
                frozen.request_id
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    let (scope_id, scope_rev) = row?;
    let caller = caller_for_session(session, &frozen.source_id);
    let req = SubmitRun {
        request_id: format!("{}:submit", frozen.request_id),
        expected_revision: scope_rev,
        scope_id,
    };
    let meta = crate::dispatch::ChatRunLinkMeta {
        chat_request_id: &frozen.request_id,
        chat_id: &frozen.chat_id,
        message_id: &frozen.message_id,
        harness_id: &frozen.harness_id,
    };
    Some((caller, req, meta))
}

type Prepared = RefCell<Option<(FrozenSend, (AcquireRequest, Option<String>))>>;

pub(super) struct ChatRegistration<'a, P, W> {
    pub(super) core: &'a crate::Core<P, W>,
    pub(super) prepared: Prepared,
    pub(super) enabled: bool,
}

impl<P, W> chat_harness::ChatStore for ChatRegistration<'_, P, W> {
    fn connection(&self) -> &Connection {
        &self.core.db
    }
    fn register(
        &self,
        tx: &Transaction<'_>,
        session: &SessionPrincipal,
        now: i64,
        frozen: FrozenSend,
    ) -> bool {
        self.prepared.take();
        if !self.enabled {
            return false;
        }
        let Some((caller, req, meta)) = submission(tx, session, now, &frozen) else {
            return false;
        };
        // Opaque legacy aliases keep their original two-stage semantics.
        let ordinary = tx.query_row(
            "SELECT action='chat.send' FROM dispatch_scope WHERE id=?1",
            [&req.scope_id],
            |r| r.get::<_, bool>(0),
        );
        match ordinary {
            Ok(false) => return true,
            Err(_) => return false,
            Ok(true) => {}
        }
        let Ok(acquire) =
            self.core
                .register_chat_in_tx(tx, &caller, &chat::iso8601(now), &req, &meta)
        else {
            return false;
        };
        self.prepared.replace(Some((frozen, acquire)));
        true
    }
}

pub struct ChatExecAdapter<'a, P, W> {
    pub(crate) core: &'a crate::Core<P, W>,
    pub(crate) session: &'a SessionPrincipal,
    pub(crate) now: i64,
    pub(super) prepared: &'a Prepared,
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
        let outcome = if let Some((registered, acquire)) = self.prepared.take() {
            if !self.core.db.is_autocommit() || &registered != frozen {
                return DispatchResult::NotSent;
            }
            self.core
                .send_registered(&chat::iso8601(self.now), now_ms_of(self.now), acquire, port)
        } else {
            let Some((caller, req, meta)) =
                submission(&self.core.db, self.session, self.now, frozen)
            else {
                return DispatchResult::NotSent;
            };
            self.core.execution_submit_run_for_chat(
                &caller,
                &chat::iso8601(self.now),
                &req,
                port,
                &meta,
            )
        };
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
                    .prepare("SELECT 1 FROM compose_attempt_link WHERE chat_request_id=?1 AND dispatch_request_id=?2")
                    .and_then(|mut s| s.exists(params![frozen.request_id,dispatch_req_id]))
                    // An unreadable registration is uncertain, never proof of zero send.
                    .unwrap_or(true);
                if exists {
                    DispatchResult::Sent
                } else {
                    DispatchResult::NotSent
                }
            }
        }
    }

    fn reconcile(&mut self, frozen: &FrozenSend, query_id: &str) -> Option<IncomingReceipt> {
        if !self.session.has("external_read")
            || !self.session.has("read")
            || !self.session.online
            || self.now >= self.session.grant_expires_at
            || frozen.source_id != self.session.source_id
            || frozen.account_id != self.session.account_id
            || frozen.profile_id != self.session.profile_id
        {
            return None;
        }
        let (run_id, run_rev) = self.linked_attempt(frozen)?;
        let rec_req = ReconcileRun {
            request_id: format!("{}:reconcile:{}", frozen.request_id, query_id),
            expected_revision: run_rev,
            run_id: run_id.clone(),
        };
        let caller = caller_for_session(self.session, &frozen.source_id);
        let now_iso = chat::iso8601(self.now);
        let result = {
            let mut guard = self.reconcile_port.borrow_mut();
            let port = guard.as_deref_mut()?;
            self.core
                .execution_reconcile_run(&caller, &now_iso, &rec_req, port)
                .ok()?
        };
        let now_ms = now_ms_of(self.now);
        let read = effective_read_grant(
            &self.core.db,
            Some(&frozen.source_id),
            &frozen.account_id,
            &frozen.profile_id,
            now_ms,
        );
        if !matches!(read, Some((false,until,_)) if until > now_ms) {
            return None;
        }
        let receipts = self.core.execution_receipts(&run_id).ok()?;
        let latest = receipts.into_iter().max_by_key(|r| r.run_revision)?;
        let kind = match latest.kind.as_str() {
            "accepted" | "progress" => ReceiptKind::Ack,
            "succeeded" => ReceiptKind::Succeeded,
            "failed" => ReceiptKind::Failed,
            "interrupted" => ReceiptKind::Interrupted,
            "not_sent"
                if result.run.id == run_id
                    && result.run.state == crate::dispatch::RUN_NOT_SENT
                    && result.run.revision == latest.run_revision
                    && self.has_zero_proof(&run_id, &latest.id) =>
            {
                ReceiptKind::NotSentClaim
            }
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

impl<P, W> ChatExecAdapter<'_, P, W> {
    // Recovery is bound to the original frozen submission, even after the
    // user changes models. A mismatched request cannot trigger a lookup.
    fn linked_attempt(&self, frozen: &FrozenSend) -> Option<(String, i64)> {
        let (id, rev, json): (String, i64, String) = self
            .core
            .db
            .query_row(
                "SELECT r.id,r.revision,a.frozen FROM compose_attempt_link l
             JOIN dispatch_run r ON r.id=l.run_id AND r.request_id=l.dispatch_request_id
               AND r.scope_id=l.scope_id AND r.grant_id=l.grant_id
             JOIN chat_attempts a ON a.request_id=l.chat_request_id
               AND a.chat_id=r.chat_id AND a.message_id=r.message_id
             WHERE l.chat_request_id=?1 AND r.harness_id=?2 AND r.route_ref=?3
               AND r.source_id=?4 AND r.account_id=?5 AND r.profile_id=?6
               AND r.generation=?7 AND r.actor_id=?8",
                params![
                    frozen.request_id,
                    frozen.harness_id,
                    frozen.thread,
                    frozen.source_id,
                    frozen.account_id,
                    frozen.profile_id,
                    frozen.generation,
                    self.session.actor_id
                ],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .ok()?;
        let original: FrozenSend = serde_json::from_str(&json).ok()?;
        (original == *frozen).then_some((id, rev))
    }

    // Dispatch owns the decision. Never promote an adapter claim that did
    // not commit together with the Run transition and writer release.
    fn has_zero_proof(&self, run_id: &str, receipt_id: &str) -> bool {
        self.core
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM dispatch_run r
               JOIN dispatch_receipt p ON p.run_id=r.id AND p.run_revision=r.revision
                 AND p.source_id=r.source_id AND p.account_id=r.account_id
                 AND p.profile_id=r.profile_id AND p.target_version=r.target_version
               WHERE r.id=?1 AND p.id=?2 AND p.kind='not_sent'
                 AND r.state='not_sent' AND r.writer_held=0)",
                params![run_id, receipt_id],
                |r| r.get(0),
            )
            .unwrap_or(false)
    }
}
