use super::access::{
    begin, db_err, hidden, invalid, not_permitted, parse_now, request_mismatch, require_perm,
    uncertain, visible_run, visible_scope, withdrawn,
};
use super::events::emit_run_changed;
use super::request::{check_request, fingerprint, insert_request, ok_outcome, replay_id, Dedup};
use super::runs::run_to_public;
use super::{store, AcquireRequest, ChatRunLinkMeta, DispatchCaller, SubmitView, RUN_UNKNOWN};
use handoff::api::execution::SubmitRun;
use handoff::api::ApiError;
use rusqlite::{OptionalExtension, Transaction};

// Internal hand-off only. The adapter must never receive a read permission.
// An unbound Dispatch submission has no Chat read grant.
pub(super) type RegisteredSend = (AcquireRequest, Option<String>);

pub(super) enum Submission {
    Replay(SubmitView),
    Registered {
        now_ms: i64,
        acquire: RegisteredSend,
    },
}

// Provided only by the owning coordination path. No execution port can
// reach the registration transaction, and no transaction escapes Core.
pub(super) type TaskCheck<'a> =
    dyn Fn(&Transaction<'_>, i64, Option<&str>) -> Result<Option<String>, ApiError> + 'a;

impl<P, W> crate::Core<P, W> {
    pub(crate) const TASK_EXECUTE: &'static str = "task.execute";

    pub(crate) fn submit_checked_task(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &SubmitRun,
        check: &TaskCheck<'_>,
        link: impl FnOnce(&Transaction<'_>, &str) -> Result<(), ApiError>,
        port: &mut dyn super::ExecutionPort,
    ) -> Result<SubmitView, ApiError> {
        let tx = begin(&self.db)?;
        let submission = self.register_in_tx(&tx, caller, now, req, None, Some(check))?;
        if let Submission::Registered { acquire, .. } = &submission {
            link(&tx, &acquire.0.run_id)?;
        }
        tx.commit().map_err(db_err)?;
        match submission {
            Submission::Replay(view) => Ok(view),
            Submission::Registered { now_ms, acquire } => {
                self.send_checked(now, now_ms, acquire, port, Some(check))
            }
        }
    }

    pub(super) fn register_attempt(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &SubmitRun,
        chat_meta: Option<&ChatRunLinkMeta<'_>>,
    ) -> Result<Submission, ApiError> {
        let tx = begin(&self.db)?;
        let submission = self.register_in_tx(&tx, caller, now, req, chat_meta, None)?;
        tx.commit().map_err(db_err)?;
        Ok(submission)
    }

    /// No port is reachable until Chat commits the enclosing transaction.
    pub(crate) fn register_chat_in_tx(
        &self,
        tx: &Transaction<'_>,
        caller: &DispatchCaller,
        now: &str,
        req: &SubmitRun,
        meta: &ChatRunLinkMeta<'_>,
    ) -> Result<RegisteredSend, ApiError> {
        match self.register_in_tx(tx, caller, now, req, Some(meta), None)? {
            Submission::Registered { acquire, .. } => Ok(acquire),
            Submission::Replay(_) => Err(request_mismatch()),
        }
    }

    fn register_in_tx(
        &self,
        tx: &Transaction<'_>,
        caller: &DispatchCaller,
        now: &str,
        req: &SubmitRun,
        chat_meta: Option<&ChatRunLinkMeta<'_>>,
        task: Option<&TaskCheck<'_>>,
    ) -> Result<Submission, ApiError> {
        let now_ms = parse_now(now)?;
        if caller.manager {
            return Err(not_permitted("manager 不能代他人执行提交。"));
        }
        require_perm(caller, "execute")?;
        if req.request_id.trim().is_empty() {
            return Err(invalid("requestId 必须非空。"));
        }
        store::ensure(tx).map_err(db_err)?;
        let scope = store::scope(tx, &req.scope_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if !visible_scope(caller, &scope) || caller.actor_id != scope.actor_id {
            return Err(hidden());
        }
        if !scope.content_ref.trim().is_empty() && !caller.has("disclose") {
            return Err(not_permitted("向外发送内容需要独立的 disclose 许可。"));
        }
        let params = fingerprint(&serde_json::json!({
            "scopeId": req.scope_id,
            "expectedRevision": req.expected_revision,
        }))?;
        // A chat-bound scope cannot be used to bypass the Chat checks via
        // direct SubmitRun, even if the caller knows the scope identifier.
        let bound = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM compose_grant_binding WHERE scope_id=?1)",
                [&scope.id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(db_err)?;
        if (bound && chat_meta.is_none()) || (scope.action == "chat.send" && !bound) {
            return Err(not_permitted("须通过已绑定的原对话发送。"));
        }
        if (scope.action == Self::TASK_EXECUTE) != task.is_some() {
            return Err(not_permitted("单任务必须核对原选择和当前任务。"));
        }
        // Permission checks ran first; now the ledger can replay safely.
        match check_request(tx, &req.request_id, "SubmitRun", caller, &params)? {
            Dedup::None => {}
            Dedup::Pending => return Err(uncertain("上次同标识提交状态不明，不重复派发。")),
            Dedup::Replay(outcome) => {
                if let Some(check) = task {
                    check(tx, now_ms, Some(&replay_id(&outcome)?))?;
                }
                return replay_submission(tx, caller, req, chat_meta, &outcome);
            }
        }
        let read_id = if bound {
            let read = store::read_grant_effective(
                tx,
                &scope.source_id,
                &scope.account_id,
                &scope.profile_id,
                now_ms,
            )
            .map_err(db_err)?
            .filter(|r| !r.revoked && r.expires_at_ms > now_ms)
            .ok_or_else(|| not_permitted("原对话读权已失效。"))?;
            let reserved = tx.execute(
                "INSERT INTO compose_key_reservation(harness_id,model_id,generation,grant_id,scope_id)
                 SELECT harness_id,model_id,generation,grant_id,scope_id FROM compose_grant_binding
                 WHERE scope_id=?1 ON CONFLICT(harness_id,model_id,generation) DO UPDATE SET
                 grant_id=excluded.grant_id,scope_id=excluded.scope_id",
                [&scope.id],
            ).map_err(db_err)?;
            if reserved != 1 {
                return Err(request_mismatch());
            }
            Some(read.id)
        } else {
            None
        };
        let task_chat = task
            .map(|check| check(tx, now_ms, None))
            .transpose()?
            .flatten();
        let spend = self.spend_for_attempt(
            tx,
            &scope,
            req.expected_revision,
            now_ms,
            chat_meta.map(|m| m.chat_request_id),
        )?;
        let run = store::RunRow {
            id: spend.run_id,
            request_id: req.request_id.clone(),
            revision: 1,
            state: RUN_UNKNOWN.to_string(),
            actor_id: scope.actor_id.clone(),
            scope_id: scope.id.clone(),
            grant_id: spend.grant_id,
            target_version: scope.target_version.clone(),
            origin_id: scope.origin_id.clone(),
            message_id: chat_meta.map(|m| m.message_id.to_string()),
            chat_id: chat_meta.map(|m| m.chat_id.to_string()).or(task_chat),
            session_id: spend.session_id,
            harness_id: chat_meta.map(|m| m.harness_id.to_string()),
            bot_id: match chat_meta {
                Some(meta) if scope.action == "chat.send" => self
                    .compose_freeze_chat_bot(tx, meta.chat_request_id)
                    .map_err(db_err)?,
                _ => None,
            },
            parent_run_id: None,
            retry_of: None,
            delivery_ids: None,
            native_run_id: None,
            checked_at: None,
            source_id: scope.source_id.clone(),
            account_id: scope.account_id.clone(),
            profile_id: scope.profile_id.clone(),
            route_ref: scope.route_ref.clone(),
            generation: scope.generation,
            action: scope.action.clone(),
            created_at: now.to_string(),
            writer_held: true,
        };
        store::run_insert(tx, &run).map_err(db_err)?;
        if let Some(meta) = chat_meta {
            link_chat(tx, meta, &run)?;
            if bound && !self.compose_chat_send_current(&run.id, now_ms) {
                return Err(not_permitted("发送依据已变更，保留原稿。"));
            }
        }
        emit_run_changed(tx, now, &run.id, RUN_UNKNOWN, None, 1)?;
        insert_request(
            tx,
            &req.request_id,
            "SubmitRun",
            caller,
            &params,
            &ok_outcome("run", &run.id),
        )?;
        let acquire = AcquireRequest {
            run_id: run.id,
            scope_id: scope.id,
            grant_id: run.grant_id,
            source_id: scope.source_id,
            account_id: scope.account_id,
            profile_id: scope.profile_id,
            route_ref: scope.route_ref,
            generation: scope.generation,
            target_id: scope.target_id,
            target_version: scope.target_version,
            content_ref: scope.content_ref,
            capability_revision: scope.capability_revision,
            limits_ref: scope.limits_ref,
        };

        Ok(Submission::Registered {
            now_ms,
            acquire: (acquire, read_id),
        })
    }
}

fn link_chat(
    tx: &Transaction<'_>,
    meta: &ChatRunLinkMeta<'_>,
    run: &store::RunRow,
) -> Result<(), ApiError> {
    // Same-transaction link: never overwrite a link to a different run.
    // A conflict fails this transaction and rolls back grant spend and Run insert.
    let existing: Option<String> = tx
        .query_row(
            "SELECT run_id FROM compose_attempt_link WHERE chat_request_id=?1",
            [meta.chat_request_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    if let Some(existing_id) = existing {
        if existing_id != run.id {
            return Err(request_mismatch());
        }
    } else {
        tx.execute(
            "INSERT INTO compose_attempt_link(chat_request_id, run_id, grant_id, scope_id, dispatch_request_id)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![meta.chat_request_id, run.id, run.grant_id, run.scope_id, run.request_id],
        )
        .map_err(db_err)?;
    }
    Ok(())
}

fn replay_submission(
    tx: &Transaction<'_>,
    caller: &DispatchCaller,
    req: &SubmitRun,
    chat_meta: Option<&ChatRunLinkMeta<'_>>,
    outcome: &str,
) -> Result<Submission, ApiError> {
    let id = replay_id(outcome)?;
    let run = store::run(tx, &id).map_err(db_err)?.ok_or_else(hidden)?;
    if !visible_run(caller, &run) {
        return Err(hidden());
    }
    if let Some(meta) = chat_meta {
        let linked = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM compose_attempt_link WHERE chat_request_id=?1
                         AND run_id=?2 AND dispatch_request_id=?3)",
                rusqlite::params![meta.chat_request_id, run.id, req.request_id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(db_err)?;
        if !linked
            || run.chat_id.as_deref() != Some(meta.chat_id)
            || run.message_id.as_deref() != Some(meta.message_id)
            || run.harness_id.as_deref() != Some(meta.harness_id)
        {
            return Err(request_mismatch());
        }
    }
    let grant = store::grant(tx, &run.grant_id)
        .map_err(db_err)?
        .ok_or_else(hidden)?;
    if grant.revoked {
        return Err(withdrawn("许可已撤回，不返回旧提交结果。"));
    }
    Ok(Submission::Replay(SubmitView {
        run: run_to_public(&run),
        replayed: true,
    }))
}
