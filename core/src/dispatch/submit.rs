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

pub(super) enum Submission {
    Replay(SubmitView),
    Registered {
        now_ms: i64,
        acquire: AcquireRequest,
    },
}

impl<P, W> crate::Core<P, W> {
    pub(super) fn register_attempt(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &SubmitRun,
        chat_meta: Option<&ChatRunLinkMeta<'_>>,
    ) -> Result<Submission, ApiError> {
        let now_ms = parse_now(now)?;
        if caller.manager {
            return Err(not_permitted("manager 不能代他人执行提交。"));
        }
        require_perm(caller, "execute")?;
        if req.request_id.trim().is_empty() {
            return Err(invalid("requestId 必须非空。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let scope = store::scope(&tx, &req.scope_id)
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
        // Permission checks ran first; now the ledger can replay safely.
        match check_request(&tx, &req.request_id, "SubmitRun", caller, &params)? {
            Dedup::None => {}
            Dedup::Pending => return Err(uncertain("上次同标识提交状态不明，不重复派发。")),
            Dedup::Replay(outcome) => {
                let id = replay_id(&outcome)?;
                let run = store::run(&tx, &id).map_err(db_err)?.ok_or_else(hidden)?;
                if !visible_run(caller, &run) {
                    return Err(hidden());
                }
                let grant = store::grant(&tx, &run.grant_id)
                    .map_err(db_err)?
                    .ok_or_else(hidden)?;
                if grant.revoked {
                    return Err(withdrawn("许可已撤回，不返回旧提交结果。"));
                }
                tx.commit().map_err(db_err)?;
                return Ok(Submission::Replay(SubmitView {
                    run: run_to_public(&run),
                    replayed: true,
                }));
            }
        }
        let spend = self.spend_for_attempt(
            &tx,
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
            chat_id: chat_meta.map(|m| m.chat_id.to_string()),
            session_id: None,
            harness_id: chat_meta.map(|m| m.harness_id.to_string()),
            bot_id: None,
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
        store::run_insert(&tx, &run).map_err(db_err)?;
        if let Some(meta) = chat_meta {
            link_chat(&tx, meta, &run)?;
        }
        emit_run_changed(&tx, now, &run.id, RUN_UNKNOWN, None, 1)?;
        insert_request(
            &tx,
            &req.request_id,
            "SubmitRun",
            caller,
            &params,
            &ok_outcome("run", &run.id),
        )?;
        tx.commit().map_err(db_err)?;

        // External phase: the transaction is committed, so a crash from here
        // on can only recover through the unknown attempt.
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

        Ok(Submission::Registered { now_ms, acquire })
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
