use super::access::{begin, db_err, passed, unavailable};
use super::events::{emit_receipt_recorded, emit_run_changed};
use super::runs::run_to_public;
use super::{
    store, AcquireRequest, ExecutionPort, Lease, SendAck, SendRequest, StartAck, StartRequest,
    SubmitView, KIND_NOT_SENT, RUN_NOT_SENT, RUN_UNKNOWN,
};
use handoff::api::ApiError;

/// Keep the transport lease through receipt commit or rollback. Unwinding
/// releases it too, without changing the attempt or its logical writer.
struct AcquiredLease<'a> {
    port: &'a mut dyn ExecutionPort,
    lease: Lease,
}

impl Drop for AcquiredLease<'_> {
    fn drop(&mut self) {
        self.port.release(&self.lease);
    }
}

impl<P, W> crate::Core<P, W> {
    /// Only a newly committed attempt can reach this external phase.
    pub(crate) fn send_registered(
        &self,
        now: &str,
        now_ms: i64,
        registered: super::submit::RegisteredSend,
        port: &mut dyn ExecutionPort,
    ) -> Result<SubmitView, ApiError> {
        self.send_checked(now, now_ms, registered, port, None)
    }

    pub(super) fn send_checked(
        &self,
        now: &str,
        now_ms: i64,
        (acquire, read_id): super::submit::RegisteredSend,
        port: &mut dyn ExecutionPort,
        task: Option<&super::submit::TaskCheck<'_>>,
    ) -> Result<SubmitView, ApiError> {
        // The composed path prepares this value before Chat commits. Even a
        // retained value from a failed commit cannot acquire a lease.
        if !self.execution_send_authority_holds(&acquire, read_id.as_deref(), now_ms, task)? {
            return self.finish_not_sent(&acquire.run_id, now, "authority-lost-before-acquire");
        }
        let Some(lease) = port.acquire(&acquire) else {
            return self.finish_not_sent(&acquire.run_id, now, "acquire-failed");
        };
        let held = AcquiredLease { port, lease };
        let lease = &held.lease;
        if !lease.matches(&acquire) {
            return self.finish_not_sent(&acquire.run_id, now, "lease-mismatch");
        }
        if !self.execution_send_authority_holds(&acquire, read_id.as_deref(), now_ms, task)? {
            return self.finish_not_sent(&acquire.run_id, now, "authority-lost-before-send");
        }
        let start = StartRequest {
            run_id: acquire.run_id.clone(),
            route_ref: acquire.route_ref.clone(),
            generation: acquire.generation,
            amount: 1,
        };
        if let StartAck::ZeroSend(reason) = held.port.start(lease, &start) {
            let reason = if reason.trim().is_empty() {
                "start-refused"
            } else {
                &reason
            };
            return self.finish_not_sent(&acquire.run_id, now, reason);
        }

        // Started may already have had effects. Loss of authority here forbids
        // sending but cannot prove zero effects. Read back the original Run.
        if self.execution_send_authority_holds(&acquire, read_id.as_deref(), now_ms, task)? {
            let request = SendRequest {
                run_id: acquire.run_id.clone(),
                route_ref: acquire.route_ref,
                generation: acquire.generation,
                target_id: acquire.target_id,
                target_version: acquire.target_version,
                content_ref: acquire.content_ref,
            };
            match held.port.send(lease, &request) {
                SendAck::ZeroSend(reason) => {
                    let reason = if reason.trim().is_empty() {
                        "send-refused-zero-send"
                    } else {
                        &reason
                    };
                    return self.finish_not_sent(&acquire.run_id, now, reason);
                }
                SendAck::Observed(obs) if obs.matches_run_id(&acquire.run_id) => {
                    self.execution_observe_receipt(now, &obs)?;
                }
                SendAck::Unknown | SendAck::Observed(_) => {}
            }
        }
        let current = store::run(&self.db, &acquire.run_id)
            .map_err(db_err)?
            .ok_or_else(|| unavailable("尝试记录丢失。"))?;
        Ok(SubmitView {
            run: run_to_public(&current),
            replayed: false,
        })
    }

    /// Fresh-transaction send authority re-check used after acquire and again
    /// after start, right before the single send. Loss of grant, scope,
    /// target, connection generation or the logical writer fails closed.
    fn execution_send_authority_holds(
        &self,
        attempt: &AcquireRequest,
        read_id: Option<&str>,
        now_ms: i64,
        task: Option<&super::submit::TaskCheck<'_>>,
    ) -> Result<bool, ApiError> {
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let Some(current_run) = store::run(&tx, &attempt.run_id).map_err(db_err)? else {
            tx.commit().map_err(db_err)?;
            return Err(unavailable("尝试记录丢失。"));
        };
        let Some(current_scope) = store::scope(&tx, &attempt.scope_id).map_err(db_err)? else {
            tx.commit().map_err(db_err)?;
            return Err(unavailable("范围记录丢失。"));
        };
        let Some(current_grant) = store::grant(&tx, &attempt.grant_id).map_err(db_err)? else {
            tx.commit().map_err(db_err)?;
            return Err(unavailable("许可记录丢失。"));
        };
        let target = store::target_version(&tx, &current_scope.target_id).map_err(db_err)?;
        let generation = store::generation(&tx, &attempt.route_ref).map_err(db_err)?;
        // New read grants authorize new actions only. A bound legacy send
        // must keep its original grant just like an ordinary chat.send.
        let chat_authorized = match read_id {
            Some(id) => store::read_grant(&tx, id)
                .map_err(db_err)?
                .is_some_and(|read| {
                    !read.revoked
                        && read.expires_at_ms > now_ms
                        && read.source_id == attempt.source_id
                        && read.account_id == attempt.account_id
                        && read.profile_id == attempt.profile_id
                        && self.compose_chat_send_current(&attempt.run_id, now_ms)
                }),
            None => current_run.action != "chat.send",
        };
        let task_authorized = match (current_run.action == Self::TASK_EXECUTE, task) {
            (true, Some(check)) => check(&tx, now_ms, Some(&current_run.id)).is_ok(),
            (false, None) => true,
            _ => false,
        };
        let holds = task_authorized
            && chat_authorized
            && current_run.state == RUN_UNKNOWN
            && current_run.writer_held
            && super::writer::still_current(
                &tx,
                &current_scope,
                current_run.session_id.as_deref(),
            )?
            && current_run.generation == current_scope.generation
            && current_run.grant_id == current_grant.id
            && current_grant.scope_id == current_scope.id
            && current_grant.scope_revision == current_scope.revision
            && current_grant.permission == "execute"
            && current_grant.spent_by.as_deref() == Some(current_run.id.as_str())
            && !current_grant.revoked
            && !passed(now_ms, current_grant.expires_at_ms)
            && !passed(now_ms, current_scope.expires_at_ms)
            && target.as_deref() == Some(current_scope.target_version.as_str())
            && current_run.route_ref == attempt.route_ref
            && current_run.generation == attempt.generation
            && generation == Some(attempt.generation)
            && current_scope.source_id == attempt.source_id
            && current_scope.account_id == attempt.account_id
            && current_scope.profile_id == attempt.profile_id
            && current_scope.route_ref == attempt.route_ref
            && current_scope.target_id == attempt.target_id
            && current_scope.target_version == attempt.target_version
            && current_scope.content_ref == attempt.content_ref
            && current_scope.capability_revision == attempt.capability_revision
            && current_scope.limits_ref == attempt.limits_ref;
        tx.commit().map_err(db_err)?;
        Ok(holds)
    }

    fn finish_not_sent(
        &self,
        run_id: &str,
        now: &str,
        reason: &str,
    ) -> Result<SubmitView, ApiError> {
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let Some(run) = store::run(&tx, run_id).map_err(db_err)? else {
            return Err(unavailable("尝试记录丢失。"));
        };
        if run.state != RUN_UNKNOWN {
            tx.commit().map_err(db_err)?;
            return Ok(SubmitView {
                run: run_to_public(&run),
                replayed: false,
            });
        }
        let new_revision = run.revision + 1;
        let receipt_id = store::next_id(&tx, "receipt", "receipt").map_err(db_err)?;
        let evidence = if reason.trim().is_empty() {
            "zero-send"
        } else {
            reason.trim()
        };
        let receipt = store::ReceiptRow {
            id: receipt_id.clone(),
            run_id: run.id.clone(),
            source_id: run.source_id.clone(),
            account_id: run.account_id.clone(),
            profile_id: run.profile_id.clone(),
            native_object: run.id.clone(),
            event_id: format!("not-sent-{}", run.id),
            target_version: run.target_version.clone(),
            kind: KIND_NOT_SENT.to_string(),
            evidence_id: evidence.to_string(),
            observed_at: now.to_string(),
            native_run_id: None,
            run_revision: new_revision,
        };
        store::receipt_insert(&tx, &receipt).map_err(db_err)?;
        store::run_update_state(
            &tx,
            &run.id,
            RUN_NOT_SENT,
            new_revision,
            false,
            None,
            Some(now),
        )
        .map_err(db_err)?;
        emit_run_changed(
            &tx,
            now,
            &run.id,
            RUN_NOT_SENT,
            Some(receipt_id.clone()),
            new_revision,
        )?;
        emit_receipt_recorded(&tx, now, &run.id, &receipt_id, new_revision)?;
        tx.commit().map_err(db_err)?;
        let updated = store::run(&self.db, &run.id)
            .map_err(db_err)?
            .ok_or_else(|| unavailable("尝试记录丢失。"))?;
        Ok(SubmitView {
            run: run_to_public(&updated),
            replayed: false,
        })
    }
}
