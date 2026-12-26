use super::{missing_target, replay, stale, ChangeChatResult, CreateChatResult};
use crate::chat::store::Dedup;
use crate::chat::{
    begin_immediate, dedup_ids, err, iso8601, need_dispose, need_write, non_empty, persist_err,
    principal_key, store, Chat, ChatAuth, ChatExecutionPort, ChatHarnessPort, ChatResult,
};
use handoff::api::chat::{ChangeChat, CreateChat};
use handoff::api::code;
use rusqlite::{params, OptionalExtension};

impl<H: ChatHarnessPort, E: ChatExecutionPort> Chat<'_, H, E> {
    pub fn create_chat(
        &mut self,
        auth: &ChatAuth,
        req: &CreateChat,
    ) -> ChatResult<CreateChatResult> {
        const ACTION: &str = "CreateChat";
        need_write(auth)?;
        non_empty(&req.request_id, "requestId", ACTION)?;
        let principal = principal_key(auth);
        let input = serde_json::to_string(req).map_err(persist_err)?;
        let now = iso8601(self.now());
        let tx = begin_immediate(self.db)?;
        if let Dedup::Replay(json) =
            store::dedup_check(&tx, &req.request_id, &principal, ACTION, &input)?
        {
            return replay(&json);
        }
        // 分叉四元组成组存在：源 Chat、预期源修订、截止消息及其修订。
        let fork_fields = (
            &req.source_chat_id,
            &req.cutoff_message_id,
            req.cutoff_revision,
        );
        if req.source_chat_id.is_some() != req.cutoff_message_id.is_some()
            || req.source_chat_id.is_some() != req.cutoff_revision.is_some()
            || req.source_chat_id.is_some() != req.expected_revision.is_some()
        {
            return Err(err(
                code::INVALID,
                "分叉须同时携带源 Chat、预期源修订、截止消息及其修订。",
                Some(ACTION.to_string()),
                &["补齐分叉来源字段", "或直接空建"],
            ));
        }
        if let (Some(source_id), Some(cutoff_id), Some(cutoff_rev), Some(expected)) = (
            fork_fields.0,
            fork_fields.1,
            fork_fields.2,
            req.expected_revision,
        ) {
            let source = store::get_chat(&tx, source_id)?
                .ok_or_else(|| missing_target(ACTION, "sourceChatId"))?;
            if source.revision != expected {
                return Err(stale(ACTION, "预期源修订"));
            }
            let cutoff = store::get_message(&tx, cutoff_id)?
                .ok_or_else(|| missing_target(ACTION, "cutoffMessageId"))?;
            if cutoff.chat_id != source.id {
                return Err(err(
                    code::TARGET_MISMATCH,
                    "截止消息不属于源对话。",
                    Some(ACTION.to_string()),
                    &["重读当前目标", "澄清后重选"],
                ));
            }
            if cutoff.revision != cutoff_rev {
                return Err(stale(ACTION, "截止消息修订"));
            }
        }
        let id = store::next_id(&tx, "chat")?;
        tx.execute(
            "INSERT INTO chat_chats VALUES(?,1,?, 'active', 0, NULL, NULL, ?, ?, ?, ?)",
            params![
                id,
                req.title,
                req.source_chat_id,
                req.cutoff_message_id,
                req.cutoff_revision,
                now
            ],
        )
        .map_err(persist_err)?;
        // 分叉批准范围内的引用：Chat 对象无对应字段，记入侧表供 #74 核对。
        for (i, reference) in dedup_ids(&req.reference_ids).iter().enumerate() {
            tx.execute(
                "INSERT INTO chat_fork_refs VALUES(?,?,?)",
                params![id, i as i64 + 1, reference],
            )
            .map_err(persist_err)?;
        }
        let change = if req.source_chat_id.is_some() {
            "fork"
        } else {
            "create"
        };
        store::event(
            &tx,
            "ChatChanged",
            &id,
            1,
            Some(change),
            None,
            None,
            None,
            None,
        )?;
        let chat = store::get_chat(&tx, &id)?.expect("just inserted");
        let result = CreateChatResult { chat };
        store::dedup_record(
            &tx,
            &req.request_id,
            &principal,
            ACTION,
            &input,
            &serde_json::to_string(&result).map_err(persist_err)?,
        )?;
        tx.commit().map_err(persist_err)?;
        Ok(result)
    }

    pub(super) fn impact_digest(
        db: &rusqlite::Connection,
        chat_id: &str,
    ) -> ChatResult<(String, i64, i64, i64, i64, i64)> {
        let row = |sql: &str| {
            db.query_row(sql, [chat_id], |r| r.get::<_, i64>(0))
                .map_err(persist_err)
        };
        let messages = row("SELECT count(*) FROM chat_messages WHERE chat_id=?")?;
        let checkpoints = row("SELECT count(*) FROM chat_checkpoints WHERE chat_id=?")?;
        let targets = row("SELECT count(*) FROM chat_targets WHERE chat_id=?")?;
        let in_flight = row(
            "SELECT count(*) FROM chat_attempts WHERE chat_id=? AND state IN ('unknown','accepted')",
        )?;
        let draft_revision = store::get_draft_by_chat(db, chat_id)?
            .map(|d| d.revision)
            .unwrap_or(0);
        let chat_revision = store::get_chat(db, chat_id)?
            .map(|c| c.revision)
            .unwrap_or(0);
        let digest = serde_json::to_string(&(
            messages,
            checkpoints,
            targets,
            in_flight,
            draft_revision,
            chat_revision,
        ))
        .map_err(persist_err)?;
        Ok((
            digest,
            messages,
            checkpoints,
            targets,
            in_flight,
            draft_revision,
        ))
    }

    pub fn change_chat(
        &mut self,
        auth: &ChatAuth,
        req: &ChangeChat,
    ) -> ChatResult<ChangeChatResult> {
        const ACTION: &str = "ChangeChat";
        need_write(auth)?;
        // R1: delete 的处置权限先于去重/缓存重放核对；撤 dispose 后重放不得返回缓存成功。
        if req.change == "delete" {
            need_dispose(auth)?;
        }
        non_empty(&req.request_id, "requestId", ACTION)?;
        non_empty(&req.chat_id, "chatId", ACTION)?;
        let principal = principal_key(auth);
        let input = serde_json::to_string(req).map_err(persist_err)?;
        let now = iso8601(self.now());
        let tx = begin_immediate(self.db)?;
        if let Dedup::Replay(json) =
            store::dedup_check(&tx, &req.request_id, &principal, ACTION, &input)?
        {
            return replay(&json);
        }
        let chat =
            store::get_chat(&tx, &req.chat_id)?.ok_or_else(|| missing_target(ACTION, "chatId"))?;
        if chat.revision != req.expected_revision {
            return Err(stale(ACTION, "预期修订"));
        }
        if !matches!(req.change.as_str(), "archive" | "restore" | "delete") {
            return Err(err(
                code::INVALID,
                format!("未知变更类别 {}。", req.change),
                Some(ACTION.to_string()),
                &["按描述符修正报文"],
            ));
        }
        let mut result_chat = None;
        let mut delete_receipt = None;
        match req.change.as_str() {
            "archive" | "restore" => {
                let want = if req.change == "archive" {
                    "active"
                } else {
                    "archived"
                };
                if chat.state != want {
                    return Err(err(
                        code::INVALID,
                        format!("当前状态 {} 不能执行 {}。", chat.state, req.change),
                        Some(ACTION.to_string()),
                        &["重读本地状态"],
                    ));
                }
                let new_state = if req.change == "archive" {
                    "archived"
                } else {
                    "active"
                };
                let revision = chat.revision + 1;
                tx.execute(
                    "UPDATE chat_chats SET state=?, revision=?, updated_at=? WHERE id=?",
                    params![new_state, revision, now, chat.id],
                )
                .map_err(persist_err)?;
                store::event(
                    &tx,
                    "ChatChanged",
                    &chat.id,
                    revision,
                    Some(req.change.as_str()),
                    None,
                    None,
                    None,
                    None,
                )?;
                result_chat = store::get_chat(&tx, &chat.id)?;
            }
            "delete" => {
                // 删除还需独立处置权限。
                need_dispose(auth)?;
                // 删除须本人确认有效 impactId；影响有变化或在途运行未结拒绝。
                let impact_id = req
                    .impact_id
                    .as_deref()
                    .ok_or_else(|| missing_target(ACTION, "impactId"))?;
                let impact: Option<(String, String)> = tx
                    .query_row(
                        "SELECT chat_id,digest FROM chat_impacts WHERE id=?",
                        [impact_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(persist_err)?;
                let (impact_chat, digest) =
                    impact.ok_or_else(|| missing_target(ACTION, "impactId"))?;
                if impact_chat != chat.id {
                    return Err(err(
                        code::TARGET_MISMATCH,
                        "删除影响预览不属于该对话。",
                        Some(ACTION.to_string()),
                        &["重读当前目标"],
                    ));
                }
                let (current, _, _, _, in_flight, _) = Self::impact_digest(&tx, &chat.id)?;
                if current != digest {
                    return Err(stale(ACTION, "删除影响"));
                }
                if in_flight > 0 {
                    return Err(err(
                        code::WRITE_LOCK_HELD,
                        "仍有在途尝试未结，不能删除。",
                        Some(ACTION.to_string()),
                        &["等待或另选目标", "不重发"],
                    ));
                }
                tx.execute(
                    "DELETE FROM chat_corrections WHERE message_id IN
                     (SELECT id FROM chat_messages WHERE chat_id=?)",
                    [&chat.id],
                )
                .map_err(persist_err)?;
                for table in [
                    "chat_messages",
                    "chat_checkpoints",
                    "chat_drafts",
                    "chat_targets",
                    "chat_catalog",
                    "chat_selection",
                    "chat_attempts",
                    "chat_impacts",
                    "chat_fork_refs",
                    "chat_inbound_conflicts",
                ] {
                    tx.execute(&format!("DELETE FROM {table} WHERE chat_id=?"), [&chat.id])
                        .map_err(persist_err)?;
                }
                tx.execute("DELETE FROM chat_chats WHERE id=?", [&chat.id])
                    .map_err(persist_err)?;
                // 旧 id 永不复用：id 由计数器分配，另留墓碑记录删除事实。
                tx.execute(
                    "INSERT INTO chat_tombstones VALUES(?,?)",
                    params![chat.id, now],
                )
                .map_err(persist_err)?;
                store::event(
                    &tx,
                    "ChatChanged",
                    &chat.id,
                    chat.revision + 1,
                    Some("delete"),
                    None,
                    None,
                    None,
                    None,
                )?;
                delete_receipt = Some(store::next_id(&tx, "del")?);
            }
            _ => unreachable!(),
        }
        let result = ChangeChatResult {
            chat: result_chat,
            delete_receipt,
        };
        store::dedup_record(
            &tx,
            &req.request_id,
            &principal,
            ACTION,
            &input,
            &serde_json::to_string(&result).map_err(persist_err)?,
        )?;
        tx.commit().map_err(persist_err)?;
        Ok(result)
    }
}
