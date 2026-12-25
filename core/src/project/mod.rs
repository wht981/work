//! 项目、任务与多对多关联核心模块（#67 / P2-F，设计依据 #44）。
//!
//! 实现 `design/api/domains/project/contract.json` 的全部 14 个动作：
//! ReadProject、CreateProject、ChangeProject、SetProjectLink、ReadTask、
//! CreateGoal、CreateTask、SetTaskDependency、ChangeTask、ReadTaskLinks、
//! SetTaskLink、TransferTaskLink、PreviewRemoval、ConfirmRemoval。
//! 公共类型复用 `handoff::api::project`（ADR 0009 镜像），不另建一套。
//!
//! 边界：
//! - User/Bot × Project 的参与关系由协调域 `SetParticipation` 唯一维护
//!   （relay 44-45-project-membership），`SetProjectLink` 只接受
//!   Chat/Task/Source，User/Bot 目标一律 `invalid` 拒绝。
//! - 交付验收事实由 #72 拥有，本模块只经 [`DeliveryEvidencePort`] 窄只读
//!   端口核对：端口未接入或事实不符时拒绝写入，绝不把任务标成已完成。
//!   `crate::compose::DeliveryEvidenceAdapter` 用 #72 `DeliveryApi` 的不开事务只读 helper 接线。
//! - Chat/Source 端点的存在、修订与可用状态由 #66/#68 拥有，经
//!   [`TargetCatalogPort`] 核对；TaskLink 端点可见/可写经
//!   [`EndpointAccessPort`] 核对。缺提供方时写入拒绝、读取收缩。
//! - 所有多行写入包在同一 SQLite 事务内，拒绝或冲突时整笔回滚，
//!   去重台账、事实、历史与事件同事务提交。模块初始化用幂等 DDL，
//!   不开第二个数据库文件或连接（已并入 `core/migrations/004.sql`；12 张表全部以
//!   `project_` 前缀命名，7 张原名表已改名消除与 `002.sql` 撞表；[`init`] 保持幂等兼容）。
//!
//! 错误名按项目域 README 原文语义命名（`Failure::candidate()`），
//! 与 `handoff::api::code` canonical 码的映射见 [`Failure::canonical`]：
//! 项目域 `conflict` 指旧修订（映射 revision_mismatch），`reused` 指
//! 同号换参（映射 request_mismatch），与 chat/coordination 域语义互换，
//! 映射以含义为准（ADR 0009 errorMapping）。`basis`/`paused`/`blocked`
//! 是等待类提示（nonErrorCandidates，waiting），不是线上错误码。
mod domain;
mod store;
#[cfg(test)]
mod tests;

pub use domain::{
    init, DenyAllAccess, EndpointAccessPort, LinkWrite, NoDeliveryEvidence, NullTargetCatalog,
    Preview, ProjectDomain, ProjectView, RemovalResult, StoredEvent, TargetCatalogPort, TargetFact,
    TaskLinksResult, TaskView, Waiting,
};
pub use domain::{
    AcceptanceFact, AcceptanceQuery, DecisionFact, DeliveryEvidencePort, DeliveryFact,
    DeliveryQuery, PortOutcome, ReturnFact, ReturnQuery,
};
pub use domain::{
    MARK_ASSIGNED, MARK_RELATED, PHASE_ACTIVE, PHASE_CANCELLED, PHASE_COMPLETED, PHASE_PENDING,
    PHASE_REVIEW,
};

use handoff::api::{self, ApiError};

/// 项目域候选失败名（design/api/domains/project/README.md 提示类别表）。
/// 每个变体标注 canonical 映射来源；waiting 类不是错误。
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// 参数、字段组合或状态迁移非法；前置自环或回路见 [`Failure::Cycle`]。
    Invalid(String),
    /// 目标歧义（如重名项目），附候选供本人按稳定引用选择。
    Ambiguous(Vec<api::project::Project>),
    /// 缺少必需的目标引用（如 CreateTask 引用了不存在的 Goal）。
    TargetMissing(String),
    /// 前置成环（含自环），需修正参数；不泄露路径细节。
    Cycle(String),
    /// 无权或目标不存在，不提供可区分的细节。
    Denied,
    /// 许可或能力依据已过有效期。
    Expired,
    /// 授权或来源已被撤回。
    Revoked,
    /// 项目域语义：旧修订（即使同值也拒绝）。canonical = revision_mismatch。
    Conflict(String),
    /// 项目域语义：同一请求号提交了不同内容。canonical = request_mismatch。
    Reused(String),
    /// 缺能力、陌生状态或不可解释的负责标记：只读降级并保留未知。
    Unsupported(String),
    /// 依赖（如来源状态）当前不可核实。
    Unavailable(String),
    /// 提交中断，先查原结果。
    Interrupted,
    /// 提交结果未知，禁止自动重发。
    Unknown,
    /// 等待类：依据缺口，展示可见缺口，不派工、不替人判断。
    Basis(String),
    /// 等待类：任务暂停，阻止新执行。
    Paused,
    /// 等待类：存在未处置的阻塞项（如未结任务、未交接责任）。
    Blocked(String),
}

impl Failure {
    /// 项目域 README 提示类别表中的候选名。
    pub fn candidate(&self) -> &'static str {
        match self {
            Failure::Invalid(_) => "invalid",
            Failure::Ambiguous(_) => "ambiguous",
            Failure::TargetMissing(_) => "target_missing",
            Failure::Cycle(_) => "cycle",
            Failure::Denied => "denied",
            Failure::Expired => "expired",
            Failure::Revoked => "revoked",
            Failure::Conflict(_) => "conflict",
            Failure::Reused(_) => "reused",
            Failure::Unsupported(_) => "unsupported",
            Failure::Unavailable(_) => "unavailable",
            Failure::Interrupted => "interrupted",
            Failure::Unknown => "unknown",
            Failure::Basis(_) => "basis",
            Failure::Paused => "paused",
            Failure::Blocked(_) => "blocked",
        }
    }

    /// ADR 0009 errorMapping 的 canonical 线上码；waiting 类返回 None，
    /// 由接入层按等待状态展示而非错误。
    pub fn canonical(&self) -> Option<&'static str> {
        match self {
            Failure::Invalid(_) | Failure::Cycle(_) => Some(api::code::INVALID),
            Failure::Ambiguous(_) => Some(api::code::TARGET_MISMATCH),
            Failure::TargetMissing(_) => Some(api::code::TARGET_MISSING),
            Failure::Denied => Some(api::code::NOT_PERMITTED),
            Failure::Expired => Some(api::code::AUTHORIZATION_EXPIRED),
            Failure::Revoked => Some(api::code::AUTHORIZATION_WITHDRAWN),
            Failure::Conflict(_) => Some(api::code::REVISION_MISMATCH),
            Failure::Reused(_) => Some(api::code::REQUEST_MISMATCH),
            Failure::Unsupported(_) => Some(api::code::CAPABILITY_MISSING),
            Failure::Unavailable(_) => Some(api::code::TEMPORARILY_UNAVAILABLE),
            Failure::Interrupted | Failure::Unknown => Some(api::code::OUTCOME_UNCERTAIN),
            Failure::Basis(_) | Failure::Paused | Failure::Blocked(_) => None,
        }
    }

    /// 转换为契约错误模型；waiting 类返回 None。
    pub fn api_error(&self, action: &str) -> Option<ApiError> {
        let code = self.canonical()?;
        let (reason, allowed): (String, &[&str]) = match self {
            Failure::Invalid(detail) | Failure::Cycle(detail) => (
                format!("参数或前置非法：{detail}。"),
                &["修正参数或修改前置", "旧记录不变"],
            ),
            Failure::Ambiguous(_) => (
                "目标歧义，需按稳定引用明确选择。".to_string(),
                &["选择明确目标", "重读当前目标"],
            ),
            Failure::TargetMissing(detail) => (
                format!("缺少必需的目标引用：{detail}。"),
                &["先明确目标再提交", "保留输入"],
            ),
            Failure::Denied => (
                "当前范围不可用或目标不存在。".to_string(),
                &["重新授权后重读", "撤下不可见内容"],
            ),
            Failure::Expired => (
                "许可或能力依据已过有效期。".to_string(),
                &["重新核实并另获批准", "不恢复旧批准"],
            ),
            Failure::Revoked => (
                "授权或来源已被撤回。".to_string(),
                &["停止相关读写", "仅保留可合法显示的事实"],
            ),
            Failure::Conflict(detail) => (
                format!("预期修订与当前修订不一致：{detail}。"),
                &["重读后基于新修订重试", "保留本地输入"],
            ),
            Failure::Reused(detail) => (
                format!("同一请求标识提交了不同内容：{detail}。"),
                &["沿用原标识与原内容", "换新标识另获批准"],
            ),
            Failure::Unsupported(detail) => (
                format!("必需能力未知或当前核心不提供：{detail}。"),
                &["只读降级", "改选已支持的能力"],
            ),
            Failure::Unavailable(detail) => (
                format!("依赖当前不可核实：{detail}。"),
                &["稍后重读", "保留现场"],
            ),
            Failure::Interrupted | Failure::Unknown => (
                "提交结果未知，不能推断成功或失败。".to_string(),
                &["在有效读取条件下核对原尝试", "禁止自动重发"],
            ),
            Failure::Basis(_) | Failure::Paused | Failure::Blocked(_) => unreachable!(),
        };
        Some(ApiError::new(
            code,
            reason,
            Some(action.to_string()),
            allowed,
        ))
    }
}

pub(crate) type PortResult<T> = Result<T, Failure>;

pub(crate) fn invalid<T>(detail: impl Into<String>) -> PortResult<T> {
    Err(Failure::Invalid(detail.into()))
}

pub(crate) fn conflict<T>(detail: impl Into<String>) -> PortResult<T> {
    Err(Failure::Conflict(detail.into()))
}

pub(crate) fn basis<T>(detail: impl Into<String>) -> PortResult<T> {
    Err(Failure::Basis(detail.into()))
}
