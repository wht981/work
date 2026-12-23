//! Domain project (modules 01, 02, 07): workspaces, goals, tasks and the
//! related/assigned marks between tasks and their endpoints.
//! Mirrors design/api/domains/project/contract.json.
use crate::api::{api_actions, api_records};
use serde_json::{Map, Value};

api_records!(object_entries;
    Project { id: String, name: String, revision: i64, archived: bool } =>
        "轻量工作空间，身份独立于名称、路径、仓库和分支。可归档、恢复，不设项目进度。";
    ProjectLink { project_id: String, target_kind: String, target_id: String, revision: i64 } =>
        "项目与来源或对象的可选关联。解除关联不删除文件和其他对象。";
    Goal { id: String, outcome: String, revision: i64 } =>
        "希望发生的改变，可暂时没有计划。与任务多对多。";
    Task {
        id: String, title: String, revision: i64, phase: String, criteria: String,
        review_required: bool, paused: bool, archived: bool, parent_id: Option<String>,
        goal_ids: Vec<String>, delivery_id: Option<String>, decision_id: Option<String>,
        version: Option<String>, reason: Option<String>
    } { "pending": "待开始", "active": "进行中", "review": "待验收", "completed": "已完成", "cancelled": "已取消" } =>
        "持续责任、完成条件和等待原因。暂停、阻塞、归档分别处理，运行成功不代替验收。";
    TaskDependency { task_id: String, prerequisite_id: String, scope: String, condition: String, revision: i64 } =>
        "任务之间的前置依赖与适用范围，不能形成自我依赖。";
    TaskLink { task_id: String, target_kind: String, target_id: String, mark: String, revision: i64 }
        { "related": "相关", "assigned": "负责" } =>
        "Chat、人或 Bot 与任务的关系标记。负责同时意味着相关，不授予权限。";
);

api_records!(event_entries;
    ProjectChanged { event_id: String, project_id: String, revision: i64, intent: String } =>
        "项目记录按修订变化，intent 说明本次意图。";
    GoalCreated { event_id: String, goal_id: String, revision: i64 } => "目标已建立。";
    TaskChanged { event_id: String, task_id: String, revision: i64, intent: String } =>
        "任务记录按修订变化。";
    TaskLinkChanged {
        event_id: String, task_id: String, target_kind: String, target_id: String,
        revision: i64, linked: bool, mark: Option<String>, change_id: String,
        actor_id: String, at: String
    } => "任务关系标记变化，带实际发起者与时间。";
);

api_actions!(action_entries;
    ReadProject("read", "read") { project_id: Option<String>, name: Option<String>, include_archived: bool } =>
        "查项目、已关联对象与归档状态。";
    CreateProject("write", "write") { request_id: String, name: String, source_id: Option<String>, source_revision: Option<i64> } =>
        "空建或用已核实的来源建立项目。";
    ChangeProject("write", "write") { request_id: String, project_id: String, expected_revision: i64, intent: String, name: Option<String> } =>
        "改名、归档或恢复项目，按预期修订去重。";
    SetProjectLink("write", "write") {
        request_id: String, project_id: String, expected_revision: i64, target_kind: String,
        target_id: String, target_revision: i64, linked: bool
    } => "连接或解除项目关联，目录解析与读写另验权限。";
    ReadTask("read", "read") { task_id: Option<String>, goal_id: Option<String>, include_archived: bool } =>
        "查任务树、阶段、依赖、暂停及等待原因。";
    CreateGoal("write", "write") { request_id: String, outcome: String } => "建立目标。";
    CreateTask("write", "write") {
        request_id: String, title: String, criteria: String, review_required: bool,
        goal_ids: Vec<String>, parent_id: Option<String>, parent_revision: Option<i64>
    } => "创建或拆分任务。";
    SetTaskDependency("write", "write") {
        request_id: String, task_id: String, expected_revision: i64, prerequisite_id: String,
        prerequisite_revision: i64, scope: String, condition: Option<String>, linked: bool
    } => "关联或解除前置依赖，拒绝循环依赖。";
    ChangeTask("write", "write") {
        request_id: String, task_id: String, expected_revision: i64, intent: String,
        reason: Option<String>, basis_id: Option<String>, version: Option<String>, basis_revision: Option<i64>
    } => "开始、暂停、恢复、提交验收、完成、取消、重开或归档，带依据引用。";
    ReadTaskLinks("read", "read") {
        task_id: Option<String>, target_kind: Option<String>, target_id: Option<String>,
        mark: Option<String>, history: bool
    } => "分别从任务和端点查询相关项、负责项及变更来源。";
    SetTaskLink("write", "write") {
        request_id: String, task_id: String, target_kind: String, target_id: String,
        expected_revision: i64, linked: bool, mark: Option<String>
    } => "在指定两端之间设为相关、负责、退回相关或解除。同值重试不产生第二条关系。";
    TransferTaskLink("write", "write") {
        request_id: String, task_id: String, from_kind: String, from_id: String, from_revision: i64,
        to_kind: String, to_id: String, to_revision: i64
    } => "把负责标记从一端移到另一端，不转移权限、记忆或旧回执。";
    PreviewRemoval("read", "read") { object_kind: String, object_id: String } =>
        "查询删除影响，不触发磁盘清理。";
    ConfirmRemoval("write", "write") {
        request_id: String, object_kind: String, object_id: String, expected_revision: i64, preview_id: String
    } => "按目标修订和预览引用确认删除。";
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
