use super::access::{begin, db_err, hidden, invalid, require_perm, target_mismatch, visible_run};
use super::request::replay_id;
use super::{store, DispatchCaller, ReadRunView, RunContext};
use handoff::api::execution::{ReadRun, Run};
use handoff::api::ApiError;

pub(super) fn run_to_public(row: &store::RunRow) -> Run {
    Run {
        id: row.id.clone(),
        request_id: row.request_id.clone(),
        revision: row.revision,
        state: row.state.clone(),
        actor_id: row.actor_id.clone(),
        scope_id: row.scope_id.clone(),
        grant_id: row.grant_id.clone(),
        target_version: row.target_version.clone(),
        origin_id: row.origin_id.clone(),
        message_id: row.message_id.clone(),
        chat_id: row.chat_id.clone(),
        session_id: row.session_id.clone(),
        harness_id: row.harness_id.clone(),
        bot_id: row.bot_id.clone(),
        parent_run_id: row.parent_run_id.clone(),
        retry_of: row.retry_of.clone(),
        delivery_ids: row.delivery_ids.clone(),
        native_run_id: row.native_run_id.clone(),
        checked_at: row.checked_at.clone(),
    }
}

impl<P, W> crate::Core<P, W> {
    /// Trusted seam for #71/#74: freeze the direct parent/retry reference of
    /// an already registered run. No public action accepts parentRunId or
    /// retryOf; forged origins from page text never enter the facts.
    pub fn execution_link_run_origin(
        &self,
        child_run_id: &str,
        parent_run_id: &str,
        retry_of: Option<&str>,
    ) -> Result<(), ApiError> {
        if child_run_id.trim().is_empty() || parent_run_id.trim().is_empty() {
            return Err(invalid("子尝试与直接来源尝试标识必须非空。"));
        }
        if child_run_id == parent_run_id {
            return Err(target_mismatch("尝试不能作为自己的直接来源。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let child = store::run(&tx, child_run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let parent = store::run(&tx, parent_run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if child.source_id != parent.source_id
            || child.account_id != parent.account_id
            || child.profile_id != parent.profile_id
        {
            return Err(target_mismatch("来源尝试必须属于同一来源、账户与档案。"));
        }
        let effective_retry = match retry_of {
            Some(retry) => {
                if retry == child_run_id {
                    return Err(target_mismatch("重试出处不能指向自身。"));
                }
                let r = store::run(&tx, retry)
                    .map_err(db_err)?
                    .ok_or_else(|| target_mismatch("重试出处不存在。"))?;
                if r.source_id != child.source_id
                    || r.account_id != child.account_id
                    || r.profile_id != child.profile_id
                {
                    return Err(target_mismatch("重试出处必须属于同一来源、账户与档案。"));
                }
                Some(retry.to_string())
            }
            None => child.retry_of.clone(),
        };
        if let Some(existing) = child.retry_of.as_deref() {
            if effective_retry.as_deref() != Some(existing) {
                return Err(target_mismatch("已冻结的重试出处不可改写。"));
            }
        }
        if let Some(existing) = child.parent_run_id.as_deref() {
            if existing != parent_run_id {
                return Err(target_mismatch("子尝试已绑定另一个直接来源。"));
            }
        }
        // Cycle checks on both parent and retry chains.
        let mut cursor = Some(parent_run_id.to_string());
        for _ in 0..10_000 {
            let Some(id) = cursor else { break };
            if id == child_run_id {
                return Err(target_mismatch("父子来源链成环，拒绝绑定。"));
            }
            let next = store::run(&tx, &id)
                .map_err(db_err)?
                .and_then(|r| r.parent_run_id);
            cursor = next;
        }
        if let Some(retry) = effective_retry.as_deref() {
            let mut cursor = Some(retry.to_string());
            for _ in 0..10_000 {
                let Some(id) = cursor else { break };
                if id == child_run_id {
                    return Err(target_mismatch("重试出处链成环，拒绝绑定。"));
                }
                let next = store::run(&tx, &id)
                    .map_err(db_err)?
                    .and_then(|r| r.retry_of);
                cursor = next;
            }
        }
        if child.parent_run_id.as_deref() == Some(parent_run_id)
            && child.retry_of == effective_retry
        {
            tx.commit().map_err(db_err)?;
            return Ok(());
        }
        store::run_link_origin(&tx, child_run_id, parent_run_id, effective_retry.as_deref())
            .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// Trusted seam (#74): bind NULL provenance fields once from verified
    /// chat/harness facts. Never rebinds a populated field to another value.
    pub fn execution_bind_run_context(
        &self,
        run_id: &str,
        context: &RunContext,
    ) -> Result<Run, ApiError> {
        for value in [
            &context.chat_id,
            &context.message_id,
            &context.session_id,
            &context.harness_id,
            &context.bot_id,
        ]
        .into_iter()
        .flatten()
        {
            if value.trim().is_empty() {
                return Err(invalid("Run 上下文标识必须非空。"));
            }
        }
        if context
            .delivery_ids
            .as_ref()
            .is_some_and(|ids| ids.iter().any(|id| id.trim().is_empty()))
        {
            return Err(invalid("Run deliveryIds 必须为非空引用。"));
        }
        let tx = begin(&self.db)?;
        store::ensure(&tx).map_err(db_err)?;
        let run = store::run(&tx, run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        fn merge(
            field: &str,
            current: &Option<String>,
            incoming: &Option<String>,
        ) -> Result<Option<String>, ApiError> {
            match (current.as_deref(), incoming.as_deref()) {
                (Some(old), Some(new)) if old != new => Err(target_mismatch(format!(
                    "Run {field} 已绑定其他来源，不可二次改绑。"
                ))),
                (Some(old), _) => Ok(Some(old.to_string())),
                (None, Some(new)) => Ok(Some(new.to_string())),
                (None, None) => Ok(None),
            }
        }
        let chat_id = merge("chatId", &run.chat_id, &context.chat_id)?;
        let message_id = merge("messageId", &run.message_id, &context.message_id)?;
        let session_id = merge("sessionId", &run.session_id, &context.session_id)?;
        let harness_id = merge("harnessId", &run.harness_id, &context.harness_id)?;
        let bot_id = merge("botId", &run.bot_id, &context.bot_id)?;
        if run.action == "chat.send" && bot_id != run.bot_id {
            return Err(target_mismatch("已登记的普通对话不能追加 Bot 归属。"));
        }
        let delivery_ids = match (&run.delivery_ids, &context.delivery_ids) {
            (Some(old), Some(new)) if old != new => {
                return Err(target_mismatch(
                    "Run deliveryIds 已绑定其他来源，不可二次改绑。",
                ));
            }
            (Some(old), _) => Some(old.clone()),
            (None, Some(new)) => Some(new.clone()),
            (None, None) => None,
        };
        tx.execute(
            "UPDATE dispatch_run SET chat_id=?2, message_id=?3, session_id=?4, harness_id=?5, bot_id=?6, delivery_ids=?7 WHERE id=?1",
            rusqlite::params![
                run_id,
                chat_id,
                message_id,
                session_id,
                harness_id,
                bot_id,
                delivery_ids.as_ref().map(serde_json::to_string).transpose().map_err(db_err)?,
            ],
        )
        .map_err(db_err)?;
        let updated = store::run(&tx, run_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        tx.commit().map_err(db_err)?;
        Ok(run_to_public(&updated))
    }

    /// ReadRun (read/read). Local only; no external effect.
    pub fn execution_read_run(
        &self,
        caller: &DispatchCaller,
        req: &ReadRun,
    ) -> Result<ReadRunView, ApiError> {
        require_perm(caller, "read")?;
        store::ensure(&self.db).map_err(db_err)?;
        let selectors = [
            req.request_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            req.run_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            req.message_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        ];

        let visible = |run: &store::RunRow| visible_run(caller, run);
        let (selector, rows) = match selectors {
            [Some(id), None, None] => (
                "requestId",
                self.run_by_request(caller, id)?
                    .into_iter()
                    .collect::<Vec<_>>(),
            ),
            [None, Some(id), None] => {
                let mut rows = Vec::new();
                if let Some(run) = store::run(&self.db, id).map_err(db_err)?.filter(visible) {
                    rows.push(run);
                    rows.extend(
                        store::followup_runs(&self.db, id)
                            .map_err(db_err)?
                            .into_iter()
                            .filter(visible),
                    );
                }
                ("runId", rows)
            }
            [None, None, Some(id)] => (
                "messageId",
                store::runs_by_message(&self.db, id)
                    .map_err(db_err)?
                    .into_iter()
                    .filter(visible)
                    .collect(),
            ),
            _ => return Err(invalid("ReadRun 需要 requestId、runId、messageId 三选一。")),
        };
        let allowed = vec!["ReadRun".to_string(), "ReadExecutionScope".to_string()];
        let missing = if rows.is_empty() {
            vec![selector.to_string()]
        } else {
            Vec::new()
        };
        Ok(ReadRunView {
            runs: rows.iter().map(run_to_public).collect(),
            missing,
            allowed,
        })
    }

    fn run_by_request(
        &self,
        caller: &DispatchCaller,
        id: &str,
    ) -> Result<Option<store::RunRow>, ApiError> {
        let Some(row) = store::request(&self.db, id).map_err(db_err)? else {
            return Ok(None);
        };
        let same_subject = row.source_id == caller.source_id
            && row.account_id == caller.account_id
            && row.profile_id == caller.profile_id
            && (caller.manager || row.actor_id == caller.actor_id);
        if !same_subject || row.action != "SubmitRun" || row.outcome == "pending" {
            return Ok(None);
        }
        let Ok(run_id) = replay_id(&row.outcome) else {
            return Ok(None);
        };
        Ok(store::run(&self.db, &run_id)
            .map_err(db_err)?
            .filter(|run| visible_run(caller, run)))
    }
}
