//! Domain coordination (modules 03, 13): users, teams, bots, memories,
//! the Director role and coordination proposals.
//! Mirrors design/api/domains/coordination/contract.json.
use crate::api::{api_actions, api_records};
use serde_json::{Map, Value};

api_records!(object_entries;
    User { id: String, name: String, revision: i64 } => "人。名称只用于展示，身份稳定。";
    Team { id: String, name: String, owner_id: String, revision: i64 } =>
        "团队。团队成员、项目参与和执行账户分别核实。";
    Participation {
        subject_kind: String, subject_id: String, container_kind: String, container_id: String,
        present: bool, revision: i64
    } => "参与者与容器的成员关系。参与不继承任务责任和全部历史的访问权。";
    Bot { id: String, owner_id: String, name: String, revision: i64, config_version: i64, state: String }
        { "enabled": "可按权限选择", "disabled": "禁止新派发与自动触发", "deleted": "仅保留允许的历史出处" } =>
        "有长期身份的智能体。换模型保留原身份，停用阻止新派发。";
    BotConfig {
        bot_id: String, version: i64, duty: String, skill_refs: Vec<String>, tools: Vec<String>,
        harness_id: Option<String>, model_ref: Option<String>
    } => "可修订的职责说明、技能、工具需求与默认环境。配置本身不授予工具权限。";
    BotMemory {
        id: String, bot_id: String, source_ref: String, scope_ref: String,
        content_ref: Option<String>, expires_at: String, revision: i64
    } => "按来源、可见范围、修订和保留规则读写的记忆，可纠正或删除。";
    Director {
        user_id: String, scope_ref: String, bot_id: Option<String>, revision: i64,
        expires_at: Option<String>
    } => "协调角色，一次指定关联一个服务对象、一个 Bot 和协调范围。换任不移交旧许可。";
    CoordinationProposal {
        id: String, revision: i64, user_id: String, scope_ref: String, origin_ref: String,
        origin_kind: String, bot_id: Option<String>, config_version: Option<i64>,
        director_revision: Option<i64>, chat_id: Option<String>, task_id: Option<String>,
        reason: String, impact: String, uncertainty: Option<String>, evidence_refs: Vec<String>,
        step_ids: Vec<String>, as_of: String, expires_at: String, state: String
    } { "open": "可阅读或澄清", "selected": "已选方案，仍需逐步核权", "withdrawn": "不再提出新步骤", "stale": "需重新预览" } =>
        "跨环境分工建议。建议不派发，确认后由对应模块逐步核权。";
    CoordinationStep {
        id: String, proposal_id: String, purpose: String, target_ref: String, input_refs: Vec<String>,
        after: Vec<String>, return_scope_ref: String, limit_ref: String, expires_at: String
    } =>
        "分工中的一步：目标、输入、次序与交还范围，各自有期限。";
    DirectorInvitation {
        proposal_id: String, user_id: String, revision: i64, not_before: String, muted: bool
    } => "提醒约定。隐藏提示只改变邀请时机。";
);

api_records!(event_entries;
    ParticipantChanged { event_id: String, kind: String, target_ref: String, revision: i64, at: String } =>
        "参与者或成员关系变化。";
    DirectorChanged { event_id: String, user_id: String, scope_ref: String, revision: i64, at: String } =>
        "协调角色变化。";
    CoordinationChanged { event_id: String, proposal_id: String, revision: i64, state: String, at: String } =>
        "分工建议状态变化。";
    InvitationChanged { event_id: String, proposal_id: String, user_id: String, revision: i64, at: String } =>
        "提醒约定变化。";
);

api_actions!(action_entries;
    ReadCoordination("read", "read") {
        scope_ref: String, view: String, target_ref: Option<String>, page_ref: Option<String>
    } => "查身份、角色、团队成员、配置历史、建议与提醒约定。";
    SaveBot("write", "write") {
        request_id: String, bot_id: Option<String>, expected_revision: i64, name: String, config_ref: String
    } => "创建 Bot 或修订配置。同名、同模型或同技能不合并身份。";
    ChangeBotState("write", "write") {
        request_id: String, bot_id: String, expected_revision: i64, state: String, impact_ref: Option<String>
    } => "停用、重新启用或删除 Bot。停用不重派任务。";
    SaveTeam("write", "write") {
        request_id: String, team_id: Option<String>, expected_revision: i64, name: String
    } => "创建或改名团队。";
    SetParticipation("write", "write") {
        request_id: String, subject_kind: String, subject_id: String, container_kind: String,
        container_id: String, container_revision: i64, present: bool, expected_revision: i64
    } => "维护参与关系。";
    ChangeBotMemory("write", "write") {
        request_id: String, bot_id: String, memory_id: Option<String>, expected_revision: i64,
        operation: String, draft_ref: Option<String>
    } => "保存、纠正或删除指定记忆。";
    SetDirector("write", "write") {
        request_id: String, user_id: String, scope_ref: String, expected_revision: i64,
        bot_id: Option<String>, expires_at: Option<String>
    } => "指定、更换或解除协调角色。";
    ProposeCoordination("write", "write") {
        request_id: String, draft_ref: String, supersedes_id: Option<String>, expected_revision: i64
    } => "提出跨环境分工与依赖建议。";
    SelectCoordination("write", "write") {
        request_id: String, proposal_id: String, expected_revision: i64, choice: String
    } => "选择或退回建议，转交动作仍走相应模块。";
    SetInvitation("write", "write") {
        request_id: String, proposal_id: String, expected_revision: i64, not_before: String, muted: bool
    } => "调整邀请时机。";
);

pub fn manifest() -> Value {
    let mut groups = Map::new();
    groups.insert(
        "objects".to_string(),
        crate::api::manifest_map(object_entries()),
    );
    groups.insert(
        "events".to_string(),
        crate::api::manifest_map(event_entries()),
    );
    groups.insert(
        "actions".to_string(),
        crate::api::manifest_map(action_entries()),
    );
    Value::Object(groups)
}
