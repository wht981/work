//! Narrow ports to facts owned by sibling domains and to #70 execution facts.
//! Implementations are wired by #74 on the host side; tests inject pure
//! in-memory mocks. No port implementation here opens accounts, spawns
//! processes, calls models or touches the network.

use handoff::api::coordination::User;
use handoff::api::execution::{Run, ToolReturn};
use handoff::api::ApiError;
use serde::{Deserialize, Serialize};

use super::ActorContext;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerFact {
    pub revision: i64,
    pub deleted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotConfigDraft {
    pub duty: String,
    pub skill_refs: Vec<String>,
    pub tools: Vec<String>,
    pub harness_id: Option<String>,
    pub model_ref: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryDraft {
    pub bot_id: String,
    pub source_ref: String,
    pub scope_ref: String,
    pub content_ref: Option<String>,
    pub expires_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepDraft {
    pub key: String,
    pub purpose: String,
    pub target_ref: String,
    pub input_refs: Vec<String>,
    pub after: Vec<String>,
    pub return_scope_ref: String,
    pub limit_ref: String,
    pub expires_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalDraft {
    pub user_id: String,
    pub scope_ref: String,
    pub origin_ref: String,
    pub origin_kind: String,
    pub bot_id: Option<String>,
    pub config_version: Option<i64>,
    pub director_revision: Option<i64>,
    pub chat_id: Option<String>,
    pub task_id: Option<String>,
    pub reason: String,
    pub impact: String,
    pub uncertainty: Option<String>,
    pub evidence_refs: Vec<String>,
    pub as_of: String,
    pub expires_at: String,
    pub steps: Vec<StepDraft>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceAccess {
    pub readable: bool,
    pub versioned: bool,
    pub revoked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputRefFact {
    pub version: String,
    pub readable: bool,
    pub revoked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitFact {
    pub valid: bool,
    pub remaining_attempts: i64,
    pub chain_remaining_attempts: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetRefFact {
    pub valid: bool,
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepDeliveryFact {
    pub delivery_id: String,
    pub version: String,
    pub verified: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReturnReconcileOutcome {
    pub tool_return: ToolReturn,
    pub queried: bool,
}

/// In-flight runs, assigned unfinished tasks, automations, and all retained
/// attempt IDs (including terminal ones). The last set is fingerprint-only.
pub type BotDeletionFacts = (Vec<String>, Vec<String>, Vec<String>, Vec<String>);

/// Domain facts and host-verified permissions. Management, source read,
/// disclosure, execute, external reconcile and approval are distinct checks.
pub trait CoordinationFactsPort {
    fn verified_user(&self, user_id: &str) -> Option<User>;
    /// Current human session only. Ownership and operation permissions still apply.
    fn bot_management_grant_valid(&self, _actor: &ActorContext, _now_ms: i64) -> bool {
        false
    }
    fn can_create_bot(&self, actor: &ActorContext) -> bool;
    fn can_manage_bot(&self, actor: &ActorContext, owner_id: &str) -> bool;
    fn can_enable_bot(&self, actor: &ActorContext, bot_id: &str) -> bool;
    fn can_manage_team(&self, actor: &ActorContext, owner_id: &str) -> bool;
    fn can_manage_participation(
        &self,
        actor: &ActorContext,
        subject_kind: &str,
        subject_id: &str,
        container_kind: &str,
        container_id: &str,
    ) -> bool;
    fn can_read_scope(&self, actor: &ActorContext, scope_ref: &str) -> bool;
    fn can_write_scope(&self, actor: &ActorContext, scope_ref: &str) -> bool;
    fn can_propose_for(&self, actor: &ActorContext, user_id: &str, scope_ref: &str) -> bool;
    fn object_visible(&self, actor: &ActorContext, kind: &str, id: &str) -> bool;
    /// Bot 对象在配置/身份读取中的可见性（可含范围归属核对）。
    /// 默认调用 object_visible(actor, "Bot", bot_id)；#74 可覆写为更严的范围策略。
    fn can_read_bot_config(&self, actor: &ActorContext, bot_id: &str) -> bool {
        self.object_visible(actor, "Bot", bot_id)
    }
    fn in_scope(&self, container_kind: &str, container_id: &str, scope_ref: &str) -> bool;
    fn container_fact(&self, container_kind: &str, container_id: &str) -> Option<ContainerFact>;
    fn scope_contains(&self, outer_scope: &str, inner_scope: &str) -> bool;

    fn bot_config_draft(&self, config_ref: &str) -> Option<BotConfigDraft>;
    fn model_in_harness(&self, harness_id: &str, model_ref: &str) -> bool;

    /// The caller supplies trusted UTC milliseconds. Scope and source checks
    /// are still required even for a current session grant.
    fn memory_grant_valid(&self, _actor: &ActorContext, _now_ms: i64) -> bool {
        false
    }
    fn memory_draft(&self, draft_ref: &str) -> Option<MemoryDraft>;
    fn source_access(
        &self,
        actor: &ActorContext,
        source_ref: &str,
        scope_ref: &str,
    ) -> SourceAccess;
    fn can_write_memory(&self, actor: &ActorContext, bot_id: &str, owner_id: &str) -> bool;
    fn can_read_memory(&self, actor: &ActorContext, bot_id: &str, scope_ref: &str) -> bool;

    fn proposal_draft(&self, draft_ref: &str) -> Option<ProposalDraft>;
    fn verify_origin(
        &self,
        actor: &ActorContext,
        origin_kind: &str,
        origin_ref: &str,
        bot_id: Option<&str>,
    ) -> bool;
    fn origin_run_id(&self, origin_ref: &str) -> Option<String>;
    fn evidence_readable(&self, actor: &ActorContext, evidence_ref: &str) -> bool;
    fn input_ref_version(&self, actor: &ActorContext, input_ref: &str) -> Option<InputRefFact>;
    fn limit_fact(&self, limit_ref: &str) -> Option<LimitFact>;
    fn target_fact(&self, actor: &ActorContext, target_ref: &str) -> Option<TargetRefFact>;
    fn return_scope_valid(&self, return_scope_ref: &str) -> bool;
    fn return_scope_allows(
        &self,
        return_scope_ref: &str,
        req: &handoff::api::execution::ReturnToolResult,
    ) -> bool;
    fn step_delivery(&self, step_id: &str) -> Option<StepDeliveryFact>;
    fn delivery_version(&self, delivery_id: &str) -> Option<String>;
    fn rule_authorized(&self, trigger_ref: &str, delivery_id: &str, version: &str) -> bool;

    /// Read on one snapshot. None denies both preview and confirmation.
    fn bot_deletion_facts(&self, _bot_id: &str) -> Option<BotDeletionFacts> {
        None
    }
    /// Best-effort display only. Never authorize deletion from these lists.
    fn bot_inflight_runs(&self, bot_id: &str) -> Vec<String>;
    fn bot_unhandled_tasks(&self, bot_id: &str) -> Vec<String>;
    fn bot_automations(&self, bot_id: &str) -> Vec<String>;
    fn proposal_reminder_blocked(&self, actor: &ActorContext, proposal_id: &str) -> Option<String>;
}

/// Narrow bridge to #70 execution authority (Run facts, original Run link,
/// ReturnToolResult and ReconcileToolReturn). Coordination never re-implements
/// permits, single-writer leases, tool-return sends or external lookups.
pub trait ExecutionCoordinationPort {
    /// 返回 Run 事实。`None` 必须同时表示：Run 不存在、当前无读取权限或读取
    /// 失败（任何读取失败/不可核实情形），协调域据此按未知 fail-closed，
    /// 绝不把 `None` 当作原调用已结束或从未发生。#74 桥接 `execution_read_run`
    /// 时把任何 Err 映射为 None 即可满足该 fail-closed 契约。
    fn run(&self, run_id: &str) -> Option<Run>;
    fn link_run_origin(&mut self, child_run_id: &str, parent_run_id: &str) -> Result<(), ApiError>;
    fn return_tool_result(
        &mut self,
        actor: &ActorContext,
        now: &str,
        req: &handoff::api::execution::ReturnToolResult,
    ) -> Result<ToolReturn, ApiError>;
    fn reconcile_tool_return(
        &mut self,
        actor: &ActorContext,
        now: &str,
        req: &handoff::api::execution::ReconcileToolReturn,
    ) -> Result<ReturnReconcileOutcome, ApiError>;
}

/// Fail-closed execution bridge until #74 wires #70.
pub struct NoExecutionBridge;

impl ExecutionCoordinationPort for NoExecutionBridge {
    fn run(&self, _run_id: &str) -> Option<Run> {
        None
    }
    fn link_run_origin(
        &mut self,
        _child_run_id: &str,
        _parent_run_id: &str,
    ) -> Result<(), ApiError> {
        Err(ApiError::new(
            handoff::api::code::NOT_PERMITTED,
            "执行域桥接未接入。",
            None,
            &["仅保留本地建议", "由集成方接入 #70"],
        ))
    }
    fn return_tool_result(
        &mut self,
        _actor: &ActorContext,
        _now: &str,
        _req: &handoff::api::execution::ReturnToolResult,
    ) -> Result<ToolReturn, ApiError> {
        Err(ApiError::new(
            handoff::api::code::CAPABILITY_MISSING,
            "原通道交还能力未接入，仅保留获准报告。",
            None,
            &["直接查看报告", "禁止自动另派分析"],
        ))
    }
    fn reconcile_tool_return(
        &mut self,
        _actor: &ActorContext,
        _now: &str,
        _req: &handoff::api::execution::ReconcileToolReturn,
    ) -> Result<ReturnReconcileOutcome, ApiError> {
        Err(ApiError::new(
            handoff::api::code::CAPABILITY_MISSING,
            "交还核对能力未接入，保持未知。",
            None,
            &["保留未知", "不替代为 Run 核对"],
        ))
    }
}
