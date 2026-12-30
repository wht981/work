use super::{missing_target, replay, stale, CorrectMessageTargetResult, SaveMessageResult};
use crate::chat::store::Dedup;
use crate::chat::{
    begin_immediate, dedup_ids, err, iso8601, need_write, non_empty, persist_err, principal_key,
    store, Chat, ChatAuth, ChatExecutionPort, ChatHarnessPort, ChatResult,
};
use handoff::api::chat::{CorrectMessageTarget, SaveMessage};
use handoff::api::code;
use rusqlite::params;

impl<H: ChatHarnessPort, E: ChatExecutionPort> Chat<'_, H, E> {
    pub fn save_message(
        &mut self,
        auth: &ChatAuth,
        req: &SaveMessage,
    ) -> ChatResult<SaveMessageResult> {
        const ACTION: &str = "SaveMessage";
        need_write(auth)?;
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
        if chat.state != "active" {
            return Err(err(
                code::INVALID,
                "对话已归档，先恢复再发言。",
                Some(ACTION.to_string()),
                &["恢复对话", "保留草稿并提示纠正"],
            ));
        }
        if chat.revision != req.expected_revision {
            return Err(stale(ACTION, "预期修订"));
        }
        let reference_ids = dedup_ids(&req.reference_ids);
        if req.text.is_empty() && reference_ids.is_empty() {
            return Err(err(
                code::INVALID,
                "须保存非空原话或明确引用。",
                Some(ACTION.to_string()),
                &["按描述符修正报文"],
            ));
        }
        // 目标：显式 targetId 或当前选择；冻结当时 routeId。
        let mut route_id = None;
        let target_id = req.target_id.clone().or(chat.target_id.clone());
        if let Some(target_id) = &target_id {
            let target = store::get_target(&tx, target_id)?
                .ok_or_else(|| missing_target(ACTION, "targetId"))?;
            // 显式覆盖普通目标仍按原规则处理。涉及 Bot 的变化只能先明确选择。
            let overrides_bot = chat.target_id.as_ref() != Some(target_id)
                && (target.bot_id.is_some()
                    || super::targets::current_target(&tx, &chat)?
                        .is_some_and(|t| t.bot_id.is_some()));
            if overrides_bot {
                return Err(err(
                    code::TARGET_MISMATCH,
                    "Bot 或版本与当前选择不一致，请先确认下一条的目标。",
                    Some(ACTION.into()),
                    &["重新选择", "保留草稿"],
                ));
            }
            if target.chat_id != chat.id {
                return Err(err(
                    code::TARGET_MISMATCH,
                    "目标不属于该对话。",
                    Some(ACTION.to_string()),
                    &["重读当前目标", "澄清后重选"],
                ));
            }
            route_id = Some(target.route_id);
        }
        // 来自已保存稿：核对原文与引用。
        if let Some(draft_revision) = req.draft_revision {
            match store::draft_revision_content(&tx, &chat.id, draft_revision)? {
                Some((text, refs)) if text == req.text && refs == reference_ids => {}
                _ => return Err(stale(ACTION, "草稿修订内容")),
            }
        }
        let id = store::next_id(&tx, "msg")?;
        let sequence: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(sequence),0)+1 FROM chat_messages WHERE chat_id=?",
                [&chat.id],
                |r| r.get(0),
            )
            .map_err(persist_err)?;
        tx.execute(
            "INSERT INTO chat_messages VALUES(?,?,1,?,?,NULL,NULL,NULL,?,?,?,?,?)",
            params![
                id,
                chat.id,
                sequence,
                "user",
                req.text,
                serde_json::to_string(&reference_ids).map_err(persist_err)?,
                target_id,
                route_id,
                now
            ],
        )
        .map_err(persist_err)?;
        // 作者由受信宿主绑定。
        tx.execute(
            "UPDATE chat_messages SET author_id=? WHERE id=?",
            params![auth.actor, id],
        )
        .map_err(persist_err)?;
        let revision = chat.revision + 1;
        tx.execute(
            "UPDATE chat_chats SET revision=?, updated_at=? WHERE id=?",
            params![revision, now, chat.id],
        )
        .map_err(persist_err)?;
        store::event(
            &tx,
            "ChatChanged",
            &chat.id,
            revision,
            Some("message"),
            None,
            None,
            None,
            None,
        )?;
        store::event(
            &tx,
            "MessageSaved",
            &chat.id,
            1,
            None,
            Some(&id),
            None,
            None,
            None,
        )?;
        let message = store::get_message(&tx, &id)?.expect("just inserted");
        let result = SaveMessageResult {
            message,
            chat_revision: revision,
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

    pub fn correct_message_target(
        &mut self,
        auth: &ChatAuth,
        req: &CorrectMessageTarget,
    ) -> ChatResult<CorrectMessageTargetResult> {
        const ACTION: &str = "CorrectMessageTarget";
        need_write(auth)?;
        non_empty(&req.request_id, "requestId", ACTION)?;
        non_empty(&req.chat_id, "chatId", ACTION)?;
        non_empty(&req.message_id, "messageId", ACTION)?;
        non_empty(&req.target_id, "targetId", ACTION)?;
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
        let message = store::get_message(&tx, &req.message_id)?
            .ok_or_else(|| missing_target(ACTION, "messageId"))?;
        if message.chat_id != chat.id {
            return Err(err(
                code::TARGET_MISMATCH,
                "消息不属于该对话。",
                Some(ACTION.to_string()),
                &["重读当前目标"],
            ));
        }
        if message.revision != req.expected_revision {
            return Err(stale(ACTION, "预期消息修订"));
        }
        let target = store::get_target(&tx, &req.target_id)?
            .ok_or_else(|| missing_target(ACTION, "targetId"))?;
        if target.chat_id != chat.id {
            return Err(err(
                code::TARGET_MISMATCH,
                "目标不属于该对话。",
                Some(ACTION.to_string()),
                &["重读当前目标", "澄清后重选"],
            ));
        }
        // 纠正只追加关联修订 targetId：原话、当时 routeId、引用、时间与
        // 旧修订不变，不重发、不换默认目标。
        let revision = message.revision + 1;
        tx.execute(
            "INSERT INTO chat_corrections VALUES(?,?,?,?)",
            params![message.id, revision, req.target_id, req.request_id],
        )
        .map_err(persist_err)?;
        tx.execute(
            "UPDATE chat_messages SET revision=?, target_id=? WHERE id=?",
            params![revision, req.target_id, message.id],
        )
        .map_err(persist_err)?;
        let chat_revision = chat.revision + 1;
        tx.execute(
            "UPDATE chat_chats SET revision=?, updated_at=? WHERE id=?",
            params![chat_revision, now, chat.id],
        )
        .map_err(persist_err)?;
        store::event(
            &tx,
            "ChatChanged",
            &chat.id,
            chat_revision,
            Some("correct"),
            None,
            None,
            None,
            None,
        )?;
        store::event(
            &tx,
            "MessageSaved",
            &chat.id,
            revision,
            None,
            Some(&message.id),
            None,
            None,
            None,
        )?;
        let message = store::get_message(&tx, &message.id)?.expect("just updated");
        let result = CorrectMessageTargetResult { message };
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
