use super::{
    missing_target, ChatListPage, CorrectionView, DeleteImpact, MessageDetail, MessagePage,
    ReadChatResult, RestoreView, TargetPreview,
};
use crate::chat::catalog::{Identity, Models};
use crate::chat::{
    err, iso8601, need_read, persist_err, store, AttemptView, Chat, ChatAuth, ChatExecutionPort,
    ChatHarnessPort, ChatResult, MaterialState,
};
use handoff::api::chat::ReadChat;
use handoff::api::code;
use handoff::api::events::Cursor;
use rusqlite::{params, OptionalExtension};

/// 分页游标有效期（逻辑秒），过期后调用方重取快照。
const CURSOR_TTL: i64 = 3600;

impl<H: ChatHarnessPort, E: ChatExecutionPort> Chat<'_, H, E> {
    /// ReadChat：list / targets / messages / detail / checkpoints / restore /
    /// impact 七个视图，全部只读本地（targets/impact/游标的派生行登记属
    /// 「read 效应改变视图派生状态」，与 events 域同类，不产生业务事实）。
    pub fn read_chat(&self, auth: &ChatAuth, req: &ReadChat) -> ChatResult<ReadChatResult> {
        const ACTION: &str = "ReadChat";
        need_read(auth)?;
        let limit = req.limit.unwrap_or(30);
        if !(1..=100).contains(&limit) {
            return Err(err(
                code::INVALID,
                "分页 limit 须在 1–100。",
                Some(ACTION.to_string()),
                &["按描述符修正报文"],
            ));
        }
        match req.view.as_str() {
            "list" => self.read_list(req, limit),
            "targets" => self.read_targets(auth, req),
            "messages" => self.read_messages(req, limit),
            "detail" => self.read_detail(req),
            "checkpoints" => self.read_checkpoints(req),
            "restore" => self.read_restore(req),
            "impact" => self.read_impact(req),
            other => Err(err(
                code::INVALID,
                format!("未知视图 {other}。"),
                Some(ACTION.to_string()),
                &["按描述符修正报文"],
            )),
        }
    }

    fn load_cursor(&self, cursor_id: &str, kind: &str) -> ChatResult<String> {
        let row: Option<(String, String, i64)> = self
            .db
            .query_row(
                "SELECT kind,position,expires_at FROM chat_cursors WHERE id=?",
                [cursor_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(persist_err)?;
        match row {
            Some((k, position, expires_at)) if k == kind && self.now() < expires_at => Ok(position),
            // 游标与范围不符或已过期：重取快照。
            _ => Err(err(
                code::INVALID,
                "游标与范围不符或已过期，请重取快照。",
                Some("ReadChat".to_string()),
                &["重取快照"],
            )),
        }
    }

    fn make_cursor(&self, kind: &str, position: String) -> ChatResult<Cursor> {
        let id = store::next_id(self.db, "cur")?;
        let expires = self.now() + CURSOR_TTL;
        self.db
            .execute(
                "INSERT INTO chat_cursors VALUES(?,?,?,?)",
                params![id, kind, position, expires],
            )
            .map_err(persist_err)?;
        Ok(Cursor {
            id,
            kind: kind.to_string(),
            expires_at: iso8601(expires),
        })
    }

    /// 按 updatedAt、id 倒序列对话（删除的不出现）。
    fn read_list(&self, req: &ReadChat, limit: i64) -> ChatResult<ReadChatResult> {
        let mut sql = format!("SELECT {} FROM chat_chats", store::CHAT_COLS);
        let mut binds: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(cursor_id) = &req.cursor_id {
            let position = self.load_cursor(cursor_id, "chat-list")?;
            let (updated_at, id): (String, String) =
                serde_json::from_str(&position).map_err(persist_err)?;
            sql.push_str(" WHERE updated_at<? OR (updated_at=? AND id<?)");
            binds.push(updated_at.clone().into());
            binds.push(updated_at.into());
            binds.push(id.into());
        }
        sql.push_str(" ORDER BY updated_at DESC, id DESC LIMIT ?");
        binds.push((limit + 1).into());
        let mut stmt = self.db.prepare(&sql).map_err(persist_err)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(binds), store::row_to_chat)
            .map_err(persist_err)?;
        let mut chats = Vec::new();
        for row in rows {
            chats.push(row.map_err(persist_err)?);
        }
        let mut cursor = None;
        if chats.len() as i64 > limit {
            chats.truncate(limit as usize);
            let last = chats.last().expect("non-empty");
            cursor = Some(self.make_cursor(
                "chat-list",
                serde_json::to_string(&(&last.updated_at, &last.id)).map_err(persist_err)?,
            )?);
        }
        Ok(ReadChatResult::List(ChatListPage { chats, cursor }))
    }

    /// targets 预览：按 routeId 在同 Chat 内解析 SessionRoute（relay
    /// 42-41 已确认归属规则），返回短期候选 id 或缺失项，不写默认值。
    fn read_targets(&self, auth: &ChatAuth, req: &ReadChat) -> ChatResult<ReadChatResult> {
        const ACTION: &str = "ReadChat/targets";
        let chat_id = req
            .chat_id
            .as_deref()
            .ok_or_else(|| missing_target(ACTION, "chatId"))?;
        let route_id = req
            .route_id
            .as_deref()
            .ok_or_else(|| missing_target(ACTION, "routeId"))?;
        let chat = self.chat_or_missing(ACTION, chat_id)?;
        let mut missing = Vec::new();
        let Some(route) = self.harness.route(route_id) else {
            missing.push("routeId".to_string());
            return Ok(ReadChatResult::Targets(TargetPreview {
                target: None,
                missing,
            }));
        };
        if !route.belongs_to(chat_id, route_id) {
            return Err(err(
                code::TARGET_MISMATCH,
                "路由归属与该对话不符。",
                Some(ACTION.to_string()),
                &["重读当前目标", "澄清后重选"],
            ));
        }
        // Bot 两字段成对。
        if req.bot_id.is_some() != req.bot_config_version.is_some()
            || req.bot_id.as_ref().is_some_and(|id| id.trim().is_empty())
            || req.bot_config_version.is_some_and(|version| version <= 0)
        {
            return Err(err(
                code::INVALID,
                "Bot 身份须非空，且与正整数配置版本成对出现。",
                Some(ACTION.to_string()),
                &["按描述符修正报文"],
            ));
        }
        // F5：位置须与路由范围相符。
        if let Some(location) = &req.location_id {
            if !route.locations.contains(location) {
                return Err(err(
                    code::TARGET_MISMATCH,
                    "位置与路由范围不相符。",
                    Some(ACTION.to_string()),
                    &["重读当前目标", "澄清后重选"],
                ));
            }
        }
        let id = store::next_id(self.db, "tgt")?;
        self.db
            .execute(
                "INSERT INTO chat_targets VALUES(?,?,?,?,?,?,?)",
                params![
                    id,
                    chat_id,
                    route_id,
                    req.options_id,
                    req.bot_id,
                    req.bot_config_version,
                    req.location_id
                ],
            )
            .map_err(persist_err)?;
        let selection = store::selection(self.db, chat_id)?;
        let ready: bool = self
            .db
            .prepare(
                "SELECT 1 FROM chat_catalog WHERE chat_id=? AND selection=? AND route_id=? AND generation=? AND complete=1 AND expires_at>?",
            )
            .and_then(|mut s| s.exists(params![chat_id, selection, route_id, route.generation, self.now()]))
            .map_err(persist_err)?;
        // 同一路由的其他版本不能借用当前选择的就绪状态。
        let current = super::targets::current_target(self.db, &chat)?;
        if current.as_ref().and_then(|t| t.bot_id.as_ref()) != req.bot_id.as_ref()
            || current.and_then(|t| t.bot_config_version) != req.bot_config_version
            || !ready
            || !Models::load(self.db, chat_id, selection)?.is_some_and(|models| {
                models.available() && Some(models.identity) == Identity::for_route(&route, auth)
            })
        {
            missing.push("catalog".to_string());
        }
        let target = store::get_target(self.db, &id)?.expect("just inserted");
        Ok(ReadChatResult::Targets(TargetPreview {
            target: Some(target),
            missing,
        }))
    }

    /// messages 按 sequence 正序分页，缺号不补造。
    fn read_messages(&self, req: &ReadChat, limit: i64) -> ChatResult<ReadChatResult> {
        const ACTION: &str = "ReadChat/messages";
        let chat_id = req
            .chat_id
            .as_deref()
            .ok_or_else(|| missing_target(ACTION, "chatId"))?;
        self.chat_or_missing(ACTION, chat_id)?;
        let mut after = 0i64;
        if let Some(cursor_id) = &req.cursor_id {
            let position = self.load_cursor(cursor_id, "chat-messages")?;
            let (cursor_chat, sequence): (String, i64) =
                serde_json::from_str(&position).map_err(persist_err)?;
            if cursor_chat != chat_id {
                return Err(err(
                    code::INVALID,
                    "游标与范围不符，请重取快照。",
                    Some(ACTION.to_string()),
                    &["重取快照"],
                ));
            }
            after = sequence;
        }
        let mut stmt = self
            .db
            .prepare(&format!(
                "SELECT {} FROM chat_messages WHERE chat_id=? AND sequence>? ORDER BY sequence LIMIT ?",
                store::MESSAGE_COLS
            ))
            .map_err(persist_err)?;
        let rows = stmt
            .query_map(params![chat_id, after, limit + 1], store::row_to_message)
            .map_err(persist_err)?;
        let mut messages = Vec::new();
        for row in rows {
            messages.push(row.map_err(persist_err)?);
        }
        let mut cursor = None;
        if messages.len() as i64 > limit {
            messages.truncate(limit as usize);
            let last = messages.last().expect("non-empty");
            cursor = Some(self.make_cursor(
                "chat-messages",
                serde_json::to_string(&(chat_id, last.sequence)).map_err(persist_err)?,
            )?);
        }
        Ok(ReadChatResult::Messages(MessagePage { messages, cursor }))
    }

    /// detail：消息本体、纠正历史与关联尝试（零到多个 Run 投影）。
    fn read_detail(&self, req: &ReadChat) -> ChatResult<ReadChatResult> {
        const ACTION: &str = "ReadChat/detail";
        let message_id = req
            .message_id
            .as_deref()
            .ok_or_else(|| missing_target(ACTION, "messageId"))?;
        let message = store::get_message(self.db, message_id)?
            .ok_or_else(|| missing_target(ACTION, "messageId"))?;
        if req
            .chat_id
            .as_ref()
            .is_some_and(|id| id != &message.chat_id)
        {
            return Err(err(
                code::TARGET_MISMATCH,
                "消息不属于该对话。",
                Some(ACTION.to_string()),
                &["重读当前目标"],
            ));
        }
        let mut stmt = self
            .db
            .prepare(
                "SELECT revision,target_id FROM chat_corrections WHERE message_id=? ORDER BY revision",
            )
            .map_err(persist_err)?;
        let corrections = stmt
            .query_map([message_id], |r| {
                Ok(CorrectionView {
                    revision: r.get(0)?,
                    target_id: r.get(1)?,
                })
            })
            .map_err(persist_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(persist_err)?;
        let mut stmt = self
            .db
            .prepare(
                "SELECT request_id,state,revision,route_id,selection,thread,writer FROM chat_attempts WHERE message_id=? ORDER BY created_at, request_id",
            )
            .map_err(persist_err)?;
        let attempts = stmt
            .query_map([message_id], |r| {
                Ok(AttemptView {
                    request_id: r.get(0)?,
                    state: r.get(1)?,
                    revision: r.get(2)?,
                    route_id: r.get(3)?,
                    selection: r.get(4)?,
                    thread: r.get(5)?,
                    writer: r.get(6)?,
                })
            })
            .map_err(persist_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(persist_err)?;
        Ok(ReadChatResult::Detail(Box::new(MessageDetail {
            message,
            corrections,
            attempts,
        })))
    }

    fn read_checkpoints(&self, req: &ReadChat) -> ChatResult<ReadChatResult> {
        const ACTION: &str = "ReadChat/checkpoints";
        let chat_id = req
            .chat_id
            .as_deref()
            .ok_or_else(|| missing_target(ACTION, "chatId"))?;
        self.chat_or_missing(ACTION, chat_id)?;
        let mut stmt = self
            .db
            .prepare(&format!(
                "SELECT {} FROM chat_checkpoints WHERE chat_id=? ORDER BY draft_revision",
                store::CHECKPOINT_COLS
            ))
            .map_err(persist_err)?;
        let rows = stmt
            .query_map([chat_id], store::row_to_checkpoint)
            .map_err(persist_err)?;
        let mut checkpoints = Vec::new();
        for row in rows {
            checkpoints.push(row.map_err(persist_err)?);
        }
        Ok(ReadChatResult::Checkpoints(checkpoints))
    }

    /// restore：返回指定点与草稿。恢复永远是只读响应——旧修订只预览，
    /// 材料换版先重定位（清掉旧材料定位），绝不写当前稿。
    fn read_restore(&self, req: &ReadChat) -> ChatResult<ReadChatResult> {
        const ACTION: &str = "ReadChat/restore";
        let chat_id = req
            .chat_id
            .as_deref()
            .ok_or_else(|| missing_target(ACTION, "chatId"))?;
        let checkpoint_id = req
            .checkpoint_id
            .as_deref()
            .ok_or_else(|| missing_target(ACTION, "checkpointId"))?;
        self.chat_or_missing(ACTION, chat_id)?;
        let checkpoint = store::get_checkpoint(self.db, checkpoint_id)?
            .ok_or_else(|| missing_target(ACTION, "checkpointId"))?;
        if checkpoint.chat_id != chat_id {
            return Err(err(
                code::TARGET_MISMATCH,
                "接续点不属于该对话。",
                Some(ACTION.to_string()),
                &["重读当前目标"],
            ));
        }
        let (text, refs_json): (String, String) = self
            .db
            .query_row(
                "SELECT text,reference_ids FROM chat_checkpoints WHERE id=?",
                [checkpoint_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(persist_err)?;
        let current_revision = store::get_draft_by_chat(self.db, chat_id)?
            .map(|d| d.revision)
            .unwrap_or(0);
        let mut mode = if checkpoint.draft_revision == current_revision {
            "restore"
        } else {
            "preview"
        };
        let mut focus_area = checkpoint.focus_area.clone();
        let mut position_id = checkpoint.position_id.clone();
        let mut notice = None;
        if let Some(material_id) = &checkpoint.material_id {
            let changed = match self.harness.material(material_id) {
                Some(info) if info.state == MaterialState::Withdrawn => {
                    return Err(err(
                        code::AUTHORIZATION_WITHDRAWN,
                        "材料来源已被撤回。",
                        Some(ACTION.to_string()),
                        &["停止相关读写", "仅保留可合法显示的事实"],
                    ));
                }
                Some(info) if info.state == MaterialState::Available => {
                    info.current_version_id.as_ref() != checkpoint.material_version_id.as_ref()
                }
                _ => true,
            };
            if changed {
                // 材料换版：恢复可读草稿与草稿选区，清掉旧材料定位。
                mode = "relocate";
                focus_area = "draft".to_string();
                position_id = None;
                notice = Some("原版本不可用，请重新定位。".to_string());
            }
        }
        let (anchor, focus, scroll_top) =
            (checkpoint.anchor, checkpoint.focus, checkpoint.scroll_top);
        Ok(ReadChatResult::Restore(Box::new(RestoreView {
            mode: mode.to_string(),
            checkpoint,
            text,
            reference_ids: serde_json::from_str(&refs_json).map_err(persist_err)?,
            anchor,
            focus,
            scroll_top,
            focus_area,
            position_id,
            notice,
        })))
    }

    /// impact：删除影响与一次预览引用。影响有变化则删除被拒。
    fn read_impact(&self, req: &ReadChat) -> ChatResult<ReadChatResult> {
        const ACTION: &str = "ReadChat/impact";
        let chat_id = req
            .chat_id
            .as_deref()
            .ok_or_else(|| missing_target(ACTION, "chatId"))?;
        self.chat_or_missing(ACTION, chat_id)?;
        let (digest, messages, checkpoints, targets, in_flight, draft_revision) =
            Self::impact_digest(self.db, chat_id)?;
        let id = store::next_id(self.db, "impact")?;
        self.db
            .execute(
                "INSERT INTO chat_impacts VALUES(?,?,?,?)",
                params![id, chat_id, digest, iso8601(self.now())],
            )
            .map_err(persist_err)?;
        Ok(ReadChatResult::Impact(DeleteImpact {
            impact_id: id,
            chat_id: chat_id.to_string(),
            messages,
            checkpoints,
            targets,
            draft_revision,
            in_flight,
        }))
    }
}
