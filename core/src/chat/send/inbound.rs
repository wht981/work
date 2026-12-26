use super::RegisterInbound;
use crate::chat::store::Dedup;
use crate::chat::{
    begin_immediate, dedup_ids, err, iso8601, need_write, non_empty, persist_err, principal_key,
    store, Chat, ChatAuth, ChatExecutionPort, ChatHarnessPort, ChatResult,
};
use handoff::api::code;
use rusqlite::{params, OptionalExtension};

impl<H: ChatHarnessPort, E: ChatExecutionPort> Chat<'_, H, E> {
    /// 可信接入登记原生/机器人回复。user 来源只能由 SaveMessage 经绑定
    /// 作者写入；bot/native 须带来源证据。按 (chatId, sourceRef) 去重：
    /// 同事件同内容幂等返回旧消息；同事件异内容隔离留痕并拒绝；归档拒绝。
    pub fn register_inbound(
        &mut self,
        auth: &ChatAuth,
        req: &RegisterInbound,
    ) -> ChatResult<crate::chat::actions::SaveMessageResult> {
        const ACTION: &str = "RegisterInbound";
        need_write(auth)?;
        non_empty(&req.request_id, "requestId", ACTION)?;
        non_empty(&req.chat_id, "chatId", ACTION)?;
        if !matches!(req.source.as_str(), "bot" | "native" | "local") {
            return Err(err(
                code::INVALID,
                format!("入站登记不接受来源 {}。", req.source),
                Some(ACTION.to_string()),
                &["用户原话走 SaveMessage"],
            ));
        }
        if matches!(req.source.as_str(), "bot" | "native")
            && req.source_ref.as_deref().unwrap_or("").is_empty()
        {
            return Err(err(
                code::INVALID,
                "原生回复须有来源证据。",
                Some(ACTION.to_string()),
                &["按描述符修正报文"],
            ));
        }
        let principal = principal_key(auth);
        let input = serde_json::to_string(req).map_err(persist_err)?;
        let now = iso8601(self.harness.now());
        let tx = begin_immediate(self.db)?;
        if let Dedup::Replay(json) =
            store::dedup_check(&tx, &req.request_id, &principal, ACTION, &input)?
        {
            return serde_json::from_str(&json).map_err(persist_err);
        }
        let chat = store::get_chat(&tx, &req.chat_id)?
            .ok_or_else(|| crate::chat::actions::missing_target(ACTION, "chatId"))?;
        if chat.state != "active" {
            return Err(err(
                code::INVALID,
                "对话已归档，先恢复再登记。",
                Some(ACTION.to_string()),
                &["恢复对话", "保留原消息"],
            ));
        }
        let reference_ids = dedup_ids(&req.reference_ids);
        // 按来源事件去重：同内容幂等返回旧消息；异内容隔离留痕并拒绝。
        if let Some(source_ref) = &req.source_ref {
            let existing: Option<String> = tx
                .query_row(
                    "SELECT id FROM chat_messages WHERE chat_id=? AND source_ref=?",
                    params![chat.id, source_ref],
                    |r| r.get(0),
                )
                .optional()
                .map_err(persist_err)?;
            if let Some(id) = existing {
                let message = store::get_message(&tx, &id)?.expect("row exists");
                let same = message.source == req.source
                    && message.author_id == req.author_id
                    && message.source_run_id == req.source_run_id
                    && message.text == req.text
                    && message.reference_ids == reference_ids;
                if same {
                    let result = crate::chat::actions::SaveMessageResult {
                        message,
                        chat_revision: chat.revision,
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
                    return Ok(result);
                }
                let mut diffs = Vec::new();
                if message.source != req.source {
                    diffs.push("source");
                }
                if message.author_id != req.author_id {
                    diffs.push("authorId");
                }
                if message.source_run_id != req.source_run_id {
                    diffs.push("sourceRunId");
                }
                if message.text != req.text {
                    diffs.push("text");
                }
                if message.reference_ids != reference_ids {
                    diffs.push("referenceIds");
                }
                // R3: 同一 requestId 的同一入站冲突重试不重复留痕。
                tx.execute(
                    "INSERT INTO chat_inbound_conflicts(chat_id,source_ref,existing_message_id,request_id,detail,created_at)
                     SELECT ?1,?2,?3,?4,?5,?6 WHERE NOT EXISTS (
                         SELECT 1 FROM chat_inbound_conflicts WHERE request_id=?4 AND chat_id=?1 AND source_ref=?2
                     )",
                    params![
                        chat.id,
                        source_ref,
                        id,
                        req.request_id,
                        diffs.join(","),
                        now
                    ],
                )
                .map_err(persist_err)?;
                tx.commit().map_err(persist_err)?;
                return Err(err(
                    code::TARGET_MISMATCH,
                    "来源事件已登记不同内容，已隔离待核，不覆盖原消息。",
                    Some(ACTION.to_string()),
                    &["按原事件核对", "不覆盖已登记消息"],
                ));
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
            "INSERT INTO chat_messages VALUES(?,?,1,?,?,?,?,?,?,?,NULL,NULL,?)",
            params![
                id,
                chat.id,
                sequence,
                req.source,
                req.author_id,
                req.source_run_id,
                req.source_ref,
                req.text,
                serde_json::to_string(&reference_ids).map_err(persist_err)?,
                now
            ],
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
        let result = crate::chat::actions::SaveMessageResult {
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
}
