//! 材料、工作位置与可选 Git 引用核心模块（#68 / P2-G，设计依据 #46）。
//!
//! 实现 `design/api/domains/files/contract.json` 的全部 13 个动作：
//! BrowseMaterials、RegisterMaterial、SelectReference、RemoveReference、
//! PreviewReference、RevokeSource、InspectLocation、ReadMaterial、
//! DiscloseReference、ReadGit、InspectGit、PreviewGit、SubmitGit，
//! 以及 SourceChanged、MaterialVersionObserved、ReferenceChanged、
//! LocationChanged、GitObserved 五类事件（存于 `files_events`，
//! [`MaterialsDomain::events`] 供 #73 投影与本模块测试）。
//! 公共类型复用 `handoff::api::files`（ADR 0009 镜像），不另建一套。
//!
//! 边界：
//! - 打开/绑定 Project 或选择工作位置绝不自动授予目录访问。每次外部
//!   读取前经 [`ScopeAccessPort`] 核对范围、有效期与撤回状态；缺权限、
//!   越界（`..` 逃逸、符号链接逃逸、前缀不符）一律拒绝且外部读取
//!   调用次数严格为 0（拒绝路径见测试计数断言）。
//! - F3 适配（contracts gaps `files-request-id`）：InspectLocation、
//!   ReadMaterial、InspectGit 是 external_read 却无 requestId。本模块
//!   在方法入口要求调用方给出去重标识 `request_key`，在调用外部端口
//!   之前于同一事务登记标识与请求参数指纹（`files_lookups`）；同标识
//!   同参重放只回已登记结果（零外调），同标识异参拒绝冲突，登记后
//!   未完成（崩溃）重放按未知处理。是否把 requestId 补进公共契约
//!   维持内部 `request_key` 适配并在 README 记录限制（#74 未改公共镜像字段）。
//! - 外部文件/Git 读取经窄端口 [`SourceReadPort`] / [`GitReadPort`]
//!   注入；Git 是可选能力，端口缺席时普通目录动作可用、依赖检出身份
//!   的动作返回 unsupported，绝不伪造 Git 信息。披露经
//!   [`DisclosePort`]，Git 派发/原尝试核对经 [`GitRunPort`]（E 域入口，
//!   #70 接线）。项目关联事实经 [`ProjectFactPort`]（#67 接线）。
//! - 所有多行写入包在同一 SQLite 事务内，拒绝或冲突整笔回滚；去重
//!   台账、事实与事件同事务提交。模块初始化用幂等 DDL，不开第二个
//!   数据库文件或连接（`files_*` 17 张表已并入 `core/migrations/004.sql`；[`init`] 保持幂等）。
//! - 本模块与 #15 既有 `materials`/`reports` 事实表互不读写；v1 的
//!   `replace_material` 换版校验语义在本模块体现为版本指针、序号与
//!   选区重定位规则（旧偏移不套新正文，stale/relocate 见
//!   [`PreviewOutcome`] / [`ReadOutcome`]）。
//!
//! 错误名按 files 域 README 候选语义命名（[`Failure::candidate`]），
//! canonical 映射见 [`Failure::canonical`]（ADR 0009 errorMapping）：
//! files 的 `conflict` 指同号换输入（request_mismatch），`stale` 指
//! 版本漂移或旧修订（revision_mismatch），`clarify`/`range` 是需选择
//! 或需重选（target_mismatch）。`missing`/`relocate`/`blocked`/
//! `returned` 等是业务结果词汇，放在各 Outcome 枚举里，不是线上错误码。
mod domain;
mod ports;
mod store;
#[cfg(test)]
mod tests;
mod views;

pub use domain::{
    events, init, MaterialsDomain, PortResult, DIRECTION_BACKWARD, DIRECTION_FORWARD, KIND_BINARY,
    KIND_TEXT, STATE_AVAILABLE, STATE_REMOVED, STATE_REVOKED, STATE_SELECTED, STATE_UNAVAILABLE,
    STATE_VERIFIED,
};
pub use ports::{
    AccessPort, AccessRequest, AccessVerdict, ApprovalVerdict, BranchFact, CommitFact,
    DenyAllAccess, DenyAllScope, DenyAllSelections, DirFact, DisclosePort, DiscloseReply,
    DiscloseRequest, DiscloseVerdict, GitObservation, GitObserveRequest, GitReadPort, GitRunPort,
    InspectReply, InspectRequest, NoSelections, ProjectFactPort, ProjectVerdict, ReadReply,
    ReadRequest, RunReply, ScopeAccessPort, ScopeQuery, ScopeVerdict, SelectionPort,
    SourceReadPort, WorktreeFact,
};
pub use views::{
    BrowseEntry, BrowseView, Candidate, ContentDiff, DiscloseOutcome, Excerpt, GitObservationView,
    GitView, InspectOutcome, LocationOutcome, ObserveVerdict, PreviewOutcome, ReadContent,
    ReadOutcome, ReferenceView, RegisterOutcome, RevokeOutcome, RunState, SelectionSnapshot,
    StaleNotice, StoredEvent, SubmitOutcome, VersionObservation,
};

use handoff::api::{self, ApiError};

/// files 域候选失败名（design/api/domains/files/README.md 动作表与并发恢复段、
/// ADR 0009 errorMapping 登记）。业务结果词汇（missing/relocate/blocked/
/// returned）不在此枚举，见各 Outcome。
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// 参数或字段组合非法。
    Invalid(String),
    /// 候选歧义需按稳定引用选择，附可见候选。
    Clarify(Vec<Candidate>),
    /// 选定范围失效需重选（含二进制上的文本偏移、已移除的引用）。
    Range(String),
    /// 越界、无权或目标不存在；未知权限同样拒绝。
    Denied,
    /// 许可或计划已过有效期。
    Expired,
    /// 来源或授权已被撤回。
    Revoked,
    /// 版本漂移或预期修订与当前不符。
    Stale(String),
    /// 同一去重标识提交了不同输入。
    Conflict(String),
    /// 缺少必需的目标引用或本地未留存。
    Missing(String),
    /// 范围重叠或无法排除占用。
    Busy(String),
    /// 必需能力未知或当前核心不提供（含 Git 缺席）。
    Unsupported(String),
    /// 依赖当前不可核实。
    Unavailable(String),
    /// 结果未知，禁止自动重发，只允许有效读取条件下核对原尝试。
    Unknown,
}

impl Failure {
    /// files 域 README 与 errorMapping 中的候选名。
    pub fn candidate(&self) -> &'static str {
        match self {
            Failure::Invalid(_) => "invalid",
            Failure::Clarify(_) => "clarify",
            Failure::Range(_) => "range",
            Failure::Denied => "denied",
            Failure::Expired => "expired",
            Failure::Revoked => "revoked",
            Failure::Stale(_) => "stale",
            Failure::Conflict(_) => "conflict",
            Failure::Missing(_) => "missing",
            Failure::Busy(_) => "busy",
            Failure::Unsupported(_) => "unsupported",
            Failure::Unavailable(_) => "unavailable",
            Failure::Unknown => "unknown",
        }
    }

    /// ADR 0009 errorMapping 的 canonical 线上码。
    pub fn canonical(&self) -> &'static str {
        match self {
            Failure::Invalid(_) => api::code::INVALID,
            Failure::Clarify(_) | Failure::Range(_) => api::code::TARGET_MISMATCH,
            Failure::Denied => api::code::NOT_PERMITTED,
            Failure::Expired => api::code::AUTHORIZATION_EXPIRED,
            Failure::Revoked => api::code::AUTHORIZATION_WITHDRAWN,
            Failure::Stale(_) => api::code::REVISION_MISMATCH,
            Failure::Conflict(_) => api::code::REQUEST_MISMATCH,
            Failure::Missing(_) => api::code::TARGET_MISSING,
            Failure::Busy(_) => api::code::WRITE_LOCK_HELD,
            Failure::Unsupported(_) => api::code::CAPABILITY_MISSING,
            Failure::Unavailable(_) => api::code::TEMPORARILY_UNAVAILABLE,
            Failure::Unknown => api::code::OUTCOME_UNCERTAIN,
        }
    }

    /// 转换为契约错误模型。
    pub fn api_error(&self, action: &str) -> ApiError {
        let (reason, allowed): (String, &[&str]) = match self {
            Failure::Invalid(detail) => (
                format!("参数或字段组合非法：{detail}。"),
                &["按描述符修正报文", "重读本地状态"],
            ),
            Failure::Clarify(candidates) => (
                format!("目标歧义，有 {} 个可见候选需选择。", candidates.len()),
                &["按稳定引用明确选择", "重读当前目标"],
            ),
            Failure::Range(detail) => (
                format!("选定范围失效需重选：{detail}。"),
                &["重选范围", "保留本地输入"],
            ),
            Failure::Denied => (
                "越界、无权或目标不存在。".to_string(),
                &["重新授权后重读", "仅保留可核实读取"],
            ),
            Failure::Expired => (
                "许可或计划已过有效期。".to_string(),
                &["重新核实并另获批准", "不恢复旧批准"],
            ),
            Failure::Revoked => (
                "来源或授权已被撤回。".to_string(),
                &["停止相关读写", "仅保留可合法显示的出处"],
            ),
            Failure::Stale(detail) => (
                format!("版本漂移或修订不符：{detail}。"),
                &["重读后基于新修订重试", "保留本地输入与选区"],
            ),
            Failure::Conflict(detail) => (
                format!("同一请求标识提交了不同输入：{detail}。"),
                &["沿用原标识与原输入", "换新标识另获批准"],
            ),
            Failure::Missing(detail) => (
                format!("缺少必需的目标引用或本地未留存：{detail}。"),
                &["先明确目标再提交", "不主动扫描或补取"],
            ),
            Failure::Busy(detail) => (
                format!("范围重叠或无法排除占用：{detail}。"),
                &["等待或另选目标", "不换号重发"],
            ),
            Failure::Unsupported(detail) => (
                format!("必需能力未知或当前核心不提供：{detail}。"),
                &["只读降级", "改选已支持的能力"],
            ),
            Failure::Unavailable(detail) => (
                format!("依赖当前不可核实：{detail}。"),
                &["稍后手动重查", "保留现场"],
            ),
            Failure::Unknown => (
                "结果未知，不能推断成功或失败。".to_string(),
                &["在有效读取条件下核对原尝试", "禁止自动重发"],
            ),
        };
        ApiError::new(self.canonical(), reason, Some(action.to_string()), allowed)
    }
}

pub(crate) fn invalid<T>(detail: impl Into<String>) -> PortResult<T> {
    Err(Failure::Invalid(detail.into()))
}

pub(crate) fn stale<T>(detail: impl Into<String>) -> PortResult<T> {
    Err(Failure::Stale(detail.into()))
}

pub(crate) fn conflict<T>(detail: impl Into<String>) -> PortResult<T> {
    Err(Failure::Conflict(detail.into()))
}

pub(crate) fn missing<T>(detail: impl Into<String>) -> PortResult<T> {
    Err(Failure::Missing(detail.into()))
}
