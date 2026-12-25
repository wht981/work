//! Public API contract v0.1, an independent namespace next to desktop IPC v1.
//! Types mirror the reviewed candidates in design/api/domains/. The desktop
//! commands, records and generated files are unchanged; consumers of this
//! namespace negotiate version and capabilities before any call.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub mod chat;
pub mod coordination;
pub mod delivery;
pub mod events;
pub mod execution;
pub mod files;
pub mod harness;
pub mod project;

pub const API_VERSION: &str = "0.1";

// Stable wire codes. The internal judgement names Denied, Conflict, Revoked,
// Expired, Stale, Busy, NotSent, Unknown and Accepted stay inside the core and
// must not become API codes (design/api/v0.1/COMPATIBILITY.md).
pub mod code {
    pub const SENDER: &str = "sender";
    pub const INVALID: &str = "invalid";
    pub const UNSUPPORTED_VERSION: &str = "unsupported_version";
    pub const CAPABILITY_MISSING: &str = "capability_missing";
    pub const READ_ONLY: &str = "read_only";
    pub const ACTION_UNKNOWN: &str = "action_unknown";
    pub const TARGET_MISSING: &str = "target_missing";
    pub const TARGET_MISMATCH: &str = "target_mismatch";
    pub const NOT_PERMITTED: &str = "not_permitted";
    pub const REVISION_MISMATCH: &str = "revision_mismatch";
    pub const REQUEST_MISMATCH: &str = "request_mismatch";
    pub const AUTHORIZATION_EXPIRED: &str = "authorization_expired";
    pub const AUTHORIZATION_WITHDRAWN: &str = "authorization_withdrawn";
    pub const AUTHORIZATION_SPENT: &str = "authorization_spent";
    pub const WRITE_LOCK_HELD: &str = "write_lock_held";
    pub const SESSION_UNAVAILABLE: &str = "session_unavailable";
    pub const OUTCOME_UNCERTAIN: &str = "outcome_uncertain";
    pub const TEMPORARILY_UNAVAILABLE: &str = "temporarily_unavailable";
}

/// Every failure carries a stable code, a human reason, the scope it applies
/// to and the actions the caller may still take.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApiError {
    pub code: String,
    pub reason: String,
    pub scope: Option<String>,
    pub allowed: Vec<String>,
}

impl ApiError {
    pub fn new(
        code: &str,
        reason: impl Into<String>,
        scope: Option<String>,
        allowed: &[&str],
    ) -> Self {
        Self {
            code: code.to_string(),
            reason: reason.into(),
            scope,
            allowed: allowed.iter().map(|s| s.to_string()).collect(),
        }
    }
}

fn error_catalog() -> Value {
    let rows: [(&str, &str, &[&str]); 18] = [
        (
            code::SENDER,
            "调用方身份或来源无法核实。",
            &["重读本地状态", "修正来源后重试"],
        ),
        (
            code::INVALID,
            "报文结构、字段或类型不符合契约。",
            &["按描述符修正报文", "重读本地状态"],
        ),
        (
            code::UNSUPPORTED_VERSION,
            "没有共同支持的协议版本。",
            &["降级到共同版本", "停止写入"],
        ),
        (
            code::CAPABILITY_MISSING,
            "必需能力未知或当前核心不提供。",
            &["只读降级", "改选已支持的能力"],
        ),
        (
            code::READ_ONLY,
            "协商结果为只读，写入与执行被禁止。",
            &["保留本地草稿", "仅查询已登记事实"],
        ),
        (
            code::ACTION_UNKNOWN,
            "动作名不在本版本目录中。",
            &["核对协议版本", "禁用相关入口"],
        ),
        (
            code::TARGET_MISSING,
            "缺少必需的目标引用。",
            &["先明确目标再提交", "保留输入"],
        ),
        (
            code::TARGET_MISMATCH,
            "目标与预期不符或归属冲突。",
            &["重读当前目标", "澄清后重选"],
        ),
        (
            code::NOT_PERMITTED,
            "当前授权不允许该动作。",
            &["申请授权", "仅保留可核实读取"],
        ),
        (
            code::REVISION_MISMATCH,
            "预期修订与当前修订不一致。",
            &["重读后基于新修订重试", "保留本地输入"],
        ),
        (
            code::REQUEST_MISMATCH,
            "同一请求标识提交了不同内容。",
            &["沿用原标识与原内容", "换新标识另获批准"],
        ),
        (
            code::AUTHORIZATION_EXPIRED,
            "许可或能力依据已过有效期。",
            &["重新核实并另获批准", "不恢复旧批准"],
        ),
        (
            code::AUTHORIZATION_WITHDRAWN,
            "许可或来源已被撤回。",
            &["停止相关读写", "仅保留可合法显示的事实"],
        ),
        (
            code::AUTHORIZATION_SPENT,
            "单次许可已被原尝试核销。",
            &["新批准另建尝试", "查原尝试"],
        ),
        (
            code::WRITE_LOCK_HELD,
            "目标线程写权被占用。",
            &["等待或另选目标", "不重发"],
        ),
        (
            code::SESSION_UNAVAILABLE,
            "原生上下文不可接续或归属待核实。",
            &["重查归属", "另选新开或显式交接"],
        ),
        (
            code::OUTCOME_UNCERTAIN,
            "结果未知，不能推断成功或失败。",
            &["在有效读取条件下核对原尝试", "禁止自动重发"],
        ),
        (
            code::TEMPORARILY_UNAVAILABLE,
            "依赖当前不可核实。",
            &["稍后重读", "保留现场"],
        ),
    ];
    Value::Array(
        rows.iter()
            .map(|(code, reason, allowed)| {
                serde_json::json!({"code": code, "reason": reason, "allowed": allowed})
            })
            .collect(),
    )
}

/// Cross-layer error mapping (ADR 0009). Canonical snake_case codes are the
/// only wire codes. Desktop v1 strings stay byte-identical on the v1 line and
/// are listed here verbatim, including the ones with spaces. Core judgement
/// names stay internal: they document which judgement a code may carry, and
/// must never be sent as codes. Candidate names record the divergent names in
/// the reviewed domain designs; where two domains swap semantics the note
/// says so explicitly instead of silently picking one.
fn error_mapping() -> Value {
    let candidate = |domain: &str, name: &str, meaning: &str| serde_json::json!({"domain": domain, "name": name, "meaning": meaning});
    let row = |code: &str, v1: &[&str], outcomes: &[&str], candidates: Vec<Value>, note: &str| {
        serde_json::json!({
            "code": code,
            "v1": v1,
            "outcomes": outcomes,
            "candidates": candidates,
            "note": note,
        })
    };
    let rows = vec![
        row(code::SENDER, &[], &[], vec![], "无 v1 或候选对应。"),
        row(
            code::INVALID,
            &["conflict or invalid change"],
            &[],
            vec![
                candidate("chat", "invalid", "冻结输入校验失败"),
                candidate("delivery", "CorrectionRequired", "纠正缺前件"),
                candidate("delivery", "NoSupport", "决定无支持依据"),
                candidate("delivery", "ExplainDisagreement", "分歧未说明"),
                candidate("delivery", "Unsupported", "不支持的状态，整批不落账"),
                candidate("events", "invalid", "非法查询条件拒绝"),
                candidate("project", "invalid", "参数或前置非法"),
                candidate("project", "cycle", "前置成环，需修正参数"),
            ],
            "v1 串含空格且合并冲突与非法两种情形，v1 线原样保留；v0.1 拆分为 invalid 与 request_mismatch、revision_mismatch。delivery 用 PascalCase 候选名，仅作映射来源，线上不出现。",
        ),
        row(
            code::UNSUPPORTED_VERSION,
            &[],
            &[],
            vec![candidate(
                "events",
                "unsupported",
                "视图同步中未知版本、必要字段缺失或无法辨认操作，停止增量",
            )],
            "协商阶段拒绝先于目录校验；events 的 unsupported 是同步过程中的同类拒绝。",
        ),
        row(
            code::CAPABILITY_MISSING,
            &[],
            &[],
            vec![
                candidate("project", "unsupported", "缺能力、旧清单、陌生状态或不可解释标记，只读降级并保留未知"),
                candidate("harness", "unsupported", "预览方式不支持或无法证明读取无副作用"),
            ],
            "必需能力未知或缺失时拒绝或只读降级；project 与 harness 的 unsupported 同为缺能力/不支持方式的只读降级提示。",
        ),
        row(code::READ_ONLY, &[], &[], vec![], "协商 verdict 为 read_only 后一切写入与执行。"),
        row(code::ACTION_UNKNOWN, &[], &[], vec![], "动作名不在目录。"),
        row(code::TARGET_MISSING, &[], &[], vec![], "缺必需目标引用。"),
        row(
            code::TARGET_MISMATCH,
            &[],
            &[],
            vec![
                candidate("delivery", "SourceConflict", "同键异内容隔离，不覆盖、不猜最新"),
                candidate("delivery", "Clarify", "版本不唯一或来源含糊，需澄清"),
                candidate("coordination", "clarify", "引用缺失或歧义需澄清"),
                candidate("files", "clarify", "位置候选需选择"),
                candidate("files", "range", "选定范围失效需重选"),
                candidate("project", "ambiguous", "目标歧义需明确"),
                candidate("harness", "ambiguous", "目标歧义，留在原处消歧"),
                candidate("harness", "scope_changed", "选择后范围已变，重读或重定位"),
            ],
            "delivery 的澄清类候选归入本码并在 allowed 中给出澄清动作，属显式兼容映射，源域未改。",
        ),
        row(
            code::NOT_PERMITTED,
            &[],
            &["Denied"],
            vec![
                candidate("coordination", "denied", "无权或不可见统一拒绝"),
                candidate("files", "denied", "越界访问"),
                candidate("events", "denied", "权限过期或越权"),
                candidate("project", "denied", "无权与目标不存在不提供可区分细节"),
                candidate("chat", "denied", "无权不启动"),
                candidate("harness", "denied", "越权或读权不足"),
                candidate("harness", "hidden", "未获读权时不揭示对象是否存在"),
            ],
            "",
        ),
        row(
            code::REVISION_MISMATCH,
            &["stale selection"],
            &["Stale"],
            vec![
                candidate("project", "conflict", "旧修订，即使同值"),
                candidate("chat", "stale", "expectedRevision 与当前状态不符"),
                candidate("coordination", "stale", "旧窗口"),
                candidate("delivery", "RevisionConflict", "旧点修订"),
                candidate("delivery", "Stale", "旧版本"),
                candidate("delivery", "WrongEvidence", "依据错版"),
                candidate("files", "stale", "版本漂移"),
                candidate("execution", "stale", "预期修订过期（演练脚本）"),
                candidate("harness", "stale", "预览依据或目录缓存过期，重读或重定位"),
            ],
            "project 的 conflict 与 chat、coordination 的 stale 同指旧修订；与 request_mismatch 行合看可见两组候选语义互换，映射以含义为准，不按名字合并。",
        ),
        row(
            code::REQUEST_MISMATCH,
            &[],
            &["Conflict"],
            vec![
                candidate("project", "reused", "同号换内容"),
                candidate("chat", "conflict", "同号变参"),
                candidate("coordination", "conflict", "同号换参"),
                candidate("files", "conflict", "同号换输入"),
                candidate("events", "conflict", "同号异参"),
                candidate("harness", "conflict", "同号异参"),
            ],
            "project 的 reused 与 chat、coordination 的 conflict 同指同号换参，与 revision_mismatch 行语义互换。",
        ),
        row(
            code::AUTHORIZATION_EXPIRED,
            &[],
            &["Expired"],
            vec![
                candidate("coordination", "expired", "许可失效"),
                candidate("project", "expired", "许可过期"),
                candidate("harness", "expired", "能力或读权过期"),
            ],
            "",
        ),
        row(
            code::AUTHORIZATION_WITHDRAWN,
            &[],
            &["Revoked"],
            vec![
                candidate("files", "revoked", "来源已撤回"),
                candidate("project", "revoked", "授权或来源撤回"),
            ],
            "",
        ),
        row(
            code::AUTHORIZATION_SPENT,
            &[],
            &[],
            vec![
                candidate("execution", "spent", "单次许可已被原尝试核销（rehearsal.py:86，test_execution.py:89 断言）"),
                candidate("harness", "spent", "单次许可已被原尝试核销（rehearsal.py:176，test_harness.py:204 断言）"),
            ],
            "spent 在 execution 与 harness 的已评审演练脚本中同指许可已耗，语义与作者代码核实一致。",
        ),
        row(
            code::WRITE_LOCK_HELD,
            &["locked"],
            &["Busy"],
            vec![
                candidate("coordination", "busy", "资源占用"),
                candidate("files", "busy", "范围重叠或无法排除占用"),
                candidate("execution", "busy", "写权占用（演练脚本）"),
                candidate("harness", "busy", "写权占用（演练脚本）"),
            ],
            "",
        ),
        row(
            code::SESSION_UNAVAILABLE,
            &[],
            &[],
            vec![
                candidate("harness", "unavailable", "保留归属，当前不可接续"),
                candidate("harness", "conflict", "归属证据冲突，隔离待核实"),
                candidate("harness", "owner_conflict", "Session 归属冲突，重查归属或另选方式"),
            ],
            "",
        ),
        row(
            code::OUTCOME_UNCERTAIN,
            &[],
            &["Unknown"],
            vec![
                candidate("chat", "unknown", "可能已发，结果未知"),
                candidate("coordination", "unknown", "传输中断结果未知"),
                candidate("files", "unknown", "证据不足按未知"),
                candidate("project", "interrupted", "提交中断，先查原结果"),
                candidate("project", "unknown", "提交结果未知"),
            ],
            "结果未知禁止自动重发，只允许在有效读取条件下核对原尝试。",
        ),
        row(
            code::TEMPORARILY_UNAVAILABLE,
            &["unavailable"],
            &[],
            vec![
                candidate("chat", "unavailable", "持久化失败"),
                candidate("files", "unavailable", "来源暂时无法核实"),
                candidate("project", "unavailable", "来源暂时无法核实"),
                candidate("delivery", "Unavailable", "来源不可用"),
                candidate("harness", "offline", "环境离线，旧缓存只可标时间查看"),
            ],
            "unavailable 在 chat 指写入持久化失败、在 files/project 指来源状态，两义保留在候选层；线上按场景选择本码或 session_unavailable。",
        ),
    ];
    serde_json::json!({
        "policy": "canonical 蛇形码是唯一线上错误码；core Outcome 名只作内部判定，永不作为 IPC 错误码；v1 字符串在 v1 线原样保留；候选域名仅登记映射来源。",
        "coverage": "rows 与 nonErrorCandidates 穷尽覆盖以下来源点名的候选错误与结果类别：chat README 写权一节与场景表；coordination README 去重段；project README 提示类别表全表 14 名；files README 动作表与并发恢复段；delivery README RegisterDelivery/RecordDecision/重验段；events README 游标段；harness README 动作、结果和错误表与同号异参段全表 11 名；execution 与 harness 演练脚本的 spent/busy/stale。不在覆盖范围：对象 states 取值（如 Report 的 available/missing/withdrawn、Source 的 available/unavailable/revoked、Session 的归属状态）由各对象 states 文档承载；chat 的 not-sent 是内部结果 NotSent（见 resultOnlyOutcomes）；模拟器 rehearsal/check 脚本其余返回值（saved、created、existing、waiting、preview、relocate、restore、report-only 等）是业务结果词汇，由 #64/#65 模拟器定稿时对照本表映射。",
        "outcomeNames": ["Denied", "Conflict", "Revoked", "Expired", "Stale", "Busy", "NotSent", "Unknown", "Accepted"],
        "resultOnlyOutcomes": ["NotSent", "Accepted"],
        "v1Only": ["hide"],
        "rows": rows,
        "nonErrorCandidates": [
            {"domain": "events", "name": "reset", "kind": "lifecycle", "meaning": "游标过期、快照丢失或无法证明连续，触发重建，不是错误"},
            {"domain": "events", "name": "closed", "kind": "lifecycle", "meaning": "订阅终态，旧句柄不能重开"},
            {"domain": "events", "name": "paused", "kind": "lifecycle", "meaning": "连接中断暂停，重连后从最后游标补读，不是错误"},
            {"domain": "project", "name": "basis", "kind": "waiting", "meaning": "依据缺口，展示可见缺口，不派工"},
            {"domain": "project", "name": "paused", "kind": "waiting", "meaning": "暂停，等待条件满足"},
            {"domain": "project", "name": "blocked", "kind": "waiting", "meaning": "等待条件，不替人判断"},
            {"domain": "chat", "name": "blocked", "kind": "waiting", "meaning": "前置未获准，未启动"},
            {"domain": "harness", "name": "incomplete", "kind": "partial", "meaning": "目录页不完整，返回缺页原因，补页另验"},
        ],
    })
}

/// Canonical public event envelope and the per-domain deviations found in the
/// reviewed candidates. Deviations are adaptation-pending: the mirror keeps
/// the design field names and no consumer may invent missing data.
fn event_envelope() -> Value {
    serde_json::json!({
        "canonical": {
            "idField": "eventId",
            "timestampField": "occurredAt",
            "rule": "公共事件以事件标识去重、以修订和时间戳排序；缺时间戳的事件按修订排序，消费方不得编造时间。",
        },
        "deviations": [
            {"domain": "events", "events": ["ViewChanged"], "issue": "身份字段为 id 而非 eventId，与其余七域不一致", "status": "适配未决：镜像保留设计稿字段，不改 design"},
            {"domain": "chat", "events": ["ChatChanged", "MessageSaved", "CheckpointSaved"], "issue": "无时间戳字段", "status": "适配未决：按 revision 排序，不得编造时间"},
            {"domain": "harness", "events": ["HarnessCapabilitiesChanged", "SessionBound", "SessionAvailabilityChanged"], "issue": "无时间戳字段", "status": "适配未决：按 revision 排序，不得编造时间"},
            {"domain": "project", "events": ["GoalCreated", "ProjectChanged", "TaskChanged"], "issue": "无时间戳字段", "status": "适配未决：按 revision 排序，不得编造时间"},
            {"domain": "coordination", "events": ["ParticipantChanged", "DirectorChanged", "CoordinationChanged", "InvitationChanged"], "issue": "时间戳字段为 at", "status": "适配未决：语义等同 occurredAt，序列化沿用源字段名"},
            {"domain": "files", "events": ["SourceChanged", "MaterialVersionObserved", "ReferenceChanged", "LocationChanged", "GitObserved"], "issue": "时间戳字段为 at", "status": "适配未决：语义等同 occurredAt，序列化沿用源字段名"},
            {"domain": "project", "events": ["TaskLinkChanged"], "issue": "时间戳字段为 at", "status": "适配未决：语义等同 occurredAt，序列化沿用源字段名"},
            {"domain": "delivery", "events": ["DeliveryChanged", "EvidenceChanged", "DecisionPointChanged", "DecisionRecorded"], "issue": "时间戳字段为 recordedAt", "status": "适配未决：语义等同 occurredAt，序列化沿用源字段名"},
        ],
    })
}

/// Contract gaps and modelling tensions recorded from cross-domain review.
/// Open items block nothing in v0.1 but must stay visible to integrators;
/// documented items are resolved by rule and need no source change.
fn gaps() -> Value {
    serde_json::json!([
        {"id": "files-request-id", "topic": "files 只读核对缺登记标识", "detail": "InspectLocation、ReadMaterial、InspectGit 是 external_read 却无 requestId，与核对操作先登记去重标识的规则有张力；未改 files/contract.json。", "status": "open"},
        {"id": "harness-cutoff-revision", "topic": "Session 分叉缺截止修订", "detail": "分叉只保留成对的 sourceSessionId、cutoffId，缺 cutoffRevision，重放与核对精度受限。", "status": "open"},
        {"id": "readme-only-enums", "topic": "枚举值只存在于 README", "detail": "delivery Decision.action（采纳/退回/验收）、execution DecideExecutionGrant.decision（允许/拒绝）、execution Receipt.kind（未发证明/受理/进展/成功/失败/中断）在 contract.json 中是自由 string；v0.1 保持 string 并在此固化候选闭合集，来源缺口待设计稿补齐。", "status": "open"},
        {"id": "events-read-mutates", "topic": "read/read 动作改变视图状态", "detail": "events 域 SubscribeView、CancelView、RebuildView 分类为 read/read 却创建、取消或重建视图；分类含义是不写业务事实、无外部副作用，状态变化限于视图派生。", "status": "documented"},
        {"id": "cross-domain-name-collisions", "topic": "phase/state/active 跨域撞名", "detail": "phase 在 project 与 events 含义不同，state/active 在 chat、project、files 各自封闭；v0.1 按域命名空间保留源名，不跨域合并。", "status": "documented"},
        {"id": "version-three-meanings", "topic": "version 三义", "detail": "Delivery.version 是交付版本、ArtifactVersion.version 是产物版本、Run.targetVersion 是动作目标版本；v0.1 沿用源字段名，由所在类型区分语义。", "status": "documented"},
        {"id": "not-sent-spelling", "topic": "not_sent 拼写归一", "detail": "候选源同时出现 not_sent 与 not-sent 两种写法；v0.1 线上统一蛇形 not_sent，适配层负责归一。", "status": "documented"},
    ])
}

fn permission_description(permission: &str) -> &'static str {
    match permission {
        "read" => "读取本地已登记事实，无外部副作用。",
        "write" => "写入本地事实，本身不产生外部副作用。",
        "approve" => "对许可请求和原生审批作决定。",
        "execute" => "派发有外部效果的动作，每次单独核销许可。",
        "external_read" => "对外只读核实，限已证明无执行副作用的路径。",
        "disclose" => "按批准范围对外披露指定内容。",
        _ => "未登记权限。",
    }
}

pub(crate) fn camel(name: &str) -> String {
    let mut out = String::new();
    let mut upper = false;
    for c in name.chars() {
        if c == '_' {
            upper = true;
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

pub(crate) fn manifest_map(entries: Vec<(String, Value)>) -> Value {
    Value::Object(entries.into_iter().collect::<Map<_, _>>())
}

/// Client greeting: supported protocol versions plus required and optional
/// capability names of the form "<domain>.<permission>".
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApiHello {
    pub client: String,
    pub versions: Vec<String>,
    pub required: Vec<String>,
    pub optional: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Refusal {
    pub capability: String,
    pub code: String,
    pub reason: String,
}

/// Negotiation outcome. `verdict` is one of accepted, read_only, rejected.
/// Read-only downgrade never implies write or execute rights; an unknown
/// required capability is always rejected rather than guessed. In a read-only
/// verdict `granted` contains only read-safe capabilities (read and
/// external_read), so consumers can rely on the verdict alone.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApiWelcome {
    pub protocol: Option<String>,
    pub verdict: String,
    pub granted: Vec<String>,
    pub refused: Vec<Refusal>,
}

pub const VERDICT_ACCEPTED: &str = "accepted";
pub const VERDICT_READ_ONLY: &str = "read_only";
pub const VERDICT_REJECTED: &str = "rejected";

fn capability_names() -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (domain, manifest) in domain_manifests() {
        if let Some(actions) = manifest["actions"].as_object() {
            for action in actions.values() {
                let permission = action["permission"].as_str().unwrap_or_default();
                let name = format!("{domain}.{permission}");
                if !pairs.iter().any(|(n, _)| n == &name) {
                    pairs.push((name, permission.to_string()));
                }
            }
        }
    }
    pairs.sort();
    pairs
}

fn capability_catalog() -> Value {
    Value::Array(
        capability_names()
            .into_iter()
            .map(|(name, permission)| {
                let domain = name.split('.').next().unwrap_or_default();
                serde_json::json!({
                    "name": name,
                    "domain": domain,
                    "permission": permission,
                    "description": permission_description(&permission),
                })
            })
            .collect(),
    )
}

/// The full capability set of this contract build, for cores that implement
/// every v0.1 domain. Real deployments pass their actual subset.
pub fn supported_all() -> Vec<String> {
    capability_names()
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

/// A permission is read-safe when exercising it cannot mutate business facts
/// or cause external side effects: plain read, plus external_read which the
/// contract restricts to paths proven free of execution side effects. Write,
/// approve, execute and disclose are never read-safe.
fn permission_is_read_safe(permission: &str) -> bool {
    matches!(permission, "read" | "external_read")
}

fn capability_is_read_safe(capability: &str) -> bool {
    capability
        .rsplit('.')
        .next()
        .map(permission_is_read_safe)
        .unwrap_or(false)
}

/// Version and capability negotiation. Missing known read capabilities or
/// unknown required capabilities reject the session; missing known write-like
/// capabilities downgrade to read-only. Optional capabilities are never
/// refused, only excluded from the granted set. A read-only verdict grants
/// only read-safe capabilities: write, approve, execute and disclose are
/// withheld even when supported, so the granted set can never contradict the
/// verdict.
pub fn negotiate(hello: &ApiHello, supported: &[String]) -> ApiWelcome {
    let protocol = hello
        .versions
        .iter()
        .find(|v| v.as_str() == API_VERSION)
        .cloned();
    let known: Vec<String> = supported_all();
    let mut refused = Vec::new();
    if protocol.is_none() {
        refused.push(Refusal {
            capability: String::new(),
            code: code::UNSUPPORTED_VERSION.to_string(),
            reason: format!(
                "客户端版本 {:?} 与本契约 {API_VERSION} 无交集。",
                hello.versions
            ),
        });
        return ApiWelcome {
            protocol: None,
            verdict: VERDICT_REJECTED.to_string(),
            granted: vec![],
            refused,
        };
    }
    let mut rejected = false;
    for cap in &hello.required {
        if supported.contains(cap) {
            continue;
        }
        let known_read = known.contains(cap) && cap.ends_with(".read");
        if !known.contains(cap) {
            rejected = true;
        }
        if known_read {
            rejected = true;
        }
        refused.push(Refusal {
            capability: cap.clone(),
            code: code::CAPABILITY_MISSING.to_string(),
            reason: if known.contains(cap) {
                format!("当前核心未提供必需能力 {cap}。")
            } else {
                format!("必需能力 {cap} 不在 v{API_VERSION} 注册表中，无法判断安全降级。")
            },
        });
    }
    let verdict = if refused.is_empty() {
        VERDICT_ACCEPTED
    } else if rejected {
        VERDICT_REJECTED
    } else {
        VERDICT_READ_ONLY
    };
    let granted: Vec<String> = hello
        .required
        .iter()
        .chain(hello.optional.iter())
        .filter(|c| supported.contains(*c))
        .filter(|c| verdict != VERDICT_READ_ONLY || capability_is_read_safe(c))
        .cloned()
        .collect();
    ApiWelcome {
        protocol,
        verdict: verdict.to_string(),
        granted,
        refused,
    }
}

/// What a validated action may do: domain, effect and the capability it
/// consumed. The core still performs its own authorization afterwards.
#[derive(Clone, Debug, PartialEq)]
pub struct ActionGrant {
    pub action: String,
    pub domain: String,
    pub effect: String,
    pub capability: String,
}

fn find_action(name: &str) -> Option<(String, Map<String, Value>)> {
    for (domain, manifest) in domain_manifests() {
        if let Some(entry) = manifest["actions"].as_object().and_then(|a| a.get(name)) {
            return Some((domain, entry.as_object().unwrap().clone()));
        }
    }
    None
}

fn scalar_ok(ty: &str, value: &Value) -> bool {
    match ty {
        "String" => value.is_string(),
        // Match serde's i64 decoding: unsigned JSON numbers above i64::MAX
        // fail to deserialize into the Rust records, so reject them here too.
        "i64" => {
            value.is_i64()
                || value
                    .as_u64()
                    .map(|u| u <= i64::MAX as u64)
                    .unwrap_or(false)
        }
        "bool" => value.is_boolean(),
        "f64" => value.is_number(),
        _ => false,
    }
}

fn value_ok(ty: &str, value: &Value) -> bool {
    if let Some(inner) = ty.strip_prefix("Option<").and_then(|s| s.strip_suffix('>')) {
        return value.is_null() || value_ok(inner, value);
    }
    if let Some(inner) = ty.strip_prefix("Vec<").and_then(|s| s.strip_suffix('>')) {
        return value
            .as_array()
            .map(|a| a.iter().all(|v| value_ok(inner, v)))
            .unwrap_or(false);
    }
    scalar_ok(ty, value)
}

/// Contract-level action validation: negotiation state, action catalog,
/// required targets and field types. A missing required id reference is a
/// target error, never an implied default. Passing this check grants nothing
/// by itself; the core re-checks authorization at execution time.
pub fn check_action(
    welcome: &ApiWelcome,
    action: &str,
    payload: &Value,
) -> Result<ActionGrant, ApiError> {
    if welcome.verdict == VERDICT_REJECTED {
        return Err(ApiError::new(
            code::NOT_PERMITTED,
            "版本或必需能力协商未通过，禁止调用任何动作。",
            None,
            &["重新协商", "停止写入"],
        ));
    }
    let (domain, entry) = find_action(action).ok_or_else(|| {
        ApiError::new(
            code::ACTION_UNKNOWN,
            format!("动作 {action} 不在 v{API_VERSION} 目录中。"),
            None,
            &["核对协议版本", "禁用相关入口"],
        )
    })?;
    let permission = entry["permission"].as_str().unwrap_or_default().to_string();
    let capability = format!("{domain}.{permission}");
    // Defense in depth: a read-only verdict forbids every mutating action no
    // matter what the granted list says, so a polluted or stale granted list
    // can never reopen writes. Local reads and proven side-effect-free
    // external reads stay available.
    if welcome.verdict == VERDICT_READ_ONLY && !permission_is_read_safe(&permission) {
        return Err(ApiError::new(
            code::READ_ONLY,
            format!("协商结果为只读，{action} 需要 {capability}。"),
            Some(action.to_string()),
            &["仅使用已授予的只读能力", "保留草稿"],
        ));
    }
    if !welcome.granted.contains(&capability) {
        let (err_code, reason) = if welcome.verdict == VERDICT_READ_ONLY {
            (
                code::READ_ONLY,
                format!("协商结果为只读，{action} 需要 {capability}。"),
            )
        } else {
            (
                code::CAPABILITY_MISSING,
                format!("未授予能力 {capability}，不能调用 {action}。"),
            )
        };
        return Err(ApiError::new(
            err_code,
            reason,
            Some(action.to_string()),
            &["仅使用已授予能力", "保留草稿"],
        ));
    }
    let fields = entry["fields"].as_object().unwrap();
    let payload = payload.as_object().ok_or_else(|| {
        ApiError::new(
            code::INVALID,
            format!("{action} 的参数必须是命名对象。"),
            Some(action.to_string()),
            &["按描述符修正报文"],
        )
    })?;
    for key in payload.keys() {
        if !fields.contains_key(key) {
            return Err(ApiError::new(
                code::INVALID,
                format!("{action} 收到未知字段 {key}。"),
                Some(action.to_string()),
                &["移除未知字段", "核对协议版本"],
            ));
        }
    }
    for (field, ty) in fields {
        let ty = ty.as_str().unwrap_or_default();
        let required = !ty.starts_with("Option<");
        match payload.get(field) {
            None if required => {
                // requestId is a dedup parameter, not a target reference:
                // report it as a contract error, never as a missing target.
                let err_code = if field.ends_with("Id") && field != "requestId" {
                    code::TARGET_MISSING
                } else {
                    code::INVALID
                };
                return Err(ApiError::new(
                    err_code,
                    format!("{action} 缺少必需字段 {field}。"),
                    Some(action.to_string()),
                    &["明确目标后重新提交", "保留输入"],
                ));
            }
            None => {}
            Some(value) if !value_ok(ty, value) => {
                let err_code = if field.ends_with("Id") && field != "requestId" {
                    code::TARGET_MISMATCH
                } else {
                    code::INVALID
                };
                return Err(ApiError::new(
                    err_code,
                    format!("{action} 的字段 {field} 类型应为 {ty}。"),
                    Some(action.to_string()),
                    &["按描述符修正字段类型"],
                ));
            }
            Some(_) => {}
        }
    }
    Ok(ActionGrant {
        action: action.to_string(),
        domain,
        effect: entry["effect"].as_str().unwrap_or_default().to_string(),
        capability,
    })
}

fn domain_manifests() -> Vec<(String, Value)> {
    vec![
        ("project".to_string(), project::manifest()),
        ("chat".to_string(), chat::manifest()),
        ("harness".to_string(), harness::manifest()),
        ("execution".to_string(), execution::manifest()),
        ("coordination".to_string(), coordination::manifest()),
        ("files".to_string(), files::manifest()),
        ("delivery".to_string(), delivery::manifest()),
        ("events".to_string(), events::manifest()),
    ]
}

/// The public v0.1 descriptor: domains with objects, events and actions,
/// plus the error catalog and capability registry.
pub fn descriptor() -> Value {
    let domains: Map<String, Value> = domain_manifests().into_iter().collect();
    serde_json::json!({
        "version": API_VERSION,
        "domains": domains,
        "errors": error_catalog(),
        "errorMapping": error_mapping(),
        "eventEnvelope": event_envelope(),
        "gaps": gaps(),
        "capabilities": capability_catalog(),
    })
}

macro_rules! api_records {
    ($entries:ident; $($name:ident { $($key:ident : $ty:ty),* $(,)? } $( { $($sk:literal : $sv:literal),* $(,)? } )? => $doc:literal ;)*) => {
        $(
            #[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            pub struct $name { $(pub $key: $ty),* }
        )*
        fn $entries() -> Vec<(String, serde_json::Value)> {
            let mut out = Vec::new();
            $(
                let mut fields = serde_json::Map::new();
                $(fields.insert(crate::api::camel(stringify!($key)), serde_json::Value::from(stringify!($ty).replace(' ', "")));)*
                #[allow(unused_mut)]
                let mut states = serde_json::Map::new();
                $($(states.insert($sk.to_string(), serde_json::Value::from($sv));)*)?
                let mut entry = serde_json::Map::new();
                entry.insert("description".to_string(), serde_json::Value::from($doc));
                entry.insert("fields".to_string(), serde_json::Value::Object(fields));
                entry.insert("states".to_string(), serde_json::Value::Object(states));
                out.push((stringify!($name).to_string(), serde_json::Value::Object(entry)));
            )*
            out
        }
    };
}

macro_rules! api_actions {
    ($entries:ident; $($name:ident($effect:literal, $perm:literal) { $($key:ident : $ty:ty),* $(,)? } => $doc:literal ;)*) => {
        $(
            #[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            pub struct $name { $(pub $key: $ty),* }
        )*
        fn $entries() -> Vec<(String, serde_json::Value)> {
            let mut out = Vec::new();
            $(
                let mut fields = serde_json::Map::new();
                $(fields.insert(crate::api::camel(stringify!($key)), serde_json::Value::from(stringify!($ty).replace(' ', "")));)*
                let mut entry = serde_json::Map::new();
                entry.insert("description".to_string(), serde_json::Value::from($doc));
                entry.insert("effect".to_string(), serde_json::Value::from($effect));
                entry.insert("permission".to_string(), serde_json::Value::from($perm));
                entry.insert("fields".to_string(), serde_json::Value::Object(fields));
                out.push((stringify!($name).to_string(), serde_json::Value::Object(entry)));
            )*
            out
        }
    };
}

pub(crate) use {api_actions, api_records};

#[cfg(test)]
mod tests;
