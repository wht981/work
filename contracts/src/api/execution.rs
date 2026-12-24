//! Domain execution (modules 09, 10): scopes, grants, approvals, runs,
//! stops, tool returns and receipts. Mirrors design/api/domains/execution/contract.json.
use crate::api::{api_actions, api_records};
use serde_json::{Map, Value};

api_records!(object_entries;
    Run {
        id: String, request_id: String, revision: i64, state: String, actor_id: String,
        scope_id: String, grant_id: String, target_version: String, origin_id: String,
        message_id: Option<String>, chat_id: Option<String>, session_id: Option<String>,
        harness_id: Option<String>, bot_id: Option<String>, parent_run_id: Option<String>,
        retry_of: Option<String>, delivery_ids: Option<Vec<String>>, native_run_id: Option<String>,
        checked_at: Option<String>
    } {
        "unknown": "可能已发，尚无可核实的受理或终态依据",
        "not_sent": "已确认未发并持久记录",
        "accepted": "已核实受理，终态待核实",
        "succeeded": "有对应版本的成功终态依据",
        "failed": "有对应版本的失败终态依据",
        "interrupted": "有对应尝试的中断确认"
    } =>
        "一次执行尝试，绑定单次许可与冻结输入。重新批准的尝试可引用前次运行。";
    Receipt {
        id: String, run_id: String, source_id: String, event_id: String, target_version: String,
        kind: String, evidence_id: String, observed_at: String, run_revision: i64
    } =>
        "回执指出哪一次尝试被接手，按来源和事件身份去重，不复活已耗许可。";
    ExecutionScope {
        id: String, revision: i64, actor_id: String, origin_id: String, action: String,
        account_id: String, profile_id: String, target_id: String, target_version: String,
        content_ref: String, route_ref: String, capability_revision: i64, limits_ref: String,
        expires_at: String
    } =>
        "提交时冻结的执行范围：参与者、来源、目标版本、内容、路由、能力修订与限制。";
    ExecutionGrant {
        id: String, revision: i64, scope_id: String, scope_revision: i64, authority_id: String,
        permission: String, expires_at: String, revoked: bool, spent_by: Option<String>
    } =>
        "单次许可，绑定范围修订，一次派发核销一份。撤权与过期分别记录。";
    RunApproval {
        id: String, run_id: String, revision: i64, route_id: String, item_id: String,
        native_approval_id: String, scope_id: String, expires_at: String, state: String
    } =>
        "运行中的原生审批请求。答复只适用于原来的具体请求，不能跨代复用。";
    RunStop {
        id: String, run_id: String, route_id: String, revision: i64, state: String,
        effects_ref: Option<String>
    } =>
        "中断请求与停止确认分开记录，已发生的效果单独核对。";
    ToolReturn {
        id: String, run_id: String, call_id: String, review_run_id: String, delivery_id: String,
        version: String, route_id: String, revision: i64, state: String
    } =>
        "受控工具调用交回的结果引用，指向获准交付版本。";
);

api_records!(event_entries;
    RunChanged {
        event_id: String, run_id: String, state: String, receipt_id: Option<String>,
        revision: i64, occurred_at: String
    } => "尝试状态按修订变化，旧未知响应不得回退较新记录。";
    ReceiptRecorded { event_id: String, run_id: String, receipt_id: String, revision: i64, occurred_at: String } =>
        "回执已按原尝试入账。";
    ExecutionGrantChanged { event_id: String, grant_id: String, revision: i64, occurred_at: String } =>
        "许可状态变化。";
    RunApprovalChanged {
        event_id: String, approval_id: String, run_id: String, state: String,
        revision: i64, occurred_at: String
    } => "原生审批状态变化。";
    RunStopChanged {
        event_id: String, stop_id: String, run_id: String, state: String,
        revision: i64, occurred_at: String
    } => "中断状态变化。";
    ToolReturnChanged {
        event_id: String, return_id: String, run_id: String, state: String,
        revision: i64, occurred_at: String
    } => "工具交回状态变化。";
);

api_actions!(action_entries;
    ReadRun("read", "read") {
        request_id: Option<String>, run_id: Option<String>, message_id: Option<String>
    } => "按提交标识、尝试或消息查已登记的尝试，仅本地读。";
    ReadExecutionScope("read", "read") { scope_id: String } => "读取冻结的执行范围。";
    RequestExecutionApproval("write", "write") { request_id: String, expected_revision: i64, scope_id: String } =>
        "请求批准一个冻结范围，不产生外部效果。";
    DecideExecutionGrant("approve", "approve") {
        request_id: String, expected_revision: i64, scope_id: String, decision: String
    } => "本人批准、缩小范围或拒绝。仅核心核销许可。";
    RevokeExecutionGrant("write", "write") { request_id: String, expected_revision: i64, grant_id: String } =>
        "撤权阻止新行动，无法撤回已产生的外部动作。";
    AnswerRunApproval("approve", "approve") {
        request_id: String, expected_revision: i64, approval_id: String, decision: String
    } => "答复指定原生审批，绑定具体连接和审批。";
    SubmitRun("dispatch", "execute") { request_id: String, expected_revision: i64, scope_id: String } =>
        "提交一次获准动作。同标识同内容只回已有记录，换内容拒绝。";
    ReconcileRun("query", "external_read") { request_id: String, expected_revision: i64, run_id: String } =>
        "对未知尝试的一次主动只读核对，查询前持久登记操作标识。";
    ReconcileToolReturn("query", "external_read") { request_id: String, return_id: String, expected_revision: i64 } =>
        "核对工具交回的原尝试。";
    StopRun("dispatch", "execute") { request_id: String, expected_revision: i64, run_id: String } =>
        "请求中断一次尝试，停止确认与效果核对分开记录。";
    ReturnToolResult("disclose", "disclose") {
        request_id: String, expected_revision: i64, run_id: String, call_id: String,
        review_run_id: String, delivery_id: String, version: String
    } => "把获准交付版本交回等待中的工具调用。";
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
