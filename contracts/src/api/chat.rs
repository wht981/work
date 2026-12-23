//! Domain chat (modules 04, 05): conversations, messages, targets, drafts
//! and checkpoints. Mirrors design/api/domains/chat/contract.json.
use crate::api::{api_actions, api_records};
use serde_json::{Map, Value};

api_records!(object_entries;
    Chat {
        id: String, revision: i64, title: String, state: String, target_revision: i64,
        target_id: Option<String>, location_id: Option<String>, source_chat_id: Option<String>,
        cutoff_message_id: Option<String>, cutoff_revision: Option<i64>, updated_at: String
    } { "active": "正常", "archived": "已归档" } =>
        "对话有稳定身份和修订。归档只改变可见列表，分叉记录来源与截止点。";
    Message {
        id: String, chat_id: String, revision: i64, sequence: i64, source: String,
        author_id: Option<String>, source_run_id: Option<String>, source_ref: Option<String>,
        text: Option<String>, reference_ids: Vec<String>, target_id: Option<String>,
        route_id: Option<String>, created_at: String
    } =>
        "一条消息有一个原始归属、顺序和来源。已发消息保留当时路由，可关联零到多次运行。";
    ChatTarget {
        id: String, chat_id: String, route_id: String, options_id: Option<String>,
        bot_id: Option<String>, bot_config_version: Option<i64>, location_id: Option<String>
    } =>
        "下一条的目标：路由、可选选项、指定 Bot 及配置版本、默认工作位置。";
    Draft { id: String, chat_id: String, revision: i64, text: String, reference_ids: Vec<String> } =>
        "未提交草稿，修订用于防止旧窗口覆盖新稿。";
    Checkpoint {
        id: String, chat_id: String, draft_id: String, draft_revision: i64, anchor: i64,
        focus: i64, scroll_top: f64, focus_area: String, material_id: Option<String>,
        material_version_id: Option<String>, position_id: Option<String>, saved_at: String
    } =>
        "可保存的目标引用、材料版本、位置及草稿修订。换版后需重新定位。";
);

api_records!(event_entries;
    ChatChanged { event_id: String, chat_id: String, revision: i64, change: String } =>
        "对话记录按修订变化。";
    MessageSaved { event_id: String, chat_id: String, message_id: String, revision: i64 } =>
        "消息已保存。";
    CheckpointSaved {
        event_id: String, chat_id: String, checkpoint_id: String, draft_id: String, draft_revision: i64
    } => "接续点已保存。";
);

api_actions!(action_entries;
    ReadChat("read", "read") {
        view: String, chat_id: Option<String>, message_id: Option<String>, checkpoint_id: Option<String>,
        cursor_id: Option<String>, limit: Option<i64>, route_id: Option<String>, options_id: Option<String>,
        bot_id: Option<String>, bot_config_version: Option<i64>, location_id: Option<String>
    } =>
        "列对话、分页读消息、查关联运行、历史路由与接续点。零外部查询。";
    CreateChat("write", "write") {
        request_id: String, title: String, source_chat_id: Option<String>, expected_revision: Option<i64>,
        cutoff_message_id: Option<String>, cutoff_revision: Option<i64>, reference_ids: Vec<String>
    } => "创建或分叉对话，写入原话不触发模型。";
    ChangeChat("write", "write") {
        request_id: String, chat_id: String, expected_revision: i64, change: String, impact_id: Option<String>
    } => "归档、恢复或删除对话，按预期修订校验。";
    SelectChatTarget("write", "write") {
        request_id: String, chat_id: String, expected_revision: i64,
        target_id: Option<String>, location_id: Option<String>
    } => "确认下一条的目标。仅选择不创建、恢复或中断线程。";
    SaveMessage("write", "write") {
        request_id: String, chat_id: String, expected_revision: i64, text: String,
        reference_ids: Vec<String>, target_id: Option<String>, draft_revision: Option<i64>
    } => "保存原话和目标选择，冻结正文修订与引用。";
    CorrectMessageTarget("write", "write") {
        request_id: String, chat_id: String, message_id: String, expected_revision: i64, target_id: String
    } => "纠正消息关联的目标，只新增修订，不改旧消息。";
    SaveCheckpoint("write", "write") {
        request_id: String, chat_id: String, draft_id: String, expected_revision: i64, text: String,
        reference_ids: Vec<String>, anchor: i64, focus: i64, scroll_top: f64, focus_area: String,
        material_id: Option<String>, material_version_id: Option<String>, position_id: Option<String>
    } => "保存草稿与位置为接续点。";
    RelocateCheckpoint("write", "write") {
        request_id: String, chat_id: String, checkpoint_id: String, expected_revision: i64,
        material_id: String, material_version_id: String, position_id: String
    } => "材料换版后确认重新定位。";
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
