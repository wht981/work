//! 对话、消息、草稿与接续核心模块（#66，设计依据 #41 候选契约）。
//!
//! 实现 `design/api/domains/chat/contract.json` 的全部动作：ReadChat、
//! CreateChat、ChangeChat、SelectChatTarget、SaveMessage、CorrectMessageTarget、
//! SaveCheckpoint、RelocateCheckpoint。公共输入动作与实体记录复用
//! `handoff::api::chat`（契约唯一源，ADR 0009）；动作的组合结果视图与
//! 窄端口封装与身份类型保留为模块本地类型，由 #74 在 `crate::compose` 适配层映射。
//!
//! 边界（对照 engineering/API-IMPLEMENTATION.md 与任务书）：
//! - 持久化复用同一 Core SQLite 连接（共享借用 `&Connection`）；19 张 `chat_*` 表已并入
//!   `core/migrations/004.sql`（`user_version=4`），`Chat::new` 仍执行幂等 DDL 兼容独立使用。
//! - 执行派发与许可核销归 #70。本模块只通过窄端口 [`ChatExecutionPort`]
//!   提交已冻结的尝试、核对原尝试；路由/目标/许可/目录门控全部在调用端口
//!   之前完成，任一前置失败零外调。
//! - Harness 路由、许可快照、材料状态经窄端口 [`ChatHarnessPort`] 只读核对，
//!   不复制 #69/#68 的存储。
//! - 最小内容留存未决项未扩大：只保存契约已有的草稿、接续点、最小引用与
//!   状态；Unknown 绝不自动重发，不擅自人工接管。
//!
//! 本模块已在 `core/src/lib.rs` 正式注册；`run_tests.sh` 检测到注册后直接运行测试。
//! 许可核销与 Run 登记通过 `compose` 适配器汇入 `dispatch` 单一权威账本。
mod actions;
mod catalog;
mod send;
mod store;

#[cfg(test)]
mod bot_selection_tests;
#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
mod locality_tests;
#[cfg(test)]
mod model_switch_tests;

#[cfg(test)]
mod scenario_tests;
#[cfg(test)]
mod tests;

use handoff::api::{code, ApiError};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

pub use actions::{
    ChangeChatResult, ChatListPage, CorrectMessageTargetResult, CorrectionView, CreateChatResult,
    DeleteImpact, MessageDetail, MessagePage, ReadChatResult, RelocateCheckpointResult,
    RestoreView, SaveCheckpointResult, SaveMessageResult, SelectChatTargetResult, TargetPreview,
};
pub use send::{AttemptView, ReceiptVerdict, ReconcileResult, RegisterInbound, SendRequest};

/// 本模块全部返回值与错误。
pub type ChatResult<T> = Result<T, ApiError>;

/// 受信宿主绑定的调用者身份与已协商能力。完整版本/能力协商在契约层
/// （`handoff::api::negotiate`/`check_action`）完成；模块在执行时复查。
/// `actor` 由受信宿主绑定，调用方不能指定任意作者。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatAuth {
    pub actor: String,
    /// 档案归属（账户/档案）；与 actor 一起构成 requestId 去重主体键。
    pub account_id: String,
    pub profile_id: String,
    pub read: bool,
    pub write: bool,
    pub execute: bool,
    /// 处置权限：delete 必须有；契约公共 Auth 暂缺，已登记 #74 缺口。
    pub dispose: bool,
    /// external_read：目录外部刷新与原尝试主动核对必须有。
    pub external_read: bool,
}

impl ChatAuth {
    pub fn full(actor: &str) -> Self {
        Self {
            actor: actor.to_string(),
            account_id: String::new(),
            profile_id: String::new(),
            read: true,
            write: true,
            execute: true,
            dispose: true,
            external_read: true,
        }
    }
}

/// requestId 去重主体键：主体（actor）与账户/档案一起比较，跨主体同号冲突。
pub(crate) fn principal_key(auth: &ChatAuth) -> String {
    serde_json::to_string(&(&auth.actor, &auth.account_id, &auth.profile_id))
        .unwrap_or_else(|_| auth.actor.clone())
}

/// D.SessionRoute 的只读快照（#69 提供），含路由归属与连接代次。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteSnapshot {
    pub route_id: String,
    pub chat_id: String,
    pub harness_id: String,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub model_id: Option<String>,
    /// 连接代次：断线重连/换代递增；旧代次的目录与许可一律失效。
    pub generation: i64,
    /// 路由范围内允许的工作位置引用（F5 一致性核对）。
    pub locations: Vec<String>,
}

impl RouteSnapshot {
    fn belongs_to(&self, chat_id: &str, route_id: &str) -> bool {
        self.chat_id == chat_id && self.route_id == route_id && !route_id.trim().is_empty()
    }
}

/// 单次许可快照键：绑定环境、模型与连接代次，跨环境/换代不继承。
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GrantKey {
    pub harness_id: String,
    pub model_id: Option<String>,
    pub generation: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrantState {
    Fresh,
    Spent,
    Expired,
    Revoked,
}

/// 材料来源状态（#68 提供核对）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaterialState {
    Available,
    Withdrawn,
    Missing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterialInfo {
    pub state: MaterialState,
    pub current_version_id: Option<String>,
}

/// Harness 侧窄端口：路由解析、许可快照、材料核对与核心时钟。
/// 全部是本地只读核对（spend 在同一 SQLite 事务内由 #70 实现核销），
/// 不产生外部副作用。
pub trait ChatHarnessPort {
    fn route(&self, route_id: &str) -> Option<RouteSnapshot>;
    fn grant(&self, key: &GrantKey) -> Option<GrantState>;
    /// 紧接 chat_attempts 插入，尚未写 chat_requests。受信适配器须先核对
    /// tx.last_insert_rowid() 对应的冻结输入，再同事务登记。false 回滚，禁止外调。
    fn spend_grant(&self, tx: &rusqlite::Transaction<'_>, key: &GrantKey) -> bool;
    /// 核心时钟（逻辑秒），用于目录有效期、许可到期与游标过期判定。
    fn now(&self) -> i64;
    fn online(&self) -> bool;
    /// external_read 读取范围当前是否有效（撤权/到期后为 false，零查询）。
    fn read_live(&self, key: &GrantKey) -> bool;
    fn material(&self, material_id: &str) -> Option<MaterialInfo>;
    fn material_version(&self, material_id: &str, version_id: &str) -> MaterialState;
}

/// 一次发送的冻结输入：消息修订、原路由、正文、引用、选择序号、代次与线程。
/// 冻结后界面改动（新草稿、新选择、窗口重开）不影响原尝试。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrozenSend {
    pub request_id: String,
    pub chat_id: String,
    pub message_id: String,
    pub message_revision: i64,
    pub text: String,
    pub reference_ids: Vec<String>,
    pub route_id: String,
    pub harness_id: String,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub model_id: Option<String>,
    pub selection: i64,
    pub generation: i64,
    pub thread: String,
}

/// 执行端口返回的派发结果：已发出（回执未到）或确证未发。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DispatchResult {
    Sent,
    NotSent,
}

/// 独立传入的 `NotSentClaim` 不能释放写权。仅核对原未知尝试时接受已入账的未发证明。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReceiptKind {
    Ack,
    Succeeded,
    Failed,
    Interrupted,
    NotSentClaim,
}

impl ReceiptKind {
    pub(crate) fn terminal_state(self) -> Option<&'static str> {
        match self {
            ReceiptKind::Succeeded => Some("succeeded"),
            ReceiptKind::Failed => Some("failed"),
            ReceiptKind::Interrupted => Some("interrupted"),
            _ => None,
        }
    }
}

/// 迟到回执/事件。归属核对逐字段比对原尝试的冻结输入；`evidence_id` 与
/// `source_id` 组成去重键。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncomingReceipt {
    pub request_id: String,
    pub chat_id: String,
    pub message_id: String,
    pub route_id: String,
    pub selection: i64,
    pub generation: i64,
    pub thread: String,
    pub revision: i64,
    pub kind: ReceiptKind,
    /// 来源环境、来源账户与档案：必须与冻结路由身份一致。
    pub harness_id: String,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
    pub evidence_id: String,
}

/// 执行派发窄端口（#70 实现，测试用模拟实现并计数）。
pub trait ChatExecutionPort {
    /// 提交一次已冻结尝试。只在全部门控通过后调用，至多一次。
    fn submit(&mut self, frozen: &FrozenSend) -> DispatchResult;
    /// 对未知尝试的一次主动只读核对；模块保证每个 query_id 至多调用一次，
    /// 且只在读取范围有效时调用。只有已核实原请求、Run 和消息版本，且派发账本已
    /// 持久确认未发并释放写权时，才允许返回 `NotSentClaim`。
    fn reconcile(&mut self, frozen: &FrozenSend, query_id: &str) -> Option<IncomingReceipt>;
}

/// 目录响应（对应 HarnessCapabilities 的一次观察）。接纳规则见
/// [`Chat::observe_catalog`]：错选择序号、过期、不完整、修订不更高一律
/// 丢弃，零副作用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogObservation {
    pub chat_id: String,
    pub route_id: String,
    pub selection: i64,
    pub generation: i64,
    pub revision: i64,
    pub expires_at: i64,
    pub complete: bool,
    pub model_ids: Vec<String>,
}

/// 尝试状态机：unknown → accepted → succeeded/failed/interrupted；
/// not_sent 是确证未发的旁路终态。字符串取值对齐 execution.Run.states。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttemptState {
    Unknown,
    Accepted,
    NotSent,
    Succeeded,
    Failed,
    Interrupted,
}

impl AttemptState {
    pub fn as_str(self) -> &'static str {
        match self {
            AttemptState::Unknown => "unknown",
            AttemptState::Accepted => "accepted",
            AttemptState::NotSent => "not_sent",
            AttemptState::Succeeded => "succeeded",
            AttemptState::Failed => "failed",
            AttemptState::Interrupted => "interrupted",
        }
    }
    pub(crate) fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "unknown" => AttemptState::Unknown,
            "accepted" => AttemptState::Accepted,
            "not_sent" => AttemptState::NotSent,
            "succeeded" => AttemptState::Succeeded,
            "failed" => AttemptState::Failed,
            "interrupted" => AttemptState::Interrupted,
            _ => return None,
        })
    }
    pub(crate) fn live(self) -> bool {
        matches!(self, AttemptState::Unknown | AttemptState::Accepted)
    }
}

/// 发送结论。`Blocked` 是等待类结果（目录未就绪/离线/缺目标），不入账、
/// 不核销许可、零外调；其余为已入账尝试的状态。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SendVerdict {
    Blocked(String),
    Attempt(AttemptState),
}

/// chat 域核心服务。共享借用 Core 的同一 SQLite 连接（可与其他只读/共享端口共存）。
pub struct Chat<'a, H: ChatHarnessPort, E: ChatExecutionPort> {
    pub(crate) db: &'a Connection,
    pub(crate) harness: H,
    pub(crate) exec: E,
}

impl<'a, H: ChatHarnessPort, E: ChatExecutionPort> Chat<'a, H, E> {
    pub fn new(db: &'a Connection, harness: H, exec: E) -> anyhow::Result<Self> {
        store::init(db)?;
        Ok(Self { db, harness, exec })
    }
    pub fn harness(&self) -> &H {
        &self.harness
    }
    pub fn harness_mut(&mut self) -> &mut H {
        &mut self.harness
    }
    pub fn exec(&self) -> &E {
        &self.exec
    }
    pub fn exec_mut(&mut self) -> &mut E {
        &mut self.exec
    }
}

pub(crate) fn err(
    code: &str,
    reason: impl Into<String>,
    scope: Option<String>,
    allowed: &[&str],
) -> ApiError {
    ApiError::new(code, reason, scope, allowed)
}

pub(crate) fn begin_immediate(db: &Connection) -> ChatResult<rusqlite::Transaction<'_>> {
    rusqlite::Transaction::new_unchecked(db, TransactionBehavior::Immediate).map_err(persist_err)
}

pub(crate) fn persist_err(e: impl std::fmt::Display) -> ApiError {
    err(
        code::TEMPORARILY_UNAVAILABLE,
        format!("持久化失败：{e}"),
        None,
        &["稍后重读", "保留现场"],
    )
}

pub(crate) fn need_read(auth: &ChatAuth) -> ChatResult<()> {
    if !auth.read {
        return Err(err(
            code::NOT_PERMITTED,
            "当前授权不允许读取。",
            None,
            &["申请授权"],
        ));
    }
    Ok(())
}

pub(crate) fn need_write(auth: &ChatAuth) -> ChatResult<()> {
    // 写入需 write 及读权（写入引用的来源/目标须可读）。
    need_read(auth)?;
    if !auth.write {
        return Err(err(
            code::NOT_PERMITTED,
            "当前授权不允许写入。",
            None,
            &["申请授权", "仅保留可核实读取"],
        ));
    }
    Ok(())
}

pub(crate) fn need_execute(auth: &ChatAuth) -> ChatResult<()> {
    need_read(auth)?;
    if !auth.execute {
        return Err(err(
            code::NOT_PERMITTED,
            "当前授权不允许提交执行。",
            None,
            &["申请授权", "仅本地保存"],
        ));
    }
    Ok(())
}

pub(crate) fn need_dispose(auth: &ChatAuth) -> ChatResult<()> {
    if !auth.dispose {
        return Err(err(
            code::NOT_PERMITTED,
            "当前授权不允许处置删除。",
            None,
            &["申请处置授权", "仅保留本地记录"],
        ));
    }
    Ok(())
}

pub(crate) fn need_external_read(auth: &ChatAuth) -> ChatResult<()> {
    if !auth.external_read {
        return Err(err(
            code::NOT_PERMITTED,
            "当前授权不允许外部只读刷新或核对。",
            None,
            &["申请 external_read 授权", "仅读取本地事实"],
        ));
    }
    Ok(())
}

pub(crate) fn non_empty(id: &str, field: &str, action: &str) -> ChatResult<()> {
    if id.trim().is_empty() {
        return Err(err(
            code::INVALID,
            format!("{action} 的 {field} 不能为空。"),
            Some(action.to_string()),
            &["按描述符修正报文"],
        ));
    }
    Ok(())
}

/// 逻辑秒 → RFC3339 UTC。生产实现由宿主时钟驱动；测试用固定逻辑时钟。
pub fn iso8601(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

/// UTF-16 码元长度（与桌面 v1 Anchor 一致）。
pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// 校验选区端点：0..=UTF-16 长度、不切开代理对。anchor > focus 的反向
/// 选区合法且必须原样保留，不做排序。
pub(crate) fn valid_offset(text: &str, offset: i64) -> bool {
    if offset < 0 {
        return false;
    }
    let offset = offset as usize;
    let mut n = 0usize;
    for ch in text.chars() {
        if n == offset {
            return true;
        }
        n += ch.len_utf16();
        if n > offset {
            return false;
        }
    }
    n == offset
}

/// 可见引用去重且保留顺序。
pub(crate) fn dedup_ids(ids: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        if !id.trim().is_empty() && !out.contains(id) {
            out.push(id.clone());
        }
    }
    out
}

/// 模块内登记的事件行（无时间戳字段，按 seq/修订排序，见 ADR 0009 偏差表）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatEventRow {
    pub seq: i64,
    pub event_id: String,
    pub kind: String,
    pub chat_id: String,
    pub revision: i64,
    /// ChatChanged 的 change 取值（create/fork/select/archive/restore/
    /// message/correct/delete）；其余事件为 None。
    pub detail: Option<String>,
    pub message_id: Option<String>,
    pub checkpoint_id: Option<String>,
    pub draft_id: Option<String>,
    pub draft_revision: Option<i64>,
}

impl<'a, H: ChatHarnessPort, E: ChatExecutionPort> Chat<'a, H, E> {
    /// 读取本域已登记事件（供 #73 视图同步与测试核对）。
    pub fn events(&self, after: i64) -> ChatResult<Vec<ChatEventRow>> {
        store::events_after(self.db, after)
    }
}
