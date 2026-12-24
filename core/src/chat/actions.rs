//! chat 域契约动作（design/api/domains/chat/contract.json 全覆盖）。
//! 输入类型直接复用 `handoff::api::chat` 的动作记录；所有写动作在单一
//! SQLite 事务内完成 requestId 去重、expectedRevision 校验、写入与事件登记，
//! 失败整体回滚、零部分写入。
use super::store::{self, Dedup};
use super::{
    dedup_ids, err, iso8601, need_dispose, need_external_read, need_read, need_write, non_empty,
    persist_err, principal_key, utf16_len, valid_offset, CatalogObservation, Chat, ChatAuth,
    ChatHarnessPort, ChatResult, MaterialState,
};
use handoff::api::chat::{
    ChangeChat, Chat as ChatRecord, ChatTarget, Checkpoint, CorrectMessageTarget, CreateChat,
    Draft, Message, ReadChat, RelocateCheckpoint, SaveCheckpoint, SaveMessage, SelectChatTarget,
};
use handoff::api::code;
use handoff::api::events::Cursor;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

/// 分页游标有效期（逻辑秒），过期后调用方重取快照。
const CURSOR_TTL: i64 = 3600;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CreateChatResult {
    pub chat: ChatRecord,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChangeChatResult {
    /// archive/restore 返回新 Chat；delete 返回 None 并给出删除凭据。
    pub chat: Option<ChatRecord>,
    pub delete_receipt: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SelectChatTargetResult {
    pub chat: ChatRecord,
    /// 单调递增的选择序号（含切回原环境）。
    pub selection: i64,
    /// 预览差异（占位，#69 目录就绪前为空）。
    pub differences: Vec<String>,
    /// 缺失条件，如 ["catalog"]。
    pub missing: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SaveMessageResult {
    pub message: Message,
    pub chat_revision: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CorrectMessageTargetResult {
    pub message: Message,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SaveCheckpointResult {
    pub draft: Draft,
    pub checkpoint: Checkpoint,
}

pub type RelocateCheckpointResult = SaveCheckpointResult;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatListPage {
    pub chats: Vec<ChatRecord>,
    pub cursor: Option<Cursor>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessagePage {
    pub messages: Vec<Message>,
    pub cursor: Option<Cursor>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TargetPreview {
    pub target: Option<ChatTarget>,
    /// 缺失项引用名（如 routeId、catalog），不写默认值。
    pub missing: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CorrectionView {
    pub revision: i64,
    pub target_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageDetail {
    pub message: Message,
    pub corrections: Vec<CorrectionView>,
    pub attempts: Vec<super::AttemptView>,
}

/// 接续点恢复结果。mode 取 restore / preview / relocate：
/// - preview：旧修订或另有未保存编辑时只读预览，绝不写当前稿；
/// - relocate：材料已换版，返回草稿与选区、清掉旧材料定位，提示重新定位。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RestoreView {
    pub mode: String,
    pub checkpoint: Checkpoint,
    pub text: String,
    pub reference_ids: Vec<String>,
    pub anchor: i64,
    pub focus: i64,
    pub scroll_top: f64,
    pub focus_area: String,
    pub position_id: Option<String>,
    pub notice: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeleteImpact {
    pub impact_id: String,
    pub chat_id: String,
    pub messages: i64,
    pub checkpoints: i64,
    pub targets: i64,
    pub draft_revision: i64,
    /// 在途尝试（unknown/accepted）数；非零时拒绝删除。
    pub in_flight: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ReadChatResult {
    List(ChatListPage),
    Targets(TargetPreview),
    Messages(MessagePage),
    Detail(Box<MessageDetail>),
    Checkpoints(Vec<Checkpoint>),
    Restore(Box<RestoreView>),
    Impact(DeleteImpact),
}

fn replay<T: for<'de> Deserialize<'de>>(json: &str) -> ChatResult<T> {
    serde_json::from_str(json).map_err(persist_err)
}

pub(crate) fn missing_target(action: &str, field: &str) -> super::ApiError {
    err(
        code::TARGET_MISSING,
        format!("{action} 缺少或找不到目标引用 {field}。"),
        Some(action.to_string()),
        &["先明确目标再提交", "保留输入"],
    )
}

fn stale(action: &str, what: &str) -> super::ApiError {
    err(
        code::REVISION_MISMATCH,
        format!("{action} 的{what}与当前状态不符。"),
        Some(action.to_string()),
        &["重读后基于新修订重试", "保留本地输入"],
    )
}

impl<'a, H: super::ChatHarnessPort, E: super::ChatExecutionPort> Chat<'a, H, E> {
    fn now(&self) -> i64 {
        self.harness.now()
    }

    fn chat_or_missing(&self, action: &str, chat_id: &str) -> ChatResult<ChatRecord> {
        non_empty(chat_id, "chatId", action)?;
        store::get_chat(self.db, chat_id)?.ok_or_else(|| missing_target(action, "chatId"))
    }

    /// 首次打开幂等分配稳定 draftId：同一 Chat 重复打开返回同一 draftId，
    /// 分配本身不产生修订、不登记事件。这是领域内部行为（chat README
    /// 「首次打开分配稳定 draftId」），候选契约没有独立 CreateDraft 动作（F6）。
    /// 仅 SaveCheckpoint/RelocateCheckpoint 产生可跨重开恢复的持久修订；
    /// 未保存的视图缓冲不入库，重开时不能冒充已保存修订。
    pub fn open_draft(&mut self, auth: &ChatAuth, chat_id: &str) -> ChatResult<Draft> {
        need_read(auth)?;
        self.chat_or_missing("OpenDraft", chat_id)?;
        if let Some(draft) = store::get_draft_by_chat(self.db, chat_id)? {
            return Ok(draft);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persist_err)?;
        let draft = match store::get_draft_by_chat(&tx, chat_id)? {
            Some(draft) => draft,
            None => {
                let id = store::next_id(&tx, "draft")?;
                tx.execute(
                    "INSERT INTO chat_drafts(id,chat_id,revision,text,reference_ids) VALUES(?,?,0,'','[]')",
                    params![id, chat_id],
                )
                .map_err(persist_err)?;
                Draft {
                    id,
                    chat_id: chat_id.to_string(),
                    revision: 0,
                    text: String::new(),
                    reference_ids: vec![],
                }
            }
        };
        tx.commit().map_err(persist_err)?;
        Ok(draft)
    }

    /// 目录响应接纳（F1）：错选择序号、过期、不完整、修订不更高一律丢弃，
    /// 零副作用，从不清空或覆盖当前有效目录。expiry 只是单次响应 TTL，
    /// 不参与新旧排序；判新只用同一选择序号内的 revision。
    pub fn observe_catalog(
        &mut self,
        auth: &ChatAuth,
        obs: &CatalogObservation,
    ) -> ChatResult<bool> {
        need_write(auth)?;
        need_external_read(auth)?;
        self.chat_or_missing("ObserveCatalog", &obs.chat_id)?;
        let current = store::selection(self.db, &obs.chat_id)?;
        if current == 0 || obs.selection != current {
            return Ok(false);
        }
        if self.now() >= obs.expires_at || !obs.complete {
            return Ok(false);
        }
        let existing: Option<i64> = self
            .db
            .query_row(
                "SELECT revision FROM chat_catalog WHERE chat_id=? AND selection=?",
                params![obs.chat_id, obs.selection],
                |r| r.get(0),
            )
            .optional()
            .map_err(persist_err)?;
        if existing.map(|rev| obs.revision <= rev).unwrap_or(false) {
            return Ok(false);
        }
        self.db
            .execute(
                "INSERT INTO chat_catalog VALUES(?,?,?,?,?,?,?,?)
                 ON CONFLICT(chat_id,selection) DO UPDATE SET
                 route_id=excluded.route_id, generation=excluded.generation,
                 revision=excluded.revision, expires_at=excluded.expires_at,
                 complete=excluded.complete, model_ids=excluded.model_ids",
                params![
                    obs.chat_id,
                    obs.selection,
                    obs.route_id,
                    obs.generation,
                    obs.revision,
                    obs.expires_at,
                    obs.complete as i64,
                    serde_json::to_string(&obs.model_ids).map_err(persist_err)?,
                ],
            )
            .map_err(persist_err)?;
        Ok(true)
    }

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
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persist_err)?;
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

    fn impact_digest(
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
        non_empty(&req.request_id, "requestId", ACTION)?;
        non_empty(&req.chat_id, "chatId", ACTION)?;
        let principal = principal_key(auth);
        let input = serde_json::to_string(req).map_err(persist_err)?;
        let now = iso8601(self.now());
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persist_err)?;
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

    pub fn select_chat_target(
        &mut self,
        auth: &ChatAuth,
        req: &SelectChatTarget,
    ) -> ChatResult<SelectChatTargetResult> {
        const ACTION: &str = "SelectChatTarget";
        need_write(auth)?;
        non_empty(&req.request_id, "requestId", ACTION)?;
        non_empty(&req.chat_id, "chatId", ACTION)?;
        let principal = principal_key(auth);
        let input = serde_json::to_string(req).map_err(persist_err)?;
        let now_ts = self.now();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persist_err)?;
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
        // 提交完整下一条选择：缺省 targetId/locationId 分别表示清除。
        if let Some(target_id) = &req.target_id {
            let target = store::get_target(&tx, target_id)?
                .ok_or_else(|| missing_target(ACTION, "targetId"))?;
            if target.chat_id != chat.id {
                return Err(err(
                    code::TARGET_MISMATCH,
                    "目标不属于该对话。",
                    Some(ACTION.to_string()),
                    &["重读当前目标", "澄清后重选"],
                ));
            }
            // 核心复核候选：routeId 必须仍解析到同一 Chat 的 SessionRoute，
            // 位置须与路由范围相符（F5）。目标过期不回退到最近活跃项。
            let route = self.harness.route(&target.route_id).ok_or_else(|| {
                err(
                    code::TARGET_MISMATCH,
                    "目标路由已失效，请重新选择。",
                    Some(ACTION.to_string()),
                    &["重读当前目标", "澄清后重选"],
                )
            })?;
            if route.chat_id != chat.id {
                return Err(err(
                    code::TARGET_MISMATCH,
                    "路由归属与该对话不符。",
                    Some(ACTION.to_string()),
                    &["重读当前目标", "澄清后重选"],
                ));
            }
            let effective_location = req.location_id.as_ref().or(target.location_id.as_ref());
            if let Some(location) = effective_location {
                if !route.locations.contains(location) {
                    return Err(err(
                        code::TARGET_MISMATCH,
                        "位置与路由范围不相符。",
                        Some(ACTION.to_string()),
                        &["更换或清除不相容目标", "重读当前目标"],
                    ));
                }
            }
        }
        let revision = chat.revision + 1;
        let now_iso = iso8601(now_ts);
        tx.execute(
            "UPDATE chat_chats SET target_id=?, location_id=?, revision=?, target_revision=?, updated_at=? WHERE id=?",
            params![req.target_id, req.location_id, revision, revision, now_iso, chat.id],
        )
        .map_err(persist_err)?;
        // 每次选择切换（含切回原环境）序号单调递增、不复用。
        let selection = store::selection(&tx, &chat.id)? + 1;
        tx.execute(
            "INSERT INTO chat_selection VALUES(?,?) ON CONFLICT(chat_id) DO UPDATE SET selection=excluded.selection",
            params![chat.id, selection],
        )
        .map_err(persist_err)?;
        store::event(
            &tx,
            "ChatChanged",
            &chat.id,
            revision,
            Some("select"),
            None,
            None,
            None,
            None,
        )?;
        // 缺失条件：新选择尚无可用目录时告知调用方，不写默认值。
        let mut missing = Vec::new();
        if req.target_id.is_some() {
            let ready: bool = tx
                .prepare(
                    "SELECT 1 FROM chat_catalog WHERE chat_id=? AND selection=? AND complete=1 AND expires_at>?",
                )
                .and_then(|mut s| s.exists(params![chat.id, selection, now_ts]))
                .map_err(persist_err)?;
            if !ready {
                missing.push("catalog".to_string());
            }
        }
        let chat = store::get_chat(&tx, &chat.id)?.expect("just updated");
        let result = SelectChatTargetResult {
            chat,
            selection,
            differences: vec![],
            missing,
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
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persist_err)?;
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
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persist_err)?;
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

    fn check_scene(
        action: &str,
        text: &str,
        anchor: i64,
        focus: i64,
        scroll_top: f64,
        focus_area: &str,
        material: (&Option<String>, &Option<String>, &Option<String>),
    ) -> ChatResult<()> {
        let invalid = |reason: String| {
            err(
                code::INVALID,
                reason,
                Some(action.to_string()),
                &["按描述符修正报文", "保留输入"],
            )
        };
        // UTF-16 码元偏移：拒绝负偏移、越界、切开代理对；anchor > focus 的
        // 反向选区合法，全程不排序、不丢方向。
        if !valid_offset(text, anchor) || !valid_offset(text, focus) {
            return Err(invalid(format!(
                "选区端点越界或切开 UTF-16 代理对（长度 {}）。",
                utf16_len(text)
            )));
        }
        if !scroll_top.is_finite() || scroll_top < 0.0 {
            return Err(invalid("scrollTop 须为非负有限逻辑像素。".to_string()));
        }
        if !matches!(focus_area, "draft" | "material") {
            return Err(invalid(format!("未知 focusArea {focus_area}。")));
        }
        // 材料、版本、位置同时有或同时无；材料焦点须有位置。
        let triple = (
            material.0.is_some(),
            material.1.is_some(),
            material.2.is_some(),
        );
        if triple != (true, true, true) && triple != (false, false, false) {
            return Err(invalid("材料、版本、位置须同时有或同时无。".to_string()));
        }
        if focus_area == "material" && triple != (true, true, true) {
            return Err(invalid("材料焦点须有材料位置。".to_string()));
        }
        Ok(())
    }

    pub fn save_checkpoint(
        &mut self,
        auth: &ChatAuth,
        req: &SaveCheckpoint,
    ) -> ChatResult<SaveCheckpointResult> {
        const ACTION: &str = "SaveCheckpoint";
        need_write(auth)?;
        non_empty(&req.request_id, "requestId", ACTION)?;
        non_empty(&req.chat_id, "chatId", ACTION)?;
        non_empty(&req.draft_id, "draftId", ACTION)?;
        let principal = principal_key(auth);
        let input = serde_json::to_string(req).map_err(persist_err)?;
        let now = iso8601(self.now());
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persist_err)?;
        if let Dedup::Replay(json) =
            store::dedup_check(&tx, &req.request_id, &principal, ACTION, &input)?
        {
            return replay(&json);
        }
        store::get_chat(&tx, &req.chat_id)?.ok_or_else(|| missing_target(ACTION, "chatId"))?;
        // 缺/错 draftId 拒绝。
        let draft = store::get_draft_by_chat(&tx, &req.chat_id)?
            .filter(|d| d.id == req.draft_id)
            .ok_or_else(|| {
                err(
                    code::INVALID,
                    "draftId 缺失或不属于该对话的当前草稿。",
                    Some(ACTION.to_string()),
                    &["重新打开对话取得稳定 draftId", "保留输入"],
                )
            })?;
        // 旧窗口整笔拒绝，返回可见的新修订，不自动重放、不强盖。
        if draft.revision != req.expected_revision {
            return Err(stale(ACTION, "预期草稿修订"));
        }
        let reference_ids = dedup_ids(&req.reference_ids);
        Self::check_scene(
            ACTION,
            &req.text,
            req.anchor,
            req.focus,
            req.scroll_top,
            &req.focus_area,
            (&req.material_id, &req.material_version_id, &req.position_id),
        )?;
        if let (Some(material_id), Some(version_id)) = (&req.material_id, &req.material_version_id)
        {
            check_material(&self.harness, ACTION, material_id, Some(version_id))?;
        }
        let revision = draft.revision + 1;
        let refs_json = serde_json::to_string(&reference_ids).map_err(persist_err)?;
        tx.execute(
            "UPDATE chat_drafts SET revision=?, text=?, reference_ids=? WHERE id=?",
            params![revision, req.text, refs_json, draft.id],
        )
        .map_err(persist_err)?;
        let checkpoint_id = store::next_id(&tx, "ckpt")?;
        tx.execute(
            "INSERT INTO chat_checkpoints VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                checkpoint_id,
                req.chat_id,
                draft.id,
                revision,
                req.anchor,
                req.focus,
                req.scroll_top,
                req.focus_area,
                req.material_id,
                req.material_version_id,
                req.position_id,
                req.text,
                refs_json,
                now
            ],
        )
        .map_err(persist_err)?;
        // 保存仅产生 CheckpointSaved，按 draftRevision 排序；不动 Chat 修订。
        store::event(
            &tx,
            "CheckpointSaved",
            &req.chat_id,
            0,
            None,
            None,
            Some(&checkpoint_id),
            Some(&draft.id),
            Some(revision),
        )?;
        let draft = store::get_draft_by_chat(&tx, &req.chat_id)?.expect("just updated");
        let checkpoint = store::get_checkpoint(&tx, &checkpoint_id)?.expect("just inserted");
        let result = SaveCheckpointResult { draft, checkpoint };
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

    pub fn relocate_checkpoint(
        &mut self,
        auth: &ChatAuth,
        req: &RelocateCheckpoint,
    ) -> ChatResult<RelocateCheckpointResult> {
        const ACTION: &str = "RelocateCheckpoint";
        need_write(auth)?;
        non_empty(&req.request_id, "requestId", ACTION)?;
        non_empty(&req.chat_id, "chatId", ACTION)?;
        non_empty(&req.checkpoint_id, "checkpointId", ACTION)?;
        non_empty(&req.material_id, "materialId", ACTION)?;
        non_empty(&req.material_version_id, "materialVersionId", ACTION)?;
        non_empty(&req.position_id, "positionId", ACTION)?;
        let principal = principal_key(auth);
        let input = serde_json::to_string(req).map_err(persist_err)?;
        let now = iso8601(self.now());
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(persist_err)?;
        if let Dedup::Replay(json) =
            store::dedup_check(&tx, &req.request_id, &principal, ACTION, &input)?
        {
            return replay(&json);
        }
        store::get_chat(&tx, &req.chat_id)?.ok_or_else(|| missing_target(ACTION, "chatId"))?;
        let origin = store::get_checkpoint(&tx, &req.checkpoint_id)?
            .ok_or_else(|| missing_target(ACTION, "checkpointId"))?;
        if origin.chat_id != req.chat_id {
            return Err(err(
                code::TARGET_MISMATCH,
                "接续点不属于该对话。",
                Some(ACTION.to_string()),
                &["重读当前目标"],
            ));
        }
        let draft = store::get_draft_by_chat(&tx, &req.chat_id)?
            .filter(|d| d.id == origin.draft_id)
            .ok_or_else(|| stale(ACTION, "草稿"))?;
        // 确认期间换版即拒绝；原点必须就是当前草稿修订，旧原点不得覆盖新稿。
        if draft.revision != req.expected_revision {
            return Err(stale(ACTION, "预期草稿修订"));
        }
        if origin.draft_revision != draft.revision {
            return Err(stale(ACTION, "接续点原点"));
        }
        // 换了材料拒绝；来源撤回拒绝。
        if origin.material_id.as_deref() != Some(req.material_id.as_str()) {
            return Err(err(
                code::TARGET_MISMATCH,
                "重定位不能更换材料。",
                Some(ACTION.to_string()),
                &["先核实来源", "旧选区不自动投射"],
            ));
        }
        check_material(
            &self.harness,
            ACTION,
            &req.material_id,
            Some(&req.material_version_id),
        )?;
        let revision = draft.revision + 1;
        let scene: (String, String) = tx
            .query_row(
                "SELECT text,reference_ids FROM chat_checkpoints WHERE id=?",
                [&origin.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(persist_err)?;
        // 重定位把原点正文与引用写回草稿（恢复旧稿到新材料位置）。
        tx.execute(
            "UPDATE chat_drafts SET revision=?, text=?, reference_ids=? WHERE id=?",
            params![revision, scene.0, scene.1, draft.id],
        )
        .map_err(persist_err)?;
        let checkpoint_id = store::next_id(&tx, "ckpt")?;
        tx.execute(
            "INSERT INTO chat_checkpoints VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                checkpoint_id,
                req.chat_id,
                draft.id,
                revision,
                origin.anchor,
                origin.focus,
                origin.scroll_top,
                origin.focus_area,
                req.material_id,
                req.material_version_id,
                req.position_id,
                scene.0,
                scene.1,
                now
            ],
        )
        .map_err(persist_err)?;
        store::event(
            &tx,
            "CheckpointSaved",
            &req.chat_id,
            0,
            None,
            None,
            Some(&checkpoint_id),
            Some(&draft.id),
            Some(revision),
        )?;
        let draft = store::get_draft_by_chat(&tx, &req.chat_id)?.expect("just updated");
        let checkpoint = store::get_checkpoint(&tx, &checkpoint_id)?.expect("just inserted");
        let result = SaveCheckpointResult { draft, checkpoint };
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

/// 材料存在性与版本可用性校验（撤回即拒绝读写）。
fn check_material<H: ChatHarnessPort>(
    harness: &H,
    action: &str,
    material_id: &str,
    version_id: Option<&String>,
) -> ChatResult<()> {
    match harness.material(material_id) {
        None => Err(missing_target(action, "materialId")),
        Some(info) if info.state == MaterialState::Withdrawn => Err(err(
            code::AUTHORIZATION_WITHDRAWN,
            "材料来源已被撤回。",
            Some(action.to_string()),
            &["停止相关读写", "仅保留可合法显示的事实"],
        )),
        Some(info) if info.state == MaterialState::Missing => {
            Err(missing_target(action, "materialId"))
        }
        Some(_) => {
            if let Some(version_id) = version_id {
                if harness.material_version(material_id, version_id) != MaterialState::Available {
                    return Err(err(
                        code::TARGET_MISMATCH,
                        "材料版本与材料不符或不可用。",
                        Some(action.to_string()),
                        &["重读当前目标", "澄清后重选"],
                    ));
                }
            }
            Ok(())
        }
    }
}

impl<'a, H: super::ChatHarnessPort, E: super::ChatExecutionPort> Chat<'a, H, E> {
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
            "targets" => self.read_targets(req),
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
    fn read_targets(&self, req: &ReadChat) -> ChatResult<ReadChatResult> {
        const ACTION: &str = "ReadChat/targets";
        let chat_id = req
            .chat_id
            .as_deref()
            .ok_or_else(|| missing_target(ACTION, "chatId"))?;
        let route_id = req
            .route_id
            .as_deref()
            .ok_or_else(|| missing_target(ACTION, "routeId"))?;
        self.chat_or_missing(ACTION, chat_id)?;
        let mut missing = Vec::new();
        let Some(route) = self.harness.route(route_id) else {
            missing.push("routeId".to_string());
            return Ok(ReadChatResult::Targets(TargetPreview {
                target: None,
                missing,
            }));
        };
        if route.chat_id != chat_id {
            return Err(err(
                code::TARGET_MISMATCH,
                "路由归属与该对话不符。",
                Some(ACTION.to_string()),
                &["重读当前目标", "澄清后重选"],
            ));
        }
        // Bot 两字段成对。
        if req.bot_id.is_some() != req.bot_config_version.is_some() {
            return Err(err(
                code::INVALID,
                "botId 与 botConfigVersion 须成对出现。",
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
                "SELECT 1 FROM chat_catalog WHERE chat_id=? AND selection=? AND route_id=? AND complete=1 AND expires_at>?",
            )
            .and_then(|mut s| s.exists(params![chat_id, selection, route_id, self.now()]))
            .map_err(persist_err)?;
        if !ready {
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
                Ok(super::AttemptView {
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
            use super::MaterialState;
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
