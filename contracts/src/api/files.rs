//! Domain files (modules 06, 15): sources, materials, references, work
//! locations and optional Git facts. Mirrors design/api/domains/files/contract.json.
use crate::api::{api_actions, api_records};
use serde_json::{Map, Value};

api_records!(object_entries;
    Source {
        id: String, revision: i64, origin_id: String, account_id: String, root_id: String,
        host_id: Option<String>, state: String, checked_at: String
    } { "available": "已核实可达", "unavailable": "暂时无法核实", "revoked": "来源已撤回" } =>
        "来源按账户、项目、用途划范围。撤回后停止同步和新调用。";
    Material { id: String, source_id: String, object_id: String, revision: i64, version_id: Option<String> } =>
        "一份材料可有多个版本。";
    MaterialVersion {
        id: String, material_id: String, content_id: String, location_id: Option<String>,
        repository_id: Option<String>, commit_id: Option<String>, relative_id: Option<String>,
        observed_at: String
    } => "可核实的材料版本，可带可选的 Git 检出引用。";
    Reference {
        id: String, source_id: String, material_id: String, version_id: String,
        start: Option<i64>, end: Option<i64>, revision: i64, state: String
    } { "selected": "已选择", "removed": "已移除" } =>
        "引用指定来源、对象、版本及可选片段。向他人披露片段另验权限。";
    WorkLocation {
        id: String, revision: i64, source_id: String, source_revision: i64, host_id: String,
        root_id: String, directory_id: String, scope_id: String, project_id: Option<String>,
        project_revision: Option<i64>, repository_id: Option<String>, worktree_id: Option<String>,
        worktree_revision: Option<i64>, checked_at: String
    } =>
        "可验证的工作位置引用：主机、已辨认的目录与获准子范围，可附核实的检出身份。";
    Repository { id: String, host_id: String, root_id: String, revision: i64 } =>
        "本地仓库。";
    Worktree {
        id: String, repository_id: String, directory_id: String, registration_id: String,
        revision: i64, primary: bool, manager: String, harness_id: Option<String>,
        creation_run_id: Option<String>, branch_id: Option<String>, head_id: Option<String>,
        content_id: String, risks: Vec<String>, checked_at: String
    } =>
        "每棵工作树属于一个本地仓库，分别记录管理方和可验证的检出身份。";
    Branch { id: String, repository_id: String, name: String, tip_id: Option<String>, revision: i64 } =>
        "分支指向可变，提交按仓库和对象标识引用。";
    Commit { id: String, repository_id: String, object_id: String } => "提交引用。";
    GitPlan {
        id: String, revision: i64, operation: String, repository_id: String,
        repository_revision: i64, target_id: String, scope_id: String,
        worktree_id: Option<String>, worktree_revision: Option<i64>, branch_id: Option<String>,
        base_id: Option<String>, remote_id: Option<String>, risks: Vec<String>, expires_at: String
    } => "一次 Git 操作的冻结计划，含风险与期限。";
);

api_records!(event_entries;
    SourceChanged { event_id: String, source_id: String, revision: i64, state: String, at: String } =>
        "来源状态变化。";
    MaterialVersionObserved {
        event_id: String, material_id: String, version_id: String, revision: i64, at: String
    } => "观察到新的材料版本。";
    ReferenceChanged { event_id: String, reference_id: String, revision: i64, state: String, at: String } =>
        "引用状态变化。";
    LocationChanged { event_id: String, location_id: String, revision: i64, state: String, at: String } =>
        "工作位置状态变化。";
    GitObserved {
        event_id: String, repository_id: String, revision: i64,
        worktree_id: Option<String>, run_id: Option<String>, at: String
    } => "Git 事实变化，可关联产生它的尝试。";
);

api_actions!(action_entries;
    BrowseMaterials("read", "read") {
        source_id: String, material_id: Option<String>, version_ids: Option<Vec<String>>
    } => "查已知版本与可显示范围，缺失说明原因。";
    RegisterMaterial("write", "write") {
        request_id: String, selection_id: String, source_id: Option<String>, expected_revision: Option<i64>
    } => "登记手选材料。";
    SelectReference("write", "write") {
        request_id: String, material_id: String, version_id: String, expected_revision: i64,
        start: Option<i64>, end: Option<i64>
    } => "选择引用范围。选中整份材料仍要单独确认外发。";
    RemoveReference("write", "write") { request_id: String, reference_id: String, expected_revision: i64 } =>
        "移除引用。";
    PreviewReference("read", "read") { reference_id: String, destination_id: Option<String> } =>
        "预览引用范围与去向。预览不发送。";
    RevokeSource("write", "write") { request_id: String, source_id: String, expected_revision: i64 } =>
        "撤回来源，停止已撤回来源的新读取。";
    InspectLocation("query", "external_read") {
        source_id: String, source_revision: i64, candidate_id: String, scope_id: String,
        project_id: Option<String>, harness_id: Option<String>
    } => "对外只读核实主机、目录和文件版本。";
    ReadMaterial("query", "external_read") {
        location_id: String, location_revision: i64, reference_id: String, expected_revision: i64
    } => "按获准范围读取材料内容。";
    DiscloseReference("disclose", "disclose") {
        request_id: String, reference_id: String, expected_revision: i64, destination_id: String,
        purpose_id: String, run_id: Option<String>
    } => "按批准范围对外披露指定片段。";
    ReadGit("read", "read") { repository_id: String, worktree_id: Option<String> } =>
        "查已知仓库、工作树、管理方、分支、版本和差异。";
    InspectGit("query", "external_read") {
        location_id: String, location_revision: i64, scope_id: String,
        compare_ids: Option<Vec<String>>, run_id: Option<String>
    } => "在获准主机只读核实 Git 状态。";
    PreviewGit("read", "read") {
        operation: String, repository_id: String, target_id: String, scope_id: String,
        base_id: Option<String>, branch_id: Option<String>, remote_id: Option<String>
    } => "预览创建或清理影响，单独确认。";
    SubmitGit("dispatch", "execute") {
        request_id: String, plan_id: String, expected_revision: i64, approval_id: String
    } => "按冻结计划和独立许可提交一次 Git 操作。";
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
