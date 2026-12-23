//! Domain delivery (modules 11, 12): artifacts, reports, deliveries,
//! evidence, decision points and decisions.
//! Mirrors design/api/domains/delivery/contract.json.
use crate::api::{api_actions, api_records};
use serde_json::{Map, Value};

api_records!(object_entries;
    Artifact { id: String, current_version: Option<String>, revision: i64 } =>
        "产物可有多个版本。";
    ArtifactVersion {
        id: String, artifact_id: String, version: String,
        material_id: Option<String>, material_version_id: Option<String>
    } => "产物版本，可引用材料版本作为内容来源。";
    Report {
        id: String, source_id: String, account_id: String, external_id: String, event_id: String,
        observed_at: String, recorded_at: String, text_ref: Option<String>, state: String, revision: i64
    } { "available": "可按权限查阅", "missing": "来源缺失", "withdrawn": "来源已撤回" } =>
        "外部报告按来源、账户、外部对象和事件身份辨认，无需本地尝试。";
    Delivery {
        id: String, version: String, revision: i64, artifact_version_ids: Vec<String>,
        report_ids: Vec<String>, recipient_id: String, criteria: String, task_ids: Vec<String>,
        run_id: Option<String>, receipt_id: Option<String>, supersedes_id: Option<String>,
        recorded_at: String
    } =>
        "把特定版本、报告、交还条件和出处交给接收方。旧版本证据不能证明当前版本。";
    Evidence {
        id: String, report_id: String, target_id: String, version: String, criterion: String,
        method: String, finding: String, supersedes_id: Option<String>, revision: i64
    } => "依据记录哪条来源记录支持哪个对象、版本和判断。";
    DecisionPoint {
        id: String, group_id: String, delivery_id: String, target_id: String, version: String,
        criterion: String, revision: i64, state: String, decision_id: Option<String>
    } {
        "pending": "等待本人判断", "deferred": "保留问题，暂停邀请", "adopted": "已采纳建议，未验收",
        "returned": "已记录本地退回意见", "accepted": "本人已按该版本和标准验收"
    } => "一项待决定事项可以涉及多份交付。";
    Decision {
        id: String, point_id: String, delivery_id: String, target_id: String, version: String,
        criterion: String, actor_id: String, action: String, evidence_ids: Vec<String>,
        reason: String, revision: i64, supersedes_id: Option<String>, recorded_at: String
    } =>
        "决定绑定判断人、适用对象与版本、标准、依据和修订。退回不派工，验收不授权发布。";
);

api_records!(event_entries;
    DeliveryChanged {
        event_id: String, delivery_id: String, version: String, revision: i64, recorded_at: String
    } => "交付记录按修订变化。";
    EvidenceChanged {
        event_id: String, delivery_id: String, report_id: String, evidence_id: Option<String>,
        revision: i64, recorded_at: String
    } => "依据关联变化。";
    DecisionPointChanged {
        event_id: String, point_id: String, delivery_id: String, revision: i64, recorded_at: String
    } => "待决定事项状态变化。";
    DecisionRecorded {
        event_id: String, decision_id: String, point_id: String, delivery_id: String,
        version: String, revision: i64, recorded_at: String
    } => "决定已记录。";
);

api_actions!(action_entries;
    ReadDeliveries("read", "read") {
        delivery_ids: Option<Vec<String>>, task_id: Option<String>, after: Option<String>,
        limit: i64, include_history: bool
    } => "列交付、查版本差异、比较分歧。";
    RegisterDelivery("write", "write") {
        request_id: String, report_ids: Vec<String>, artifact_version_ids: Vec<String>,
        recipient_id: String, criteria: String, task_ids: Vec<String>,
        supersedes_id: Option<String>, expected_revision: Option<i64>
    } => "登记手选交付，不要求本地运行。";
    LinkEvidence("write", "write") {
        request_id: String, delivery_id: String, expected_revision: i64, report_id: String,
        target_id: String, version: String, criterion: String, method: String, finding: String,
        supersedes_id: Option<String>, reason: Option<String>
    } => "关联或纠正依据，纠正保留历史。";
    MarkReportUnavailable("write", "write") {
        request_id: String, report_id: String, expected_revision: i64, state: String
    } => "标明报告来源缺失或已撤回。";
    RegroupDecisionPoints("write", "write") {
        request_id: String, point_ids: Vec<String>, expected_revisions: Vec<i64>, operation: String
    } => "拆分或合并待判断范围。";
    RecordDecision("write", "write") {
        request_id: String, point_ids: Vec<String>, expected_revisions: Vec<i64>,
        delivery_ids: Vec<String>, target_ids: Vec<String>, versions: Vec<String>,
        criterion: String, action: String, evidence_ids: Vec<String>, reason: String,
        supersedes_ids: Option<Vec<String>>
    } => "采纳、退回、暂缓、恢复或纠正决定。跨对象应用逐个核实版本和范围。";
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
