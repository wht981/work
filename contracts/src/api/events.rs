//! Domain events (module 14): query views, cursors and change
//! subscriptions. Mirrors design/api/domains/events/contract.json.
use crate::api::{api_actions, api_records};
use serde_json::{Map, Value};

api_records!(object_entries;
    Cursor { id: String, kind: String, expires_at: String } =>
        "分页或变更游标，失效后重取快照。";
    ViewQuery {
        id: String, entry: String, anchor_id: String, scope_id: String, mode: String,
        term: Option<String>, day: Option<String>, zone: Option<String>, limit: i64
    } => "跨域视图的查询定义。";
    ViewRow {
        id: String, source_kind: String, source_id: String, revision: i64, updated_at: String,
        summary: String, provenance: Vec<String>, gaps: Vec<String>, allowed: Vec<String>,
        version: Option<String>, source_revision: i64
    } =>
        "视图行：来源、修订、摘要、出处、缺口和允许动作。按调用者权限裁剪。";
    ViewPage {
        query_id: String, as_of: String, row_ids: Vec<String>,
        page_cursor_id: Option<String>, change_cursor_id: Option<String>
    } => "一页视图结果与后续游标。";
    ViewSubscription { id: String, query_id: String, state: String, expires_at: String }
        { "live": "允许接收当前范围的变化", "paused": "传递中断，等候补读", "closed": "停止传递，旧订阅不可恢复" } =>
        "有范围的变更订阅，不启动外部轮询。";
    ViewBatch {
        subscription_id: String, from_cursor_id: String, next_cursor_id: String, as_of: String,
        change_ids: Vec<String>, more: bool
    } => "一批变更事件引用，断线按游标补读。";
);

api_records!(event_entries;
    ViewChanged {
        id: String, row_id: String, source_kind: String, source_id: String, revision: i64,
        op: String, value_id: Option<String>, source_revision: i64
    } => "哪个可见对象的哪次修订发生变化。";
);

api_actions!(action_entries;
    QueryView("read", "read") { query_id: String, page_cursor_id: Option<String> } =>
        "按确定顺序分页读取视图。";
    SubscribeView("read", "read") { query_id: String, change_cursor_id: String, request_id: String } =>
        "建立有范围的变更订阅。";
    ReadViewChanges("read", "read") { subscription_id: String, change_cursor_id: String } =>
        "按游标补读变化。游标失效重取快照。";
    CancelView("read", "read") { subscription_id: String } => "取消订阅。";
    RebuildView("read", "read") { query_id: String } =>
        "请求重建视图。视图可重建，不能改写源记录。";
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
