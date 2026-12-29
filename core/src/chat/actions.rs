//! chat 域契约动作（design/api/domains/chat/contract.json 全覆盖）。
//! 输入类型直接复用 `handoff::api::chat` 的动作记录；所有写动作在单一
//! SQLite 事务内完成 requestId 去重、expectedRevision 校验、写入与事件登记，
//! 失败整体回滚、零部分写入。
mod checkpoints;
mod lifecycle;
mod messages;
mod read;
mod targets;
use crate::chat::{
    err, need_read, non_empty, persist_err, store, Chat, ChatAuth, ChatExecutionPort,
    ChatHarnessPort, ChatResult,
};
use handoff::api::chat::{Chat as ChatRecord, ChatTarget, Checkpoint, Draft, Message};
use handoff::api::code;
use handoff::api::events::Cursor;
use rusqlite::params;
use serde::{Deserialize, Serialize};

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

impl<H: ChatHarnessPort, E: ChatExecutionPort> Chat<'_, H, E> {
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
        let tx = super::begin_immediate(self.db)?;
        let draft = match store::get_draft_by_chat(&tx, chat_id)? {
            Some(draft) => draft,
            None => {
                let id = store::next_id(&tx, "draft")?;
                // 等待写锁时另一窗口可能已删除对话，不能给已删除的对话分配草稿。
                let inserted = tx
                    .execute(
                        "INSERT INTO chat_drafts(id,chat_id,revision,text,reference_ids)
                         SELECT ?,id,0,'','[]' FROM chat_chats WHERE id=?",
                        params![id, chat_id],
                    )
                    .map_err(persist_err)?;
                if inserted != 1 {
                    return Err(missing_target("OpenDraft", "chatId"));
                }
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
}
