//! Domain harness (module 08): execution environments, capabilities,
//! sessions and routes. Mirrors design/api/domains/harness/contract.json.
use crate::api::{api_actions, api_records};
use serde_json::{Map, Value};

api_records!(object_entries;
    Harness {
        id: String, revision: i64, display_name: String, source_id: String, account_id: String,
        profile_id: String, client_version: String, protocol_version: String
    } =>
        "执行环境，按来源、账户和档案辨认。展示名与版本不构成能力证据。";
    Session {
        id: String, chat_id: String, harness_id: String, revision: i64, state: String,
        source_session_id: Option<String>, cutoff_id: Option<String>
    } { "bound": "已核实唯一归属", "unavailable": "保留归属，当前不可接续", "conflict": "归属证据冲突，隔离待核实" } =>
        "原生上下文。每个已绑定的 Session 只归一个 Chat，归属冲突时停止接续。";
    HarnessCapabilities {
        id: String, revision: i64, harness_id: String, scope_id: String, observed_at: String,
        expires_at: String, complete: bool, model_ids: Vec<String>, actions: Vec<String>, evidence_id: String
    } =>
        "能力记录只证明特定来源、账户档案、版本、范围和时间内可用的组合。到期即失效。";
    SessionRoute {
        id: String, chat_id: String, harness_id: String, mode: String, selection: i64,
        scope_id: String, capabilities_id: String, model_id: Option<String>,
        session_id: Option<String>, source_session_id: Option<String>, cutoff_id: Option<String>,
        material_ids: Vec<String>, differences: Vec<String>
    } =>
        "候选路由：接续或新开意图、选择序号、能力引用与披露差异。仅预览不创建线程。";
);

api_records!(event_entries;
    HarnessCapabilitiesChanged {
        event_id: String, harness_id: String, scope_id: String, revision: i64, reason: String
    } => "能力依据变化，迟到响应不恢复已作废的选择。";
    SessionBound {
        event_id: String, session_id: String, chat_id: String, harness_id: String, run_id: String, revision: i64
    } => "原生上下文完成唯一归属绑定。";
    SessionAvailabilityChanged { event_id: String, session_id: String, revision: i64, state: String } =>
        "原生上下文可用性变化。";
);

api_actions!(action_entries;
    ReadHarness("read", "read") { chat_id: String, harness_id: Option<String>, session_id: Option<String> } =>
        "查看已核实的 Harness、原生上下文和适用范围。";
    PreviewSessionRoute("read", "read") {
        chat_id: String, harness_id: String, selection: i64, mode: String, scope_id: String,
        model_id: Option<String>, session_id: Option<String>, source_session_id: Option<String>,
        cutoff_id: Option<String>, material_ids: Vec<String>
    } => "预览新开、接续、分叉或显式交接的候选路由与披露差异。";
    RefreshHarnessCapabilities("query", "external_read") {
        request_id: String, harness_id: String, scope_id: String, selection: i64
    } => "对外只读刷新能力，限已验证无执行副作用的路径。";
    InspectNativeSession("query", "external_read") { request_id: String, session_id: String, scope_id: String } =>
        "核实 Session 唯一归属与当前状态。";
    SubscribeNativeSession("query", "external_read") {
        request_id: String, session_id: String, scope_id: String, until: String
    } => "在期限内接收原生上下文变化，撤权或到期即停止。";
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
