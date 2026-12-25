//! 模块 14 核心：查询视图、事件回放投影、游标、订阅与权限变化同步。
//!
//! 设计依据 `design/api/domains/events/`（#48）与正式公共类型
//! `handoff::api::events`（ADR 0009 镜像）。公共对象/事件/动作类型全部复用
//! `handoff::api`，本模块不另建第二套公共类型；下面定义的 `Reader`、
//! `RowFact`、`IncomingEvent`、端口 trait 等是核心内部/端口适配类型。
//!
//! F9 分类张力（`events-read-mutates`）：contract.json 把五个动作都标为
//! `read/read`。含义是“不写业务事实、无外部副作用”，但 QueryView 会登记
//! 查询与游标，SubscribeView/CancelView/RebuildView 会创建、取消或重建
//! 视图派生状态。因此它们仍按写事务实现：SubscribeView 使用 requestId
//! 幂等键，同号异参 `conflict`，已关闭 `closed`；重放不重复建订阅；
//! RebuildView 在影子构建完成后同一事务原子切换并关闭旧订阅。此张力
//! 供 #74 契约核对。
//!
//! 事件信封差异：`ViewChanged` 身份字段为 `id`（其余 `eventId`）；
//! 时间戳分别可能为 `occurredAt`/`at`/`recordedAt` 或缺失。内部显式
//! 映射并保留缺失时间戳为 `None`，绝不伪造当前时间或填 0 排序。
//!
//! 权威状态边界：本模块只写 `events_*` 派生投影/日志/游标/订阅/去重
//! 台账；任务关联与外部来源事实经 [`SnapshotReadPort`] 获准重读，绝不
//! 直接跨库写其他领域表，也不把事件载荷当作业务事实。
use super::store;
use handoff::api::events::{
    CancelView, QueryView, ReadViewChanges, RebuildView, SubscribeView, ViewBatch, ViewChanged,
    ViewPage, ViewQuery, ViewRow, ViewSubscription,
};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub type DResult<T> = Result<T, Failure>;

/// 候选域结果名（events README）与 canonical 线上码映射见 [`Failure::canonical`]。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Invalid(String),
    Denied,
    Reset(String),
    Closed,
    Paused,
    /// events 域 `conflict` = 同号异参（canonical request_mismatch）。
    Conflict(String),
    TargetMissing(String),
    /// 未知版本/必要字段缺失/无法辨认操作（canonical unsupported_version）。
    Unsupported(String),
    Unavailable(String),
    ForeignArchive,
}

impl Failure {
    pub fn candidate(&self) -> &'static str {
        match self {
            Failure::Invalid(_) => "invalid",
            Failure::Denied => "denied",
            Failure::Reset(_) => "reset",
            Failure::Closed => "closed",
            Failure::Paused => "paused",
            Failure::Conflict(_) => "conflict",
            Failure::TargetMissing(_) => "target_missing",
            Failure::Unsupported(_) => "unsupported",
            Failure::Unavailable(_) => "unavailable",
            Failure::ForeignArchive => "foreign-archive",
        }
    }

    /// canonical 错误码；reset/closed/paused 是生命周期类别而非错误。
    pub fn canonical(&self) -> Option<&'static str> {
        match self {
            Failure::Invalid(_) | Failure::ForeignArchive => Some(handoff::api::code::INVALID),
            Failure::Denied => Some(handoff::api::code::NOT_PERMITTED),
            Failure::Reset(_) | Failure::Closed | Failure::Paused => None,
            Failure::Conflict(_) => Some(handoff::api::code::REQUEST_MISMATCH),
            Failure::TargetMissing(_) => Some(handoff::api::code::TARGET_MISSING),
            Failure::Unsupported(_) => Some(handoff::api::code::UNSUPPORTED_VERSION),
            Failure::Unavailable(_) => Some(handoff::api::code::TEMPORARILY_UNAVAILABLE),
        }
    }

    pub fn api_error(&self, action: &str) -> Option<handoff::api::ApiError> {
        let code = self.canonical()?;
        let (reason, allowed): (String, &[&str]) = match self {
            Failure::Invalid(detail) => (
                format!("查询条件或字段非法：{detail}。"),
                &["修正参数", "重读本地状态"],
            ),
            Failure::ForeignArchive => (
                "事件档案与当前核心档案不一致，已拒绝且不进入本地去重空间。".to_string(),
                &["核对事件档案", "保留本地投影"],
            ),
            Failure::Denied => (
                "权限已撤权、过期或范围不足。".to_string(),
                &["重新授权后重取快照", "不恢复旧句柄"],
            ),
            Failure::Reset(detail) => (
                format!("游标失效或无法证明连续：{detail}。"),
                &["重建视图", "重取快照"],
            ),
            Failure::Closed => (
                "订阅已关闭，旧句柄不可恢复。".to_string(),
                &["重新订阅", "重取快照"],
            ),
            Failure::Paused => (
                "连接中断，订阅暂停等待补读。".to_string(),
                &["重连后从最后游标补读", "必要时重建"],
            ),
            Failure::Conflict(detail) => (
                format!("同一请求号或事件身份提交了不同内容：{detail}。"),
                &["沿用原标识与原内容", "另换标识或回源核实"],
            ),
            Failure::TargetMissing(detail) => (
                format!("缺少必需目标引用：{detail}。"),
                &["先明确目标", "保留输入"],
            ),
            Failure::Unsupported(detail) => (
                format!("未知事件版本、必要字段缺失或无法辨认操作：{detail}。"),
                &["停止增量", "核对协议版本或回源核实"],
            ),
            Failure::Unavailable(detail) => (
                format!("依赖当前不可核实：{detail}。"),
                &["稍后重读", "保留现场"],
            ),
        };
        Some(handoff::api::ApiError::new(
            code,
            reason,
            Some(action.to_string()),
            allowed,
        ))
    }
}

fn db_err<E: std::fmt::Display>(err: E) -> Failure {
    Failure::Unavailable(format!("存储访问失败：{err}"))
}

fn invalid(msg: impl Into<String>) -> Failure {
    Failure::Invalid(msg.into())
}

fn reset(msg: impl Into<String>) -> Failure {
    Failure::Reset(msg.into())
}

/// 视图读取主体与绑定范围（内部身份上下文，不是契约对象）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reader {
    pub archive: String,
    pub principal: String,
    pub account: String,
    pub scope: String,
    pub purpose: String,
}

impl Reader {
    pub fn new(
        archive: impl Into<String>,
        principal: impl Into<String>,
        account: impl Into<String>,
        scope: impl Into<String>,
        purpose: impl Into<String>,
    ) -> Self {
        Self {
            archive: archive.into(),
            principal: principal.into(),
            account: account.into(),
            scope: scope.into(),
            purpose: purpose.into(),
        }
    }
}

/// 权限判定的结果。`revision` 在撤权/重授等授权变化时递增；游标与订阅
/// 绑定首次判定修订，重授后旧句柄一律失效。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessGrant {
    pub allowed: bool,
    pub identity_verified: bool,
    pub revision: i64,
    pub expires_at: i64,
}

impl AccessGrant {
    pub fn allowed(revision: i64, expires_at: i64) -> Self {
        Self {
            allowed: true,
            identity_verified: true,
            revision,
            expires_at,
        }
    }

    pub fn denied(revision: i64) -> Self {
        Self {
            allowed: false,
            identity_verified: true,
            revision,
            expires_at: i64::MAX,
        }
    }
}

/// 权限端口（#70/#71 接线）。`grant` 必须在任何快照/外部读取之前调用；
/// `row_permitted` 对无权限对象返回 false（不泄露存在性或历史）。
pub trait ViewAccessPort {
    fn grant(&self, reader: &Reader, now: i64, query: Option<&ViewQuery>) -> AccessGrant;

    fn row_permitted(&self, _reader: &Reader, _archive: &str, _row: &RowFact) -> bool {
        false
    }

    /// Permission check for the previously visible row of a removal log entry.
    /// Implementations may relax current-link liveness so authorized readers
    /// still receive `remove` after a link is unlinked or anchor-shrunk.
    fn row_permitted_for_removal(&self, reader: &Reader, archive: &str, row: &RowFact) -> bool {
        self.row_permitted(reader, archive, row)
    }
}

/// 默认全允许端口，只用于无权限依赖的接线骨架或正向测试。
pub struct AllowAllAccess {
    pub revision: i64,
    pub expires_at: i64,
}

impl ViewAccessPort for AllowAllAccess {
    fn grant(&self, _reader: &Reader, _now: i64, _query: Option<&ViewQuery>) -> AccessGrant {
        AccessGrant::allowed(self.revision, self.expires_at)
    }

    fn row_permitted(&self, _reader: &Reader, _archive: &str, _row: &RowFact) -> bool {
        true
    }
}

/// 一行获准快照（由来源域/快照端口提供，不是公共契约对象）。
/// `summary_visible=false` 表示仅私有摘要变化：公开行显示空摘要且不因
/// 私有字段变化推进可见顺序/时间/修订。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowFact {
    pub row_id: String,
    pub source_kind: String,
    pub source_id: String,
    pub revision: i64,
    pub source_revision: i64,
    pub updated_at: Option<String>,
    pub summary: String,
    pub provenance: Vec<String>,
    pub gaps: Vec<String>,
    pub allowed: Vec<String>,
    pub version: Option<String>,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default = "default_true")]
    pub summary_visible: bool,
    #[serde(default = "default_audience")]
    pub audience: Vec<String>,
    #[serde(default)]
    pub modes: Vec<String>,
    #[serde(default)]
    pub due_day: Option<String>,
    /// 可选锚点绑定；存在时 `view_visible` 强制与 `ViewQuery.anchor_id` 相等。
    #[serde(default)]
    pub anchor_id: Option<String>,
    /// 可选范围绑定；存在时 `view_visible` 强制与 `ViewQuery.scope_id` 相等。
    #[serde(default)]
    pub scope_id: Option<String>,
}

fn default_true() -> bool {
    true
}

fn default_audience() -> Vec<String> {
    vec![
        "Chat".to_string(),
        "Task".to_string(),
        "Director".to_string(),
    ]
}

impl RowFact {
    pub fn new(
        row_id: impl Into<String>,
        source_kind: impl Into<String>,
        source_id: impl Into<String>,
        revision: i64,
        updated_at: impl Into<String>,
        summary: impl Into<String>,
    ) -> Self {
        let source_kind = source_kind.into();
        let source_id = source_id.into();
        Self {
            row_id: row_id.into(),
            source_kind: source_kind.clone(),
            source_id: source_id.clone(),
            revision,
            source_revision: revision,
            updated_at: Some(updated_at.into()),
            summary: summary.into(),
            provenance: vec![format!("{source_kind}:{source_id}")],
            gaps: vec![],
            allowed: vec![],
            version: None,
            deleted: false,
            summary_visible: true,
            audience: default_audience(),
            modes: vec![],
            due_day: None,
            anchor_id: None,
            scope_id: None,
        }
    }

    pub fn hidden_summary(mut self) -> Self {
        self.summary_visible = false;
        self
    }

    pub fn with_audience(mut self, audience: &[&str]) -> Self {
        self.audience = audience.iter().map(|s| s.to_string()).collect();
        self
    }

    pub fn with_modes(mut self, modes: &[&str]) -> Self {
        self.modes = modes.iter().map(|s| s.to_string()).collect();
        self
    }

    pub fn with_deleted(mut self) -> Self {
        self.deleted = true;
        self
    }
}

/// 来源事件输入（基础设施输入类型，非第二套公共契约类型）。`payload`
/// 保留来源域字段原名，由模块内映射表适配身份/时间戳字段。
#[derive(Clone, Debug, PartialEq)]
pub struct IncomingEvent {
    pub archive: String,
    pub source: String,
    pub account: String,
    pub kind: String,
    pub payload: Value,
    pub epoch: Option<i64>,
}

impl IncomingEvent {
    pub fn new(
        archive: impl Into<String>,
        source: impl Into<String>,
        account: impl Into<String>,
        kind: impl Into<String>,
        payload: Value,
    ) -> Self {
        Self {
            archive: archive.into(),
            source: source.into(),
            account: account.into(),
            kind: kind.into(),
            payload,
            epoch: None,
        }
    }

    pub fn with_epoch(mut self, epoch: i64) -> Self {
        self.epoch = Some(epoch);
        self
    }
}

/// 事件回放结果。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IngestOutcome {
    Applied {
        event_id: String,
        row_ids: Vec<String>,
        txn: i64,
    },
    Replayed,
    Stale,
    Unchanged,
    Quarantined {
        reason: String,
    },
    IgnoredOldEpoch,
}

/// 来源快照读取请求：用于事件失效后的获准重读。
#[derive(Clone, Debug)]
pub struct SourceReadRequest {
    pub archive: String,
    pub source: String,
    pub account: String,
    pub kind: String,
    pub event_id: String,
    pub revision: i64,
    pub payload: Value,
}

#[derive(Clone, Debug)]
pub enum RowsRead {
    Rows(Vec<RowFact>),
    Unavailable(String),
    Unsupported(String),
}

/// TaskLink 单对快照请求（仅按 taskId/targetKind/targetId 重读该对）。
#[derive(Clone, Debug)]
pub struct LinkReadRequest {
    pub archive: String,
    pub source: String,
    pub account: String,
    pub task_id: String,
    pub target_kind: String,
    pub target_id: String,
    pub min_revision: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkFact {
    pub task_id: String,
    pub target_kind: String,
    pub target_id: String,
    pub mark: String,
    pub revision: i64,
    pub updated_at: String,
    pub provenance: Vec<String>,
    /// Owning project anchors for this link (empty = unknown anchor, never a wildcard).
    pub anchor_ids: Vec<String>,
    pub scope_id: Option<String>,
}

/// 关联对快照结论：只有 `ConfirmedAbsent` 才表示来源确认解除；缺端/
/// 不完整/过期/错对一律整批 reset，绝不从事件缺 `mark`/`linked` 推断解绑。
#[derive(Clone, Debug)]
pub enum PairRead {
    Present(LinkFact),
    ConfirmedAbsent { revision: i64 },
    Missing,
    Incomplete(String),
    Stale { revision: i64 },
    WrongPair,
    Unavailable(String),
    Unsupported(String),
}

/// RebuildView 的获准快照读取请求（鉴权之后才可调用）。
#[derive(Clone, Debug)]
pub struct ProjectionReadRequest {
    pub reader: Reader,
    pub archive: String,
    pub query: ViewQuery,
    pub now: i64,
}

/// 窄只读快照端口。实现方由 #74 接线到各权威域；本模块只读不写来源表。
pub trait SnapshotReadPort {
    fn read_rows(&self, req: &SourceReadRequest) -> RowsRead;
    fn read_link_pair(&self, req: &LinkReadRequest) -> PairRead;
    fn read_projection(&self, req: &ProjectionReadRequest) -> RowsRead;
}

/// 分页读取结果：契约 `ViewPage` 加随页返回的完整 `ViewRow`。
#[derive(Clone, Debug, PartialEq)]
pub struct ViewPageResult {
    pub page: ViewPage,
    pub rows: Vec<ViewRow>,
}

/// 变更补读结果：契约 `ViewBatch` 加变化与必要行。
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeBatchResult {
    pub batch: ViewBatch,
    pub changes: Vec<ViewChanged>,
    pub rows: Vec<ViewRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuarantineEntry {
    pub archive: String,
    pub source: String,
    pub account: String,
    pub event_id: String,
    pub reason: String,
    /// 不可逆内容指纹；不保存事件载荷、摘要或旧正文。
    pub fingerprint: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpochChange {
    pub generation: i64,
    pub kind: String,
    pub at: i64,
}

/// 信封映射表：按导出契约记录每种事件的身份字段和时间字段。`ViewChanged`
/// 为 `id`；chat/harness/project 三类无时间戳；其余为 `occurredAt`/`at`/
/// `recordedAt`。表外事件显式拒绝为 `unsupported`。
pub(crate) fn envelope_mapping(
    kind: &str,
) -> Option<(&'static str, &'static str, Option<&'static str>)> {
    let row = match kind {
        "ViewChanged" => ("events", "id", None),
        "ChatChanged" | "MessageSaved" | "CheckpointSaved" => ("chat", "eventId", None),
        "SessionAvailabilityChanged" | "HarnessCapabilitiesChanged" | "SessionBound" => {
            ("harness", "eventId", None)
        }
        "RunChanged"
        | "ReceiptRecorded"
        | "ExecutionGrantChanged"
        | "RunApprovalChanged"
        | "RunStopChanged"
        | "ToolReturnChanged" => ("execution", "eventId", Some("occurredAt")),
        "ProjectChanged" | "GoalCreated" | "TaskChanged" => ("project", "eventId", None),
        "TaskLinkChanged" => ("project", "eventId", Some("at")),
        "DirectorChanged" | "InvitationChanged" | "CoordinationChanged" | "ParticipantChanged" => {
            ("coordination", "eventId", Some("at"))
        }
        "SourceChanged"
        | "MaterialVersionObserved"
        | "ReferenceChanged"
        | "LocationChanged"
        | "GitObserved" => ("files", "eventId", Some("at")),
        "DeliveryChanged" | "EvidenceChanged" | "DecisionPointChanged" | "DecisionRecorded" => {
            ("delivery", "eventId", Some("recordedAt"))
        }
        _ => return None,
    };
    Some(row)
}

/// 内部归一化信封（fixture 同类适配，不冒充公共契约类型）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NormalizedEnvelope {
    pub archive: String,
    pub source: String,
    pub account: String,
    pub kind: String,
    pub event_id: String,
    pub revision: i64,
    pub timestamp: Option<String>,
    pub timestamp_field: Option<&'static str>,
    pub id_field: &'static str,
    pub payload: Value,
    pub content: String,
    pub epoch: Option<i64>,
}

pub(crate) fn normalize_event(event: &IncomingEvent) -> DResult<NormalizedEnvelope> {
    if !store::non_empty(&event.archive)
        || !store::non_empty(&event.source)
        || !store::non_empty(&event.account)
    {
        return Err(Failure::Unsupported("档案、来源或账户为空".to_string()));
    }
    let Some((domain, id_field, timestamp_field)) = envelope_mapping(&event.kind) else {
        return Err(Failure::Unsupported(format!("未知事件类型 {}", event.kind)));
    };
    if event.source != domain {
        return Err(Failure::Unsupported(format!(
            "事件来源 {} 与事件类型 {} 所属域 {} 不一致",
            event.source, event.kind, domain
        )));
    }
    let Some(id_value) = event.payload.get(id_field).and_then(Value::as_str) else {
        return Err(Failure::Unsupported(format!("事件缺少身份字段 {id_field}")));
    };
    if !store::non_empty(id_value) {
        return Err(Failure::Unsupported("事件身份为空".to_string()));
    }
    let revision = if event.kind == "CheckpointSaved" {
        // CheckpointSaved 契约字段为 draftRevision，不往契约外塞 revision。
        event
            .payload
            .get("draftRevision")
            .or_else(|| event.payload.get("revision"))
    } else {
        event.payload.get("revision")
    }
    .and_then(Value::as_i64)
    .filter(|r| *r >= 0)
    .ok_or_else(|| Failure::Unsupported("事件缺少合法 revision/draftRevision".to_string()))?;
    let timestamp = match timestamp_field {
        None => None,
        Some(field) => match event.payload.get(field) {
            None | Some(Value::Null) => None,
            Some(Value::String(value)) if store::non_empty(value) => Some(value.clone()),
            Some(_) => {
                return Err(Failure::Unsupported(format!(
                    "事件时间戳字段 {field} 类型非法"
                )))
            }
        },
    };
    let canonical = json!({
        "kind": event.kind,
        "eventId": id_value,
        "revision": revision,
        "timestamp": timestamp,
        "payload": event.payload,
    });
    let content = serde_json::to_string(&canonical)
        .map_err(|e| Failure::Unsupported(format!("事件内容序列化失败：{e}")))?;
    Ok(NormalizedEnvelope {
        archive: event.archive.clone(),
        source: event.source.clone(),
        account: event.account.clone(),
        kind: event.kind.clone(),
        event_id: id_value.to_string(),
        revision,
        timestamp,
        timestamp_field,
        id_field,
        payload: event.payload.clone(),
        content,
        epoch: event.epoch,
    })
}

fn validate_query(query: &ViewQuery) -> DResult<()> {
    if !store::non_empty(&query.id)
        || !store::non_empty(&query.anchor_id)
        || !store::non_empty(&query.scope_id)
    {
        return Err(invalid("queryId/anchorId/scopeId 不能为空"));
    }
    if !matches!(query.entry.as_str(), "Chat" | "Task" | "Director") {
        return Err(invalid("entry 必须为 Chat、Task 或 Director"));
    }
    if !matches!(
        query.mode.as_str(),
        "links" | "search" | "today" | "unresolved" | "progress" | "members"
    ) {
        return Err(invalid("未知 mode"));
    }
    if !(1..=100).contains(&query.limit) {
        return Err(invalid("limit 必须在 1–100 之间"));
    }
    match query.mode.as_str() {
        "search" => {
            if !query.term.as_deref().map(store::non_empty).unwrap_or(false) {
                return Err(invalid("search 需要非空 term"));
            }
            if query.day.is_some() || query.zone.is_some() {
                return Err(invalid("仅 today 接受 day 与 zone"));
            }
        }
        "today" => {
            if query.term.is_some() {
                return Err(invalid("仅 search 接受 term"));
            }
            let day = query
                .day
                .as_deref()
                .ok_or_else(|| invalid("today 需要 day"))?;
            if !store::valid_day(day) {
                return Err(invalid("day 必须为公历 YYYY-MM-DD"));
            }
            let zone = query
                .zone
                .as_deref()
                .ok_or_else(|| invalid("today 需要 zone"))?;
            if !store::valid_zone(zone) {
                return Err(invalid("zone 必须为 IANA 时区名"));
            }
        }
        _ => {
            if query.term.is_some() || query.day.is_some() || query.zone.is_some() {
                return Err(invalid("该 mode 不接受 term/day/zone"));
            }
        }
    }
    Ok(())
}

fn spec_json(query: &ViewQuery) -> DResult<String> {
    serde_json::to_string(query).map_err(|e| invalid(format!("查询条件序列化失败：{e}")))
}

#[derive(Clone, Debug)]
struct QueryRow {
    archive: String,
    principal: String,
    account: String,
    scope: String,
    purpose: String,
    spec: String,
    epoch: i64,
    rebuilt: bool,
}

#[derive(Clone, Debug)]
struct CursorRow {
    id: String,
    kind: String,
    archive: String,
    principal: String,
    account: String,
    scope: String,
    purpose: String,
    entry: String,
    query_id: String,
    spec: String,
    auth_revision: i64,
    generation: i64,
    query_epoch: i64,
    position: i64,
    offset: i64,
    snapshot_json: Option<String>,
    as_of: String,
    expires_epoch: i64,
    owner_subscription: Option<String>,
}

#[derive(Clone, Debug)]
struct SubRow {
    id: String,
    archive: String,
    principal: String,
    account: String,
    scope: String,
    purpose: String,
    query_id: String,
    spec: String,
    auth_revision: i64,
    generation: i64,
    query_epoch: i64,
    state: String,
    expires_epoch: i64,
    expires_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredBatch {
    batch: ViewBatch,
    changes: Vec<ViewChanged>,
    rows: Vec<ViewRow>,
}

#[derive(Clone, Debug)]
struct DirtyRow {
    archive: String,
    row_id: String,
    old: Option<RowFact>,
    new: Option<RowFact>,
    final_fact: RowFact,
}

#[derive(Clone, Debug)]
struct LogRow {
    seq: i64,
    txn_seq: i64,
    row_id: String,
    old_fact: Option<RowFact>,
    new_fact: Option<RowFact>,
    revision: i64,
    source_kind: String,
    source_id: String,
    source_revision: i64,
}

type RowKey = (String, String);
type SeenKey = (String, String, String, String);

fn load_query(
    conn: &Connection,
    archive: &str,
    query_id: &str,
) -> rusqlite::Result<Option<QueryRow>> {
    conn.query_row(
        "SELECT archive, principal, account, scope, purpose, spec, epoch, rebuilt
         FROM events_queries WHERE archive=?1 AND query_id=?2",
        rusqlite::params![archive, query_id],
        |r| {
            Ok(QueryRow {
                archive: r.get(0)?,
                principal: r.get(1)?,
                account: r.get(2)?,
                scope: r.get(3)?,
                purpose: r.get(4)?,
                spec: r.get(5)?,
                epoch: r.get(6)?,
                rebuilt: r.get::<_, i64>(7)? != 0,
            })
        },
    )
    .optional()
}

fn load_sub(conn: &Connection, id: &str) -> rusqlite::Result<Option<SubRow>> {
    conn.query_row(
        "SELECT id, archive, principal, account, scope, purpose, query_id, spec,
                auth_revision, generation, query_epoch, state, expires_epoch, expires_at
         FROM events_subscriptions WHERE id=?1",
        [id],
        |r| {
            Ok(SubRow {
                id: r.get(0)?,
                archive: r.get(1)?,
                principal: r.get(2)?,
                account: r.get(3)?,
                scope: r.get(4)?,
                purpose: r.get(5)?,
                query_id: r.get(6)?,
                spec: r.get(7)?,
                auth_revision: r.get(8)?,
                generation: r.get(9)?,
                query_epoch: r.get(10)?,
                state: r.get(11)?,
                expires_epoch: r.get(12)?,
                expires_at: r.get(13)?,
            })
        },
    )
    .optional()
}

fn load_cursor(conn: &Connection, id: &str) -> rusqlite::Result<Option<CursorRow>> {
    conn.query_row(
        "SELECT id, kind, archive, principal, account, scope, purpose, entry, query_id, spec,
                auth_revision, generation, query_epoch, position, offset, snapshot_json, as_of,
                expires_epoch, owner_subscription
         FROM events_cursors WHERE id=?1",
        [id],
        |r| {
            Ok(CursorRow {
                id: r.get(0)?,
                kind: r.get(1)?,
                archive: r.get(2)?,
                principal: r.get(3)?,
                account: r.get(4)?,
                scope: r.get(5)?,
                purpose: r.get(6)?,
                entry: r.get(7)?,
                query_id: r.get(8)?,
                spec: r.get(9)?,
                auth_revision: r.get(10)?,
                generation: r.get(11)?,
                query_epoch: r.get(12)?,
                position: r.get(13)?,
                offset: r.get(14)?,
                snapshot_json: r.get(15)?,
                as_of: r.get(16)?,
                expires_epoch: r.get(17)?,
                owner_subscription: r.get(18)?,
            })
        },
    )
    .optional()
}

fn load_log_row(conn: &Connection, seq: i64) -> DResult<Option<LogRow>> {
    let raw = conn
        .query_row(
            "SELECT seq, txn_seq, row_id, old_fact, new_fact, revision,
                    source_kind, source_id, source_revision
             FROM events_log WHERE seq=?1",
            [seq],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, i64>(8)?,
                ))
            },
        )
        .optional()
        .map_err(db_err)?;
    let Some((
        seq,
        txn_seq,
        row_id,
        old_raw,
        new_raw,
        revision,
        source_kind,
        source_id,
        source_revision,
    )) = raw
    else {
        return Ok(None);
    };
    let old_fact = match old_raw {
        Some(t) => Some(
            serde_json::from_str(&t)
                .map_err(|e| Failure::Unavailable(format!("日志旧投影损坏：{e}")))?,
        ),
        None => None,
    };
    let new_fact = match new_raw {
        Some(t) => Some(
            serde_json::from_str(&t)
                .map_err(|e| Failure::Unavailable(format!("日志新投影损坏：{e}")))?,
        ),
        None => None,
    };
    Ok(Some(LogRow {
        seq,
        txn_seq,
        row_id,
        old_fact,
        new_fact,
        revision,
        source_kind,
        source_id,
        source_revision,
    }))
}

fn load_current(conn: &Connection, archive: &str, row_id: &str) -> DResult<Option<RowFact>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT fact FROM events_current WHERE archive=?1 AND row_id=?2",
            rusqlite::params![archive, row_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    match raw {
        None => Ok(None),
        Some(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| Failure::Unavailable(format!("投影行损坏：{e}"))),
    }
}

fn load_projection(conn: &Connection, archive: &str, row_id: &str) -> DResult<Option<RowFact>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT fact FROM events_projection WHERE archive=?1 AND row_id=?2",
            rusqlite::params![archive, row_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    match raw {
        None => Ok(None),
        Some(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| Failure::Unavailable(format!("投影行损坏：{e}"))),
    }
}

fn current_log_head(conn: &Connection) -> DResult<i64> {
    let max: i64 = conn
        .query_row("SELECT COALESCE(MAX(seq), 0) FROM events_log", [], |r| {
            r.get(0)
        })
        .map_err(db_err)?;
    let floor = store::get_meta(conn, "retention_floor", 0).map_err(db_err)?;
    Ok(max.max(floor))
}

fn private_only_equal(old: &RowFact, new: &RowFact) -> bool {
    old.row_id == new.row_id
        && old.source_kind == new.source_kind
        && old.source_id == new.source_id
        && old.provenance == new.provenance
        && old.gaps == new.gaps
        && old.allowed == new.allowed
        && old.version == new.version
        && old.deleted == new.deleted
        && old.summary_visible == new.summary_visible
        && old.audience == new.audience
        && old.modes == new.modes
        && old.due_day == new.due_day
}

/// 去重/隔离台账只保存不可逆指纹，不落事件载荷、摘要或旧正文。
pub(crate) fn content_fingerprint(text: &str) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x9e37_79b9_7f4a_7c15;
    for (index, byte) in text.bytes().enumerate() {
        h1 ^= byte as u64;
        h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
        h2 = h2.rotate_left(7) ^ ((byte as u64) | ((index as u64) << 8));
        h2 = h2.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    }
    h1 ^= text.len() as u64;
    h2 ^= (text.len() as u64).rotate_left(29);
    format!("{h1:016x}{h2:016x}")
}

fn row_matches_mode(row: &RowFact, query: &ViewQuery) -> bool {
    if !row.modes.is_empty() && !row.modes.iter().any(|m| m == &query.mode) {
        return false;
    }
    match query.mode.as_str() {
        "search" => query
            .term
            .as_deref()
            .map(|term| row.summary_visible && row.summary.contains(term))
            .unwrap_or(false),
        "today" => {
            // 按查询日期与端口预计算的本地日界匹配；modes 含 today 不能
            // 绕过日期条件。
            row.due_day.is_some() && row.due_day.as_deref() == query.day.as_deref()
        }
        "links" => row.modes.iter().any(|m| m == "links") || row.source_kind == "TaskLink",
        "unresolved" => row.modes.iter().any(|m| m == "unresolved") || row.source_kind == "Run",
        "progress" => row.modes.iter().any(|m| m == "progress") || row.source_kind == "Task",
        "members" => row.modes.iter().any(|m| m == "members") || row.source_kind == "Membership",
        _ => false,
    }
}

fn public_row(row: &RowFact) -> ViewRow {
    ViewRow {
        id: row.row_id.clone(),
        source_kind: row.source_kind.clone(),
        source_id: row.source_id.clone(),
        revision: row.revision,
        updated_at: row.updated_at.clone().unwrap_or_default(),
        summary: if row.summary_visible {
            row.summary.clone()
        } else {
            String::new()
        },
        provenance: row.provenance.clone(),
        gaps: row.gaps.clone(),
        allowed: row.allowed.clone(),
        version: row.version.clone(),
        source_revision: row.source_revision,
    }
}

pub(crate) fn link_key(task_id: &str, target_kind: &str, target_id: &str) -> String {
    format!("TaskLink|{task_id}|{target_kind}|{target_id}")
}

/// Constant per-anchor TaskLink projection row key, independent of how many
/// project anchors the task currently has.
pub(crate) fn link_anchor_row_key(base: &str, anchor: &str) -> String {
    format!("{base}@{anchor}")
}

fn load_link_row_keys(conn: &Connection, archive: &str, base: &str) -> DResult<Vec<String>> {
    let prefix = format!("{base}@");
    let mut found: HashSet<String> = HashSet::new();
    for table in ["events_projection", "events_current"] {
        let sql = format!(
            "SELECT row_id, fact FROM {table} WHERE archive=?1 AND (row_id=?2 OR instr(row_id, ?3)=1)"
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(rusqlite::params![archive, base, prefix], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(db_err)?;
        for row in rows {
            let (row_id, text) = row.map_err(db_err)?;
            if let Ok(fact) = serde_json::from_str::<RowFact>(&text) {
                if fact.source_id == base {
                    found.insert(row_id);
                }
            }
        }
    }
    let mut keys: Vec<String> = found.into_iter().collect();
    keys.sort();
    Ok(keys)
}

fn link_fact_row(req: &LinkReadRequest, fact: &LinkFact, anchor: &str) -> DResult<RowFact> {
    if fact.task_id != req.task_id
        || fact.target_kind != req.target_kind
        || fact.target_id != req.target_id
    {
        return Err(reset("关联端对快照不匹配"));
    }
    if fact.revision < req.min_revision {
        return Err(reset("关联快照过期"));
    }
    if fact.mark != "related" && fact.mark != "assigned" {
        return Err(Failure::Unsupported(format!(
            "不可解释的负责标记 {}",
            fact.mark
        )));
    }
    if !store::non_empty(&fact.updated_at) {
        return Err(reset("关联快照不完整：缺少更新时间"));
    }
    let base = link_key(&req.task_id, &req.target_kind, &req.target_id);
    Ok(RowFact {
        row_id: link_anchor_row_key(&base, anchor),
        source_kind: "TaskLink".to_string(),
        source_id: base.clone(),
        revision: fact.revision,
        source_revision: fact.revision,
        updated_at: Some(fact.updated_at.clone()),
        summary: fact.mark.clone(),
        provenance: if fact.provenance.is_empty() {
            vec![base]
        } else {
            fact.provenance.clone()
        },
        gaps: vec![],
        allowed: vec!["open".to_string()],
        version: None,
        deleted: false,
        summary_visible: true,
        audience: default_audience(),
        modes: vec!["links".to_string()],
        due_day: None,
        anchor_id: Some(anchor.to_string()),
        scope_id: fact.scope_id.clone(),
    })
}

fn link_tombstone_row(
    old: &RowFact,
    base: &str,
    revision: i64,
    updated_at: Option<String>,
) -> RowFact {
    let rev = revision.max(old.revision);
    RowFact {
        row_id: old.row_id.clone(),
        source_kind: "TaskLink".to_string(),
        source_id: base.to_string(),
        revision: rev,
        source_revision: rev,
        updated_at,
        summary: old.summary.clone(),
        provenance: old.provenance.clone(),
        gaps: old.gaps.clone(),
        allowed: old.allowed.clone(),
        version: None,
        deleted: true,
        summary_visible: old.summary_visible,
        audience: old.audience.clone(),
        modes: old.modes.clone(),
        due_day: old.due_day.clone(),
        anchor_id: old.anchor_id.clone(),
        scope_id: old.scope_id.clone(),
    }
}

fn require_str(payload: &Value, field: &str) -> DResult<String> {
    payload
        .get(field)
        .and_then(Value::as_str)
        .filter(|v| store::non_empty(v))
        .map(str::to_string)
        .ok_or_else(|| Failure::Unsupported(format!("缺少或非法字段 {field}")))
}

fn opt_str(payload: &Value, field: &str) -> DResult<Option<String>> {
    match payload.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(v)) => Ok(Some(v.clone())),
        Some(_) => Err(Failure::Unsupported(format!("字段 {field} 类型非法"))),
    }
}

fn opt_bool(payload: &Value, field: &str) -> DResult<Option<bool>> {
    match payload.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(v)) => Ok(Some(*v)),
        Some(_) => Err(Failure::Unsupported(format!("字段 {field} 类型非法"))),
    }
}

/// 事件/查询核心。`db` 复用 Core 的同一连接；不开第二连接或数据库。
pub struct EventsDomain<'c> {
    db: &'c Connection,
    access: &'c dyn ViewAccessPort,
    snapshots: &'c dyn SnapshotReadPort,
    now: i64,
    cursor_ttl: i64,
    subscription_ttl: i64,
    local_archive: Option<String>,
}

impl<'c> EventsDomain<'c> {
    pub fn new(
        db: &'c Connection,
        access: &'c dyn ViewAccessPort,
        snapshots: &'c dyn SnapshotReadPort,
    ) -> Self {
        Self {
            db,
            access,
            snapshots,
            now: 0,
            cursor_ttl: 60,
            subscription_ttl: 120,
            local_archive: None,
        }
    }

    pub fn set_now(&mut self, now: i64) {
        self.now = now;
    }

    pub fn set_cursor_ttl(&mut self, secs: i64) {
        self.cursor_ttl = secs.max(0);
    }

    pub fn set_subscription_ttl(&mut self, secs: i64) {
        self.subscription_ttl = secs.max(0);
    }

    /// 单档案保护（#65 的 foreign-archive 边界）：设置后其他档案事件在入口
    /// 被拒绝且不进入本地去重空间；默认 None 支持多档案独立命名空间。
    pub fn set_local_archive(&mut self, archive: Option<String>) {
        self.local_archive = archive;
    }

    pub fn generation(&self) -> DResult<i64> {
        store::get_meta(self.db, "generation", 1).map_err(db_err)
    }

    pub fn retention_floor(&self) -> DResult<i64> {
        store::get_meta(self.db, "retention_floor", 0).map_err(db_err)
    }

    /// 设置保留窗口下界并实际清理窗口外依据：日志、去重/隔离指纹、批次
    /// 缓存与订阅进度。游标位置 < 下界即失效（reset）。
    pub fn prune_before(&mut self, seq: i64) -> DResult<()> {
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let current = store::get_meta(&tx, "retention_floor", 0).map_err(db_err)?;
        let floor = current.max(seq);
        store::set_meta(&tx, "retention_floor", floor).map_err(db_err)?;
        if floor > 0 {
            tx.execute("DELETE FROM events_seen WHERE seq < ?1", [floor])
                .map_err(db_err)?;
            tx.execute(
                "DELETE FROM events_quarantine WHERE record_seq < ?1",
                [floor],
            )
            .map_err(db_err)?;
            tx.execute("DELETE FROM events_log WHERE seq < ?1", [floor])
                .map_err(db_err)?;
            // 清理后新游标基线取 max(MAX(seq), floor)；递增 sqlite_sequence
            // 保证下一条日志 seq > floor，不会被新快照游标跳过。
            tx.execute(
                "UPDATE sqlite_sequence SET seq = ?1 WHERE name='events_log' AND seq < ?1",
                [floor],
            )
            .map_err(db_err)?;
            let has_seq: bool = tx
                .query_row(
                    "SELECT 1 FROM sqlite_sequence WHERE name='events_log'",
                    [],
                    |_| Ok(true),
                )
                .optional()
                .map_err(db_err)?
                .unwrap_or(false);
            if !has_seq {
                tx.execute(
                    "INSERT INTO sqlite_sequence(name, seq) VALUES('events_log', ?1)",
                    [floor],
                )
                .map_err(db_err)?;
            }
            tx.execute(
                "DELETE FROM events_batches WHERE next_cursor_id IN (
                    SELECT id FROM events_cursors WHERE position < ?1)",
                [floor],
            )
            .map_err(db_err)?;
            tx.execute(
                "DELETE FROM events_subscription_progress WHERE cursor_id IN (
                    SELECT id FROM events_cursors WHERE position < ?1)",
                [floor],
            )
            .map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    fn close_reader_subscriptions(&self, reader: &Reader) -> DResult<()> {
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        tx.execute(
            "UPDATE events_subscriptions SET state='closed'
             WHERE archive=?1 AND principal=?2 AND account=?3 AND scope=?4 AND purpose=?5
               AND state != 'closed'",
            rusqlite::params![
                reader.archive,
                reader.principal,
                reader.account,
                reader.scope,
                reader.purpose
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    fn close_query_subscriptions(&self, archive: &str, query_id: &str) -> DResult<()> {
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        // 范围缩小：关闭该查询订阅是一次性状态迁移（已 closed 不重复写），
        // 后续重放统一 Denied；不删除批次/游标缓存。
        tx.execute(
            "UPDATE events_subscriptions SET state='closed'
             WHERE archive=?1 AND query_id=?2 AND state != 'closed'",
            rusqlite::params![archive, query_id],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    /// 身份可验证但撤权/过期时关闭该主体订阅并统一 denied；身份不可验证
    /// 一律拒绝且零副作用（不读写任何账本/订阅）。
    fn precheck_reader(&self, reader: &Reader) -> DResult<AccessGrant> {
        let grant = self.access.grant(reader, self.now, None);
        if !grant.identity_verified {
            return Err(Failure::Denied);
        }
        if !grant.allowed || self.now >= grant.expires_at {
            self.close_reader_subscriptions(reader).ok();
            return Err(Failure::Denied);
        }
        Ok(grant)
    }

    /// 整体权限允许后的查询级范围检查：拒绝时按裁定关闭该查询订阅（一次性
    /// 状态迁移）并返回 Denied；身份不可验证仍零副作用拒绝。
    fn precheck_query(&self, reader: &Reader, query: &ViewQuery) -> DResult<AccessGrant> {
        let grant = self.access.grant(reader, self.now, Some(query));
        if !grant.identity_verified {
            return Err(Failure::Denied);
        }
        if !grant.allowed || self.now >= grant.expires_at {
            self.close_query_subscriptions(&reader.archive, &query.id)
                .ok();
            return Err(Failure::Denied);
        }
        Ok(grant)
    }

    pub fn quarantine_entries(&self) -> DResult<Vec<QuarantineEntry>> {
        let mut stmt = self
            .db
            .prepare(
                "SELECT archive, source, account, event_id, reason, fingerprint
                 FROM events_quarantine ORDER BY seq ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(QuarantineEntry {
                    archive: r.get(0)?,
                    source: r.get(1)?,
                    account: r.get(2)?,
                    event_id: r.get(3)?,
                    reason: r.get(4)?,
                    fingerprint: r.get(5)?,
                })
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(db_err)?);
        }
        Ok(out)
    }

    pub fn subscription_state(&self, subscription_id: &str) -> DResult<Option<String>> {
        self.db
            .query_row(
                "SELECT state FROM events_subscriptions WHERE id=?1",
                [subscription_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)
    }

    pub fn epoch_changes(&self) -> DResult<Vec<EpochChange>> {
        let mut stmt = self
            .db
            .prepare("SELECT generation, kind, at_epoch FROM events_epochs ORDER BY seq ASC")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(EpochChange {
                    generation: r.get(0)?,
                    kind: r.get(1)?,
                    at: r.get(2)?,
                })
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(db_err)?);
        }
        Ok(out)
    }

    /// 连接/服务代次切换：递增总代次，旧订阅转 closed，旧游标因代次不匹配
    /// 被拒绝；旧代事件在 ingest 入口被忽略且不污染新代。
    pub fn rotate_epoch(&mut self, kind: &str) -> DResult<i64> {
        if !matches!(kind, "connection" | "service") {
            return Err(invalid("epoch 类型必须为 connection 或 service"));
        }
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let generation = store::get_meta(&tx, "generation", 1).map_err(db_err)? + 1;
        store::set_meta(&tx, "generation", generation).map_err(db_err)?;
        let epoch_key = if kind == "connection" {
            "connection_epoch"
        } else {
            "service_epoch"
        };
        store::next_meta(&tx, epoch_key).map_err(db_err)?;
        tx.execute(
            "INSERT INTO events_epochs(kind, generation, at_epoch) VALUES(?1, ?2, ?3)",
            rusqlite::params![kind, generation, self.now],
        )
        .map_err(db_err)?;
        tx.execute(
            "UPDATE events_subscriptions SET state='closed' WHERE state != 'closed'",
            [],
        )
        .map_err(db_err)?;
        tx.execute("DELETE FROM events_batches", [])
            .map_err(db_err)?;
        tx.execute("DELETE FROM events_subscription_progress", [])
            .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(generation)
    }

    pub(crate) fn view_visible(
        &self,
        reader: &Reader,
        archive: &str,
        query: &ViewQuery,
        row: &RowFact,
    ) -> bool {
        if row.deleted {
            return false;
        }
        if !row.audience.iter().any(|entry| entry == &query.entry) {
            return false;
        }
        self.view_visible_with(reader, archive, query, row, false)
    }

    fn view_visible_for_removal_old(
        &self,
        reader: &Reader,
        archive: &str,
        query: &ViewQuery,
        row: &RowFact,
    ) -> bool {
        if row.deleted {
            return false;
        }
        self.view_visible_with(reader, archive, query, row, true)
    }

    fn view_visible_with(
        &self,
        reader: &Reader,
        archive: &str,
        query: &ViewQuery,
        row: &RowFact,
        removal_old: bool,
    ) -> bool {
        if !row.audience.iter().any(|entry| entry == &query.entry) {
            return false;
        }
        // anchor_id 与 scope_id 必须显式匹配查询条件：None 绝不作为任意 anchor/scope 通配。
        if row.anchor_id.as_deref() != Some(query.anchor_id.as_str())
            || row.scope_id.as_deref() != Some(query.scope_id.as_str())
        {
            return false;
        }
        // 权限过滤先于搜索/匹配/计数，隐藏对象不泄露存在性。
        let permitted = if removal_old {
            self.access.row_permitted_for_removal(reader, archive, row)
        } else {
            self.access.row_permitted(reader, archive, row)
        };
        if !permitted {
            return false;
        }
        row_matches_mode(row, query)
    }

    fn collect_visible_facts(
        &self,
        conn: &Connection,
        reader: &Reader,
        archive: &str,
        query: &ViewQuery,
        rebuilt: bool,
    ) -> DResult<Vec<RowFact>> {
        let texts: Vec<String> = if rebuilt {
            let mut stmt = conn
                .prepare(
                    "SELECT fact FROM events_query_snapshots
                     WHERE archive=?1 AND query_id=?2",
                )
                .map_err(db_err)?;
            let iter = stmt
                .query_map(rusqlite::params![archive, query.id], |r| r.get(0))
                .map_err(db_err)?;
            let mut out = Vec::new();
            for item in iter {
                out.push(item.map_err(db_err)?);
            }
            out
        } else {
            let mut stmt = conn
                .prepare("SELECT fact FROM events_projection WHERE archive=?1")
                .map_err(db_err)?;
            let iter = stmt.query_map([archive], |r| r.get(0)).map_err(db_err)?;
            let mut out = Vec::new();
            for item in iter {
                out.push(item.map_err(db_err)?);
            }
            out
        };
        let mut facts: Vec<RowFact> = Vec::new();
        for text in texts {
            let fact: RowFact = serde_json::from_str(&text)
                .map_err(|e| Failure::Unavailable(format!("投影行损坏：{e}")))?;
            if self.view_visible(reader, archive, query, &fact) {
                facts.push(fact);
            }
        }
        facts.sort_by(|a, b| {
            b.updated_at
                .as_deref()
                .unwrap_or("")
                .cmp(a.updated_at.as_deref().unwrap_or(""))
                .then_with(|| a.row_id.cmp(&b.row_id))
        });
        Ok(facts)
    }

    #[allow(clippy::too_many_arguments)]
    fn create_cursor(
        &self,
        conn: &Connection,
        reader: &Reader,
        query: &ViewQuery,
        spec: &str,
        kind: &str,
        grant: &AccessGrant,
        generation: i64,
        query_epoch: i64,
        position: i64,
        offset: i64,
        snapshot: Option<&Vec<RowFact>>,
        as_of: &str,
        owner_subscription: Option<&str>,
    ) -> DResult<CursorRow> {
        let seq = store::next_meta(conn, "cursor_seq").map_err(db_err)?;
        let id = format!("cur-{seq}");
        let expires_epoch = self
            .now
            .saturating_add(self.cursor_ttl)
            .min(grant.expires_at);
        let expires_at = store::rfc3339(expires_epoch);
        let snapshot_json = match snapshot {
            Some(rows) => Some(
                serde_json::to_string(rows)
                    .map_err(|e| Failure::Unavailable(format!("快照序列化失败：{e}")))?,
            ),
            None => None,
        };
        conn.execute(
            "INSERT INTO events_cursors(
                id, kind, archive, principal, account, scope, purpose, entry, query_id, spec,
                auth_revision, generation, query_epoch, position, offset, snapshot_json, as_of,
                expires_epoch, expires_at, owner_subscription)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)",
            rusqlite::params![
                id,
                kind,
                reader.archive,
                reader.principal,
                reader.account,
                reader.scope,
                reader.purpose,
                query.entry,
                query.id,
                spec,
                grant.revision,
                generation,
                query_epoch,
                position,
                offset,
                snapshot_json,
                as_of,
                expires_epoch,
                expires_at,
                owner_subscription,
            ],
        )
        .map_err(db_err)?;
        Ok(CursorRow {
            id,
            kind: kind.to_string(),
            archive: reader.archive.clone(),
            principal: reader.principal.clone(),
            account: reader.account.clone(),
            scope: reader.scope.clone(),
            purpose: reader.purpose.clone(),
            entry: query.entry.clone(),
            query_id: query.id.clone(),
            spec: spec.to_string(),
            auth_revision: grant.revision,
            generation,
            query_epoch,
            position,
            offset,
            snapshot_json,
            as_of: as_of.to_string(),
            expires_epoch,
            owner_subscription: owner_subscription.map(str::to_string),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_cursor(
        &self,
        conn: &Connection,
        reader: &Reader,
        cursor_id: &str,
        expected_kind: &str,
        query: &ViewQuery,
        spec: &str,
        grant: &AccessGrant,
        generation: i64,
        query_epoch: i64,
    ) -> DResult<CursorRow> {
        let cursor = load_cursor(conn, cursor_id)
            .map_err(db_err)?
            .ok_or_else(|| reset("游标不存在"))?;
        if cursor.kind != expected_kind {
            return Err(reset("游标用途不匹配"));
        }
        if cursor.archive != reader.archive
            || cursor.principal != reader.principal
            || cursor.account != reader.account
            || cursor.scope != reader.scope
            || cursor.purpose != reader.purpose
            || cursor.entry != query.entry
            || cursor.query_id != query.id
            || cursor.spec != spec
        {
            return Err(reset("游标绑定条件不匹配"));
        }
        if cursor.auth_revision != grant.revision
            || cursor.generation != generation
            || cursor.query_epoch != query_epoch
        {
            return Err(reset("游标代次或授权修订已失效"));
        }
        let floor = store::get_meta(conn, "retention_floor", 0).map_err(db_err)?;
        if cursor.position < floor {
            return Err(reset("游标已越过保留窗口"));
        }
        if self.now >= cursor.expires_epoch {
            return Err(reset("游标已过期"));
        }
        Ok(cursor)
    }

    #[allow(clippy::too_many_arguments)]
    fn make_first_page(
        &self,
        conn: &Connection,
        reader: &Reader,
        query: &ViewQuery,
        spec: &str,
        grant: &AccessGrant,
        generation: i64,
        query_epoch: i64,
        rows: Vec<RowFact>,
        as_of: String,
        position: i64,
    ) -> DResult<ViewPageResult> {
        let limit = query.limit as usize;
        if rows.len() > limit {
            let page_facts: Vec<RowFact> = rows.iter().take(limit).cloned().collect();
            let page_rows: Vec<ViewRow> = page_facts.iter().map(public_row).collect();
            let page_cur = self.create_cursor(
                conn,
                reader,
                query,
                spec,
                "page",
                grant,
                generation,
                query_epoch,
                position,
                limit as i64,
                Some(&rows),
                &as_of,
                None,
            )?;
            Ok(ViewPageResult {
                page: ViewPage {
                    query_id: query.id.clone(),
                    as_of,
                    row_ids: page_rows.iter().map(|r| r.id.clone()).collect(),
                    page_cursor_id: Some(page_cur.id),
                    change_cursor_id: None,
                },
                rows: page_rows,
            })
        } else {
            let change_cur = self.create_cursor(
                conn,
                reader,
                query,
                spec,
                "change",
                grant,
                generation,
                query_epoch,
                position,
                0,
                None,
                &as_of,
                None,
            )?;
            let page_rows: Vec<ViewRow> = rows.iter().map(public_row).collect();
            Ok(ViewPageResult {
                page: ViewPage {
                    query_id: query.id.clone(),
                    as_of,
                    row_ids: page_rows.iter().map(|r| r.id.clone()).collect(),
                    page_cursor_id: None,
                    change_cursor_id: Some(change_cur.id),
                },
                rows: page_rows,
            })
        }
    }

    fn ensure_query_owner(row: &QueryRow, reader: &Reader) -> DResult<()> {
        if row.principal != reader.principal
            || row.account != reader.account
            || row.scope != reader.scope
            || row.purpose != reader.purpose
            || row.archive != reader.archive
        {
            return Err(Failure::Denied);
        }
        Ok(())
    }

    fn close_sub_tx(conn: &Connection, sub_id: &str) -> DResult<()> {
        conn.execute(
            "UPDATE events_subscriptions SET state='closed' WHERE id=?1",
            [sub_id],
        )
        .map_err(db_err)?;
        Ok(())
    }

    fn sub_binding_ok(
        sub: &SubRow,
        reader: &Reader,
        grant: &AccessGrant,
        generation: i64,
        query_epoch: i64,
    ) -> bool {
        sub.archive == reader.archive
            && sub.principal == reader.principal
            && sub.account == reader.account
            && sub.scope == reader.scope
            && sub.purpose == reader.purpose
            && sub.auth_revision == grant.revision
            && sub.generation == generation
            && sub.query_epoch == query_epoch
    }

    fn view_subscription(sub: &SubRow) -> ViewSubscription {
        ViewSubscription {
            id: sub.id.clone(),
            query_id: sub.query_id.clone(),
            state: sub.state.clone(),
            expires_at: sub.expires_at.clone(),
        }
    }

    fn queue_quarantine(
        quarantines: &mut Vec<QuarantineEntry>,
        dedup: &mut HashSet<(SeenKey, String, String)>,
        seen_key: &SeenKey,
        reason: &str,
        fingerprint: &str,
        archive: &str,
        source: &str,
        account: &str,
        event_id: &str,
    ) {
        if dedup.insert((
            seen_key.clone(),
            reason.to_string(),
            fingerprint.to_string(),
        )) {
            quarantines.push(QuarantineEntry {
                archive: archive.to_string(),
                source: source.to_string(),
                account: account.to_string(),
                event_id: event_id.to_string(),
                reason: reason.to_string(),
                fingerprint: fingerprint.to_string(),
            });
        }
    }

    // ---- 事件回放 ------------------------------------------------------

    /// 可信核心事件回放入口。批次内所有事件按到达顺序处理，快照重读在
    /// SQLite 事务之前完成；任一条校验失败/快照缺失/异常时整批不写投影、
    /// 游标与去重记录。关联批次遇到冲突隔离时整批回滚并保留隔离记录，
    /// 返回 `conflict`。
    pub fn ingest_events(&mut self, events: Vec<IncomingEvent>) -> DResult<Vec<IngestOutcome>> {
        if events.is_empty() {
            return Ok(vec![]);
        }
        let generation = self.generation()?;
        let mut normalized = Vec::with_capacity(events.len());
        for event in &events {
            let n = normalize_event(event)?;
            if let Some(local) = &self.local_archive {
                if &n.archive != local {
                    return Err(Failure::ForeignArchive);
                }
            }
            normalized.push(n);
        }
        let db = self.db;
        let mut seen_cache: HashMap<SeenKey, Option<String>> = HashMap::new();
        let mut current_cache: HashMap<RowKey, Option<RowFact>> = HashMap::new();
        let mut projection_cache: HashMap<RowKey, Option<RowFact>> = HashMap::new();
        let mut seen_plan: HashMap<SeenKey, String> = HashMap::new();
        let mut current_writes: HashMap<RowKey, RowFact> = HashMap::new();
        let mut dirty: HashMap<RowKey, DirtyRow> = HashMap::new();
        let mut dirty_order: Vec<RowKey> = Vec::new();
        let mut quarantines: Vec<QuarantineEntry> = Vec::new();
        let mut quarantine_dedup: HashSet<(SeenKey, String, String)> = HashSet::new();
        let mut outcomes: Vec<IngestOutcome> = Vec::with_capacity(normalized.len());
        let mut has_link_event = false;

        for n in &normalized {
            if n.epoch.is_some() && n.epoch != Some(generation) {
                outcomes.push(IngestOutcome::IgnoredOldEpoch);
                continue;
            }
            if n.kind == "TaskLinkChanged" {
                has_link_event = true;
            }
            let seen_key: SeenKey = (
                n.archive.clone(),
                n.source.clone(),
                n.account.clone(),
                n.event_id.clone(),
            );
            // 获准快照重读（先于任何写入）。去重指纹只取事件自身不可变载荷
            // 与声明修订：来源快照随后前进不改变已发生事件的不可变内容。
            let mut link_pair_rev: i64 = n.revision;
            let (facts, link_base): (Vec<RowFact>, Option<String>) = if n.kind == "TaskLinkChanged"
            {
                // 事件缺 linked/mark 绝不推断解绑；只用于定位与版本核对。
                let task_id = require_str(&n.payload, "taskId")?;
                let target_kind = require_str(&n.payload, "targetKind")?;
                let target_id = require_str(&n.payload, "targetId")?;
                let _linked = opt_bool(&n.payload, "linked")?;
                let _mark = opt_str(&n.payload, "mark")?;
                let _change_id = opt_str(&n.payload, "changeId")?;
                let req = LinkReadRequest {
                    archive: n.archive.clone(),
                    source: n.source.clone(),
                    account: n.account.clone(),
                    task_id,
                    target_kind,
                    target_id,
                    min_revision: n.revision,
                };
                let base = link_key(&req.task_id, &req.target_kind, &req.target_id);
                match self.snapshots.read_link_pair(&req) {
                    PairRead::Present(fact) => {
                        link_pair_rev = fact.revision;
                        let mut anchors: Vec<String> = fact
                            .anchor_ids
                            .iter()
                            .filter(|a| store::non_empty(a))
                            .cloned()
                            .collect();
                        anchors.sort();
                        anchors.dedup();
                        let mut out_rows = Vec::with_capacity(anchors.len());
                        for anchor in &anchors {
                            out_rows.push(link_fact_row(&req, &fact, anchor)?);
                        }
                        (out_rows, Some(base))
                    }
                    PairRead::ConfirmedAbsent { revision } => {
                        if revision < n.revision {
                            return Err(reset("关联快照过期"));
                        }
                        link_pair_rev = revision.max(n.revision);
                        (Vec::new(), Some(base))
                    }
                    PairRead::Missing => return Err(reset("关联快照缺端")),
                    PairRead::Incomplete(detail) => {
                        return Err(reset(format!("关联快照不完整：{detail}")))
                    }
                    PairRead::Stale { revision } => {
                        return Err(reset(format!("关联快照过期（修订 {revision}）")))
                    }
                    PairRead::WrongPair => return Err(reset("关联端对快照不匹配")),
                    PairRead::Unavailable(detail) => return Err(Failure::Unavailable(detail)),
                    PairRead::Unsupported(detail) => return Err(Failure::Unsupported(detail)),
                }
            } else {
                let req = SourceReadRequest {
                    archive: n.archive.clone(),
                    source: n.source.clone(),
                    account: n.account.clone(),
                    kind: n.kind.clone(),
                    event_id: n.event_id.clone(),
                    revision: n.revision,
                    payload: n.payload.clone(),
                };
                (
                    match self.snapshots.read_rows(&req) {
                        RowsRead::Rows(rows) => {
                            if rows.is_empty() {
                                return Err(reset("快照缺失"));
                            }
                            for fact in &rows {
                                if !store::non_empty(&fact.row_id)
                                    || !store::non_empty(&fact.source_kind)
                                    || !store::non_empty(&fact.source_id)
                                    || fact.revision < 0
                                    || fact.source_revision < 0
                                    || (!fact.deleted
                                        && !fact
                                            .updated_at
                                            .as_deref()
                                            .map(store::non_empty)
                                            .unwrap_or(false))
                                {
                                    return Err(reset("快照不完整"));
                                }
                            }
                            rows
                        }
                        RowsRead::Unavailable(detail) => return Err(Failure::Unavailable(detail)),
                        RowsRead::Unsupported(detail) => return Err(Failure::Unsupported(detail)),
                    },
                    None,
                )
            };

            let immutable_fingerprint = content_fingerprint(&n.content);

            if !seen_cache.contains_key(&seen_key) {
                let existing: Option<String> = db
                    .query_row(
                        "SELECT fingerprint FROM events_seen
                         WHERE archive=?1 AND source=?2 AND account=?3 AND event_id=?4",
                        rusqlite::params![n.archive, n.source, n.account, n.event_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(db_err)?;
                seen_cache.insert(seen_key.clone(), existing);
            }
            if let Some(existing) = seen_cache
                .get(&seen_key)
                .cloned()
                .flatten()
                .or_else(|| seen_plan.get(&seen_key).cloned())
            {
                if existing == immutable_fingerprint {
                    outcomes.push(IngestOutcome::Replayed);
                } else {
                    let reason = "same-event-different-content";
                    Self::queue_quarantine(
                        &mut quarantines,
                        &mut quarantine_dedup,
                        &seen_key,
                        reason,
                        &immutable_fingerprint,
                        &n.archive,
                        &n.source,
                        &n.account,
                        &n.event_id,
                    );
                    outcomes.push(IngestOutcome::Quarantined {
                        reason: reason.to_string(),
                    });
                }
                continue;
            }

            let mut dirty_rows_for_event = Vec::new();
            let mut unchanged = false;
            let mut stale = false;
            let mut quarantined_reasons: Vec<String> = Vec::new();
            let mut accepted_fact = false;

            if let Some(base) = &link_base {
                // Cleanup runs only after replay/conflict dedup above. Find every
                // stored row belonging to this exact link (source_id == base)
                // across projection and current, then tombstone/remove any key
                // outside the target anchor-key set in the same transaction.
                let target_keys: HashSet<String> = facts.iter().map(|f| f.row_id.clone()).collect();
                let mut existing_keys = load_link_row_keys(db, &n.archive, base)?;
                for (key, val) in projection_cache.iter() {
                    if key.0 == n.archive
                        && val.as_ref().is_some_and(|f| &f.source_id == base)
                        && !existing_keys.contains(&key.1)
                    {
                        existing_keys.push(key.1.clone());
                    }
                }
                for (key, val) in current_cache.iter() {
                    if key.0 == n.archive
                        && val.as_ref().is_some_and(|f| &f.source_id == base)
                        && !existing_keys.contains(&key.1)
                    {
                        existing_keys.push(key.1.clone());
                    }
                }
                existing_keys.sort();
                existing_keys.dedup();
                for row_key in existing_keys {
                    if target_keys.contains(&row_key) {
                        continue;
                    }
                    let key: RowKey = (n.archive.clone(), row_key.clone());
                    if !projection_cache.contains_key(&key) {
                        let old = load_projection(db, &key.0, &key.1)?;
                        projection_cache.insert(key.clone(), old);
                    }
                    if !current_cache.contains_key(&key) {
                        let old = load_current(db, &key.0, &key.1)?;
                        current_cache.insert(key.clone(), old);
                    }
                    let old_projection = projection_cache.get(&key).cloned().flatten();
                    let old_current = current_cache.get(&key).cloned().flatten();
                    let Some(template) = old_projection.as_ref().or(old_current.as_ref()) else {
                        continue;
                    };
                    let rev = link_pair_rev
                        .max(template.revision)
                        .max(old_current.as_ref().map(|o| o.revision).unwrap_or(0));
                    let tomb = link_tombstone_row(template, base, rev, n.timestamp.clone());
                    current_cache.insert(key.clone(), Some(tomb.clone()));
                    current_writes.insert(key.clone(), tomb.clone());
                    if old_projection.is_some() {
                        projection_cache.insert(key.clone(), None);
                        if let Some(entry) = dirty.get_mut(&key) {
                            entry.new = None;
                            entry.final_fact = tomb.clone();
                        } else {
                            dirty_order.push(key.clone());
                            dirty.insert(
                                key.clone(),
                                DirtyRow {
                                    archive: n.archive.clone(),
                                    row_id: row_key.clone(),
                                    old: old_projection,
                                    new: None,
                                    final_fact: tomb,
                                },
                            );
                        }
                        if !dirty_rows_for_event.contains(&row_key) {
                            dirty_rows_for_event.push(row_key);
                        }
                    }
                }
                accepted_fact = true;
            }

            for fact in facts {
                let key: RowKey = (n.archive.clone(), fact.row_id.clone());
                if !current_cache.contains_key(&key) {
                    let old = load_current(db, &key.0, &key.1)?;
                    current_cache.insert(key.clone(), old);
                }
                if !projection_cache.contains_key(&key) {
                    let old = load_projection(db, &key.0, &key.1)?;
                    projection_cache.insert(key.clone(), old);
                }
                let old_current = current_cache.get(&key).cloned().flatten();
                let old_projection = projection_cache.get(&key).cloned().flatten();

                if let Some(old) = &old_current {
                    if fact.revision < old.revision {
                        stale = true;
                        continue;
                    }
                    // PairRead re-reads authoritative live link state: a tombstoned
                    // per-anchor key can legitimately re-enter the target anchor set
                    // at the same link revision when project membership re-expands.
                    if fact.revision == old.revision && !(old.deleted && !fact.deleted) {
                        if *old == fact {
                            unchanged = true;
                        } else {
                            let reason = "same-revision-different-content";
                            Self::queue_quarantine(
                                &mut quarantines,
                                &mut quarantine_dedup,
                                &seen_key,
                                reason,
                                &immutable_fingerprint,
                                &n.archive,
                                &n.source,
                                &n.account,
                                &n.event_id,
                            );
                            quarantined_reasons.push(reason.to_string());
                        }
                        continue;
                    }
                }

                // 新修订（或首次）生效：单调推进，旧修订不会回退或复活。
                accepted_fact = true;
                current_cache.insert(key.clone(), Some(fact.clone()));
                current_writes.insert(key.clone(), fact.clone());

                let new_projection = if fact.deleted {
                    None
                } else if old_projection.as_ref().is_some_and(|old| {
                    !old.summary_visible && !fact.summary_visible && private_only_equal(old, &fact)
                }) {
                    // 仅私有字段变化：不移动公开行、不推进可见位置/修订。
                    old_projection.clone()
                } else {
                    Some(fact.clone())
                };
                let changed = old_projection != new_projection;
                projection_cache.insert(key.clone(), new_projection.clone());
                if changed {
                    if let Some(entry) = dirty.get_mut(&key) {
                        entry.new = new_projection;
                        entry.final_fact = fact.clone();
                    } else {
                        dirty_order.push(key.clone());
                        dirty.insert(
                            key.clone(),
                            DirtyRow {
                                archive: n.archive.clone(),
                                row_id: fact.row_id.clone(),
                                old: old_projection,
                                new: new_projection,
                                final_fact: fact.clone(),
                            },
                        );
                    }
                    dirty_rows_for_event.push(fact.row_id.clone());
                } else {
                    unchanged = true;
                }
            }

            let has_dirty = !dirty_rows_for_event.is_empty();
            let outcome = if has_dirty {
                IngestOutcome::Applied {
                    event_id: n.event_id.clone(),
                    row_ids: dirty_rows_for_event,
                    txn: 0,
                }
            } else if !quarantined_reasons.is_empty() {
                IngestOutcome::Quarantined {
                    reason: quarantined_reasons[0].clone(),
                }
            } else if stale {
                IngestOutcome::Stale
            } else {
                IngestOutcome::Unchanged
            };
            if accepted_fact || unchanged || stale || has_dirty {
                seen_plan.insert(seen_key.clone(), immutable_fingerprint);
            }
            outcomes.push(outcome);
        }

        // 关联批次（两条以上通知）中任一端写入被隔离/冲突：整批回滚，
        // 只保留隔离记录待核，绝不部分提交另一端。
        if has_link_event && normalized.len() > 1 && !quarantines.is_empty() {
            let tx = self.db.unchecked_transaction().map_err(db_err)?;
            for q in &quarantines {
                let record_seq = current_log_head(&tx)?;
                tx.execute(
                    "INSERT OR IGNORE INTO events_quarantine(
                        archive, source, account, event_id, reason, fingerprint, record_seq)
                     VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    rusqlite::params![
                        q.archive,
                        q.source,
                        q.account,
                        q.event_id,
                        q.reason,
                        q.fingerprint,
                        record_seq
                    ],
                )
                .map_err(db_err)?;
            }
            tx.commit().map_err(db_err)?;
            return Err(Failure::Conflict(
                "关联批次含冲突隔离，整批回滚".to_string(),
            ));
        }

        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let mut txn_seq = 0i64;
        if !dirty_order.is_empty() {
            tx.execute(
                "INSERT INTO events_txns(generation, at_epoch) VALUES(?1, ?2)",
                rusqlite::params![generation, self.now],
            )
            .map_err(db_err)?;
            txn_seq = tx.last_insert_rowid();
            for key in &dirty_order {
                let Some(entry) = dirty.get(key) else {
                    continue;
                };
                let old_json = match &entry.old {
                    Some(f) => Some(
                        serde_json::to_string(f)
                            .map_err(|e| db_err(format!("旧投影序列化失败：{e}")))?,
                    ),
                    None => None,
                };
                let new_json = match &entry.new {
                    Some(f) => Some(
                        serde_json::to_string(f)
                            .map_err(|e| db_err(format!("新投影序列化失败：{e}")))?,
                    ),
                    None => None,
                };
                let revision = entry
                    .new
                    .as_ref()
                    .map(|f| f.revision)
                    .unwrap_or(entry.final_fact.revision);
                tx.execute(
                    "INSERT INTO events_log(
                        txn_seq, archive, row_id, old_fact, new_fact, revision,
                        source_kind, source_id, source_revision)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                    rusqlite::params![
                        txn_seq,
                        entry.archive,
                        entry.row_id,
                        old_json,
                        new_json,
                        revision,
                        entry.final_fact.source_kind,
                        entry.final_fact.source_id,
                        entry.final_fact.source_revision,
                    ],
                )
                .map_err(db_err)?;
                match &entry.new {
                    Some(fact) => {
                        let json = serde_json::to_string(fact)
                            .map_err(|e| db_err(format!("投影行序列化失败：{e}")))?;
                        tx.execute(
                            "INSERT INTO events_projection(archive, row_id, fact)
                             VALUES(?1,?2,?3)
                             ON CONFLICT(archive, row_id) DO UPDATE SET fact=excluded.fact",
                            rusqlite::params![entry.archive, entry.row_id, json],
                        )
                        .map_err(db_err)?;
                        // 已重建查询拥有自己的查询快照；新事件变化同步到
                        // 所有重建快照，避免跨查询共享投影被改写。
                        let rebuilt: Vec<String> = {
                            let mut stmt = tx
                                .prepare(
                                    "SELECT query_id FROM events_queries
                                     WHERE archive=?1 AND rebuilt=1",
                                )
                                .map_err(db_err)?;
                            let iter = stmt
                                .query_map([&entry.archive], |r| r.get::<_, String>(0))
                                .map_err(db_err)?;
                            let mut out = Vec::new();
                            for item in iter {
                                out.push(item.map_err(db_err)?);
                            }
                            out
                        };
                        for query_id in rebuilt {
                            tx.execute(
                                "INSERT INTO events_query_snapshots(
                                    archive, query_id, row_id, fact)
                                 VALUES(?1,?2,?3,?4)
                                 ON CONFLICT(archive, query_id, row_id)
                                 DO UPDATE SET fact=excluded.fact",
                                rusqlite::params![entry.archive, query_id, entry.row_id, json],
                            )
                            .map_err(db_err)?;
                        }
                    }
                    None => {
                        tx.execute(
                            "DELETE FROM events_projection WHERE archive=?1 AND row_id=?2",
                            rusqlite::params![entry.archive, entry.row_id],
                        )
                        .map_err(db_err)?;
                        tx.execute(
                            "DELETE FROM events_query_snapshots
                             WHERE archive=?1 AND row_id=?2",
                            rusqlite::params![entry.archive, entry.row_id],
                        )
                        .map_err(db_err)?;
                    }
                }
            }
        }
        for (key, fact) in &current_writes {
            let json = serde_json::to_string(fact)
                .map_err(|e| db_err(format!("当前行序列化失败：{e}")))?;
            tx.execute(
                "INSERT INTO events_current(archive, row_id, fact) VALUES(?1,?2,?3)
                 ON CONFLICT(archive, row_id) DO UPDATE SET fact=excluded.fact",
                rusqlite::params![key.0, key.1, json],
            )
            .map_err(db_err)?;
        }
        let record_seq = current_log_head(&tx)?;
        for (key, fingerprint) in &seen_plan {
            tx.execute(
                "INSERT INTO events_seen(
                    archive, source, account, event_id, fingerprint, seq)
                 VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(archive, source, account, event_id)
                 DO UPDATE SET fingerprint=excluded.fingerprint, seq=excluded.seq",
                rusqlite::params![key.0, key.1, key.2, key.3, fingerprint, record_seq],
            )
            .map_err(db_err)?;
        }
        for q in &quarantines {
            tx.execute(
                "INSERT OR IGNORE INTO events_quarantine(
                    archive, source, account, event_id, reason, fingerprint, record_seq)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)",
                rusqlite::params![
                    q.archive,
                    q.source,
                    q.account,
                    q.event_id,
                    q.reason,
                    q.fingerprint,
                    record_seq
                ],
            )
            .map_err(db_err)?;
        }
        if txn_seq != 0 {
            for outcome in &mut outcomes {
                if let IngestOutcome::Applied { txn, .. } = outcome {
                    *txn = txn_seq;
                }
            }
        }
        tx.commit().map_err(db_err)?;
        let _ = self.access; // 访问端口在公共动作路径使用；回放为可信内部入口。
        Ok(outcomes)
    }

    // ---- QueryView ----------------------------------------------------

    pub fn query_view(
        &mut self,
        reader: &Reader,
        action: &QueryView,
        query: &ViewQuery,
    ) -> DResult<ViewPageResult> {
        self.precheck_reader(reader)?;
        if !store::non_empty(&action.query_id) || action.query_id != query.id {
            return Err(invalid("QueryView.queryId 与 ViewQuery.id 不一致"));
        }
        validate_query(query)?;
        let spec = spec_json(query)?;
        let generation = self.generation()?;
        // 先核对既有 query 归属再查询级鉴权，避免用他人 queryId 触发关流。
        let existing_row =
            load_query(self.db, &reader.archive, &action.query_id).map_err(db_err)?;
        if let Some(row) = &existing_row {
            Self::ensure_query_owner(row, reader)?;
        }
        let grant = self.precheck_query(reader, query)?;
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let (query_epoch, rebuilt) = match existing_row {
            Some(row) => {
                if row.spec != spec {
                    return Err(Failure::Conflict(
                        "同一 queryId 提交了不同查询条件".to_string(),
                    ));
                }
                (row.epoch, row.rebuilt)
            }
            None => {
                if action.page_cursor_id.is_some() {
                    return Err(reset("分页游标指向未登记查询"));
                }
                tx.execute(
                    "INSERT INTO events_queries(
                        archive, query_id, principal, account, scope, purpose, spec, epoch)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,1)",
                    rusqlite::params![
                        reader.archive,
                        query.id,
                        reader.principal,
                        reader.account,
                        reader.scope,
                        reader.purpose,
                        spec
                    ],
                )
                .map_err(db_err)?;
                (1, false)
            }
        };

        let result = match &action.page_cursor_id {
            None => {
                let rows =
                    self.collect_visible_facts(&tx, reader, &reader.archive, query, rebuilt)?;
                let head = current_log_head(&tx)?;
                let as_of = store::rfc3339(self.now);
                self.make_first_page(
                    &tx,
                    reader,
                    query,
                    &spec,
                    &grant,
                    generation,
                    query_epoch,
                    rows,
                    as_of,
                    head,
                )?
            }
            Some(cursor_id) => {
                let cursor = self.resolve_cursor(
                    &tx,
                    reader,
                    cursor_id,
                    "page",
                    query,
                    &spec,
                    &grant,
                    generation,
                    query_epoch,
                )?;
                let snapshot_text = cursor
                    .snapshot_json
                    .as_deref()
                    .ok_or_else(|| reset("分页快照缺失"))?;
                let all_facts: Vec<RowFact> = serde_json::from_str(snapshot_text)
                    .map_err(|e| Failure::Unavailable(format!("分页快照损坏：{e}")))?;
                let start = cursor.offset.max(0) as usize;
                if start >= all_facts.len() {
                    return Err(reset("分页位置越界"));
                }
                let limit = query.limit as usize;
                let end = (start + limit).min(all_facts.len());
                // 续页也按当前 view_visible/row_permitted 逐行过滤：首屏之后
                // 被隐藏的对象不得从旧页游标继续泄露。
                let page_rows: Vec<ViewRow> = all_facts[start..end]
                    .iter()
                    .filter(|fact| self.view_visible(reader, &reader.archive, query, fact))
                    .map(public_row)
                    .collect();
                if end < all_facts.len() {
                    let next = self.create_cursor(
                        &tx,
                        reader,
                        query,
                        &spec,
                        "page",
                        &grant,
                        generation,
                        query_epoch,
                        cursor.position,
                        end as i64,
                        Some(&all_facts),
                        &cursor.as_of,
                        None,
                    )?;
                    ViewPageResult {
                        page: ViewPage {
                            query_id: query.id.clone(),
                            as_of: cursor.as_of.clone(),
                            row_ids: page_rows.iter().map(|r| r.id.clone()).collect(),
                            page_cursor_id: Some(next.id),
                            change_cursor_id: None,
                        },
                        rows: page_rows,
                    }
                } else {
                    let change = self.create_cursor(
                        &tx,
                        reader,
                        query,
                        &spec,
                        "change",
                        &grant,
                        generation,
                        query_epoch,
                        cursor.position,
                        0,
                        None,
                        &cursor.as_of,
                        None,
                    )?;
                    ViewPageResult {
                        page: ViewPage {
                            query_id: query.id.clone(),
                            as_of: cursor.as_of.clone(),
                            row_ids: page_rows.iter().map(|r| r.id.clone()).collect(),
                            page_cursor_id: None,
                            change_cursor_id: Some(change.id),
                        },
                        rows: page_rows,
                    }
                }
            }
        };
        tx.commit().map_err(db_err)?;
        Ok(result)
    }

    // ---- SubscribeView ------------------------------------------------

    pub fn subscribe_view(
        &mut self,
        reader: &Reader,
        action: &SubscribeView,
    ) -> DResult<ViewSubscription> {
        if !store::non_empty(&action.query_id)
            || !store::non_empty(&action.change_cursor_id)
            || !store::non_empty(&action.request_id)
        {
            return Err(invalid(
                "SubscribeView 需要非空 queryId/changeCursorId/requestId",
            ));
        }
        // 完整鉴权（身份+允许+未过期）先于任何查询/订阅/去重台账读取；
        // 身份未验证零副作用，身份已验证但撤权/过期才关闭订阅。
        self.precheck_reader(reader)?;
        let generation = self.generation()?;
        let qrow = load_query(self.db, &reader.archive, &action.query_id)
            .map_err(db_err)?
            .ok_or(Failure::Denied)?;
        Self::ensure_query_owner(&qrow, reader)?;
        let query: ViewQuery = serde_json::from_str(&qrow.spec)
            .map_err(|e| Failure::Unavailable(format!("查询条件损坏：{e}")))?;
        let grant = self.precheck_query(reader, &query)?;
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let frozen = json!({
            "reader": reader,
            "queryId": action.query_id,
            "spec": qrow.spec,
            "changeCursorId": action.change_cursor_id,
        })
        .to_string();

        let existing = tx
            .query_row(
                "SELECT frozen, subscription_id FROM events_requests
                 WHERE principal=?1 AND request_id=?2",
                rusqlite::params![reader.principal, action.request_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        if let Some((existing_frozen, sub_id)) = existing {
            if existing_frozen != frozen {
                return Err(Failure::Conflict(
                    "同一 requestId 提交了不同订阅输入".to_string(),
                ));
            }
            let sub = load_sub(&tx, &sub_id)
                .map_err(db_err)?
                .ok_or(Failure::Closed)?;
            if sub.state == "closed" {
                return Err(Failure::Closed);
            }
            if !Self::sub_binding_ok(&sub, reader, &grant, generation, qrow.epoch)
                || self.now >= sub.expires_epoch
            {
                Self::close_sub_tx(&tx, &sub.id)?;
                tx.commit().map_err(db_err)?;
                return Err(Failure::Closed);
            }
            if sub.state != "live" && sub.state != "paused" {
                Self::close_sub_tx(&tx, &sub.id)?;
                tx.commit().map_err(db_err)?;
                return Err(Failure::Closed);
            }
            tx.commit().map_err(db_err)?;
            return Ok(Self::view_subscription(&sub));
        }

        let cursor = self.resolve_cursor(
            &tx,
            reader,
            &action.change_cursor_id,
            "change",
            &query,
            &qrow.spec,
            &grant,
            generation,
            qrow.epoch,
        )?;
        if cursor.owner_subscription.is_some() {
            return Err(reset("游标属于另一订阅进度，不可用于新开订阅"));
        }
        let seq = store::next_meta(&tx, "sub_seq").map_err(db_err)?;
        let sub_id = format!("sub-{seq}");
        let expires_epoch = self
            .now
            .saturating_add(self.subscription_ttl)
            .min(grant.expires_at);
        let expires_at = store::rfc3339(expires_epoch);
        tx.execute(
            "INSERT INTO events_subscriptions(
                id, archive, principal, account, scope, purpose, entry, query_id, spec,
                auth_revision, generation, query_epoch, state, expires_epoch, expires_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,'live',?13,?14)",
            rusqlite::params![
                sub_id,
                reader.archive,
                reader.principal,
                reader.account,
                reader.scope,
                reader.purpose,
                query.entry,
                query.id,
                qrow.spec,
                grant.revision,
                generation,
                qrow.epoch,
                expires_epoch,
                expires_at,
            ],
        )
        .map_err(db_err)?;
        tx.execute(
            "INSERT INTO events_subscription_progress(subscription_id, cursor_id, position)
             VALUES(?1,?2,?3)",
            rusqlite::params![sub_id, cursor.id, cursor.position],
        )
        .map_err(db_err)?;
        tx.execute(
            "INSERT INTO events_requests(principal, request_id, frozen, subscription_id)
             VALUES(?1,?2,?3,?4)",
            rusqlite::params![reader.principal, action.request_id, frozen, sub_id],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(ViewSubscription {
            id: sub_id,
            query_id: action.query_id.clone(),
            state: "live".to_string(),
            expires_at,
        })
    }

    // ---- ReadViewChanges ----------------------------------------------

    fn change_for_log(
        &self,
        reader: &Reader,
        query: &ViewQuery,
        log: &LogRow,
    ) -> Option<(ViewChanged, Option<ViewRow>)> {
        let is_removal = log.new_fact.as_ref().is_none_or(|f| f.deleted);
        let old_vis = log
            .old_fact
            .as_ref()
            .map(|r| {
                if is_removal {
                    self.view_visible_for_removal_old(reader, &reader.archive, query, r)
                } else {
                    self.view_visible(reader, &reader.archive, query, r)
                }
            })
            .unwrap_or(false);
        let new_vis = log
            .new_fact
            .as_ref()
            .map(|r| self.view_visible(reader, &reader.archive, query, r))
            .unwrap_or(false);
        if old_vis && new_vis {
            let row = log.new_fact.as_ref()?;
            let value = public_row(row);
            Some((
                ViewChanged {
                    id: format!("chg-{}", log.seq),
                    row_id: row.row_id.clone(),
                    source_kind: row.source_kind.clone(),
                    source_id: row.source_id.clone(),
                    revision: row.revision,
                    op: "upsert".to_string(),
                    value_id: Some(row.row_id.clone()),
                    source_revision: row.source_revision,
                },
                Some(value),
            ))
        } else if !old_vis && new_vis {
            let row = log.new_fact.as_ref()?;
            let value = public_row(row);
            Some((
                ViewChanged {
                    id: format!("chg-{}", log.seq),
                    row_id: row.row_id.clone(),
                    source_kind: row.source_kind.clone(),
                    source_id: row.source_id.clone(),
                    revision: row.revision,
                    op: "upsert".to_string(),
                    value_id: Some(row.row_id.clone()),
                    source_revision: row.source_revision,
                },
                Some(value),
            ))
        } else if old_vis && !new_vis {
            Some((
                ViewChanged {
                    id: format!("chg-{}", log.seq),
                    row_id: log.row_id.clone(),
                    source_kind: log.source_kind.clone(),
                    source_id: log.source_id.clone(),
                    revision: log.revision,
                    op: "remove".to_string(),
                    value_id: None,
                    source_revision: log.source_revision,
                },
                None,
            ))
        } else {
            None
        }
    }

    fn has_visible_change_after(
        &self,
        conn: &Connection,
        reader: &Reader,
        query: &ViewQuery,
        position: i64,
    ) -> DResult<bool> {
        let mut stmt = conn
            .prepare("SELECT seq FROM events_log WHERE archive=?1 AND seq > ?2 ORDER BY seq ASC")
            .map_err(db_err)?;
        let seqs = stmt
            .query_map(rusqlite::params![reader.archive, position], |r| {
                r.get::<_, i64>(0)
            })
            .map_err(db_err)?;
        let mut seq_list = Vec::new();
        for item in seqs {
            seq_list.push(item.map_err(db_err)?);
        }
        drop(stmt);
        for seq in seq_list {
            if let Some(log) = load_log_row(conn, seq)? {
                if self.change_for_log(reader, query, &log).is_some() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub fn read_view_changes(
        &mut self,
        reader: &Reader,
        action: &ReadViewChanges,
    ) -> DResult<ChangeBatchResult> {
        if !store::non_empty(&action.subscription_id) || !store::non_empty(&action.change_cursor_id)
        {
            return Err(invalid(
                "ReadViewChanges 需要非空 subscriptionId/changeCursorId",
            ));
        }
        self.precheck_reader(reader)?;
        let generation = self.generation()?;
        let Some(sub) = load_sub(self.db, &action.subscription_id).map_err(db_err)? else {
            return Err(Failure::Denied);
        };
        if sub.archive != reader.archive
            || sub.principal != reader.principal
            || sub.account != reader.account
            || sub.scope != reader.scope
            || sub.purpose != reader.purpose
        {
            return Err(Failure::Denied);
        }
        let qrow = load_query(self.db, &sub.archive, &sub.query_id)
            .map_err(db_err)?
            .ok_or(Failure::Denied)?;
        let query: ViewQuery = serde_json::from_str(&qrow.spec)
            .map_err(|e| Failure::Unavailable(format!("查询条件损坏：{e}")))?;
        // 查询级拒绝先于状态检查：live/closed/缺失句柄统一 Denied；有效
        // 权限下 closed→Closed、缺失→Denied 的生命周期行为保留。
        let grant = self.precheck_query(reader, &query)?;
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        if sub.state == "closed" {
            return Err(Failure::Closed);
        }
        if !Self::sub_binding_ok(&sub, reader, &grant, generation, qrow.epoch)
            || self.now >= sub.expires_epoch
        {
            Self::close_sub_tx(&tx, &sub.id)?;
            tx.commit().map_err(db_err)?;
            return Err(Failure::Closed);
        }
        if sub.state == "paused" {
            return Err(Failure::Paused);
        }
        if sub.state != "live" {
            Self::close_sub_tx(&tx, &sub.id)?;
            tx.commit().map_err(db_err)?;
            return Err(Failure::Closed);
        }

        let cursor = self.resolve_cursor(
            &tx,
            reader,
            &action.change_cursor_id,
            "change",
            &query,
            &sub.spec,
            &grant,
            generation,
            qrow.epoch,
        )?;
        let in_progress: bool = tx
            .query_row(
                "SELECT 1 FROM events_subscription_progress
                 WHERE subscription_id=?1 AND cursor_id=?2",
                rusqlite::params![sub.id, cursor.id],
                |_| Ok(true),
            )
            .optional()
            .map_err(db_err)?
            .unwrap_or(false);
        if !in_progress {
            return Err(reset("游标不属于本订阅进度"));
        }

        // 重放同一订阅同一游标：返回已形成的相同批次（同内容幂等）。
        let cached: Option<(String, String)> = tx
            .query_row(
                "SELECT next_cursor_id, batch_json FROM events_batches
                 WHERE subscription_id=?1 AND from_cursor_id=?2",
                rusqlite::params![sub.id, cursor.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        if let Some((next_id, batch_json)) = cached {
            let next_cursor = self.resolve_cursor(
                &tx, reader, &next_id, "change", &query, &sub.spec, &grant, generation, qrow.epoch,
            )?;
            let stored: StoredBatch = serde_json::from_str(&batch_json)
                .map_err(|e| Failure::Unavailable(format!("批次缓存损坏：{e}")))?;
            // 重放已形成批次前按当前 row_permitted/view_visible 逐项过滤：
            // 之后被隐藏的行不再从旧游标/缓存泄露正文或存在性。
            let mut changes: Vec<ViewChanged> = Vec::new();
            let mut rows: Vec<ViewRow> = Vec::new();
            for change in &stored.changes {
                let Some(seq) = change
                    .id
                    .strip_prefix("chg-")
                    .and_then(|text| text.parse::<i64>().ok())
                else {
                    continue;
                };
                if let Some(log) = load_log_row(&tx, seq)? {
                    if let Some((current_change, maybe_row)) =
                        self.change_for_log(reader, &query, &log)
                    {
                        changes.push(current_change);
                        if let Some(row) = maybe_row {
                            rows.push(row);
                        }
                    }
                }
            }
            let filtered = changes.len() != stored.changes.len();
            let change_ids: Vec<String> = changes.iter().map(|c| c.id.clone()).collect();
            let more = if filtered {
                self.has_visible_change_after(&tx, reader, &query, next_cursor.position)?
            } else {
                stored.batch.more
            };
            let batch = ViewBatch {
                subscription_id: stored.batch.subscription_id,
                from_cursor_id: stored.batch.from_cursor_id,
                next_cursor_id: stored.batch.next_cursor_id,
                as_of: stored.batch.as_of,
                change_ids,
                more,
            };
            tx.commit().map_err(db_err)?;
            return Ok(ChangeBatchResult {
                batch,
                changes,
                rows,
            });
        }

        // 从游标位置扫描日志，完整交付一个可见事务，不拆开同事务多行。
        let logs: Vec<LogRow> = {
            let mut stmt = tx
                .prepare(
                    "SELECT seq, txn_seq, row_id, old_fact, new_fact, revision,
                            source_kind, source_id, source_revision
                     FROM events_log WHERE archive=?1 AND seq > ?2 ORDER BY seq ASC",
                )
                .map_err(db_err)?;
            let log_iter = stmt
                .query_map(rusqlite::params![reader.archive, cursor.position], |r| {
                    let old_raw: Option<String> = r.get(3)?;
                    let new_raw: Option<String> = r.get(4)?;
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        old_raw,
                        new_raw,
                        r.get::<_, i64>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, i64>(8)?,
                    ))
                })
                .map_err(db_err)?;
            let mut logs: Vec<LogRow> = Vec::new();
            for item in log_iter {
                let (
                    seq,
                    txn_seq,
                    row_id,
                    old_raw,
                    new_raw,
                    revision,
                    source_kind,
                    source_id,
                    source_revision,
                ) = item.map_err(db_err)?;
                let old_fact = match old_raw {
                    Some(t) => Some(
                        serde_json::from_str(&t)
                            .map_err(|e| Failure::Unavailable(format!("日志旧投影损坏：{e}")))?,
                    ),
                    None => None,
                };
                let new_fact = match new_raw {
                    Some(t) => Some(
                        serde_json::from_str(&t)
                            .map_err(|e| Failure::Unavailable(format!("日志新投影损坏：{e}")))?,
                    ),
                    None => None,
                };
                logs.push(LogRow {
                    seq,
                    txn_seq,
                    row_id,
                    old_fact,
                    new_fact,
                    revision,
                    source_kind,
                    source_id,
                    source_revision,
                });
            }
            logs
        };

        struct TxnResult {
            end_seq: i64,
            changes: Vec<ViewChanged>,
            rows: Vec<ViewRow>,
        }
        let mut txns: Vec<TxnResult> = Vec::new();
        let mut current_txn = 0i64;
        for log in &logs {
            if current_txn != log.txn_seq {
                current_txn = log.txn_seq;
                txns.push(TxnResult {
                    end_seq: log.seq,
                    changes: vec![],
                    rows: vec![],
                });
            }
            let tx_result = txns.last_mut().expect("txn group exists for first log row");
            tx_result.end_seq = log.seq;
            if let Some((change, maybe_row)) = self.change_for_log(reader, &query, log) {
                tx_result.changes.push(change);
                if let Some(row) = maybe_row {
                    tx_result.rows.push(row);
                }
            }
        }

        let as_of = store::rfc3339(self.now);
        let first_idx = txns.iter().position(|t| !t.changes.is_empty());
        let Some(first_idx) = first_idx else {
            let batch = ViewBatch {
                subscription_id: sub.id.clone(),
                from_cursor_id: cursor.id.clone(),
                next_cursor_id: cursor.id.clone(),
                as_of,
                change_ids: vec![],
                more: false,
            };
            tx.commit().map_err(db_err)?;
            return Ok(ChangeBatchResult {
                batch,
                changes: vec![],
                rows: vec![],
            });
        };
        let more = txns[first_idx + 1..].iter().any(|t| !t.changes.is_empty());
        let selected = txns.swap_remove(first_idx);
        let next_cursor = self.create_cursor(
            &tx,
            reader,
            &query,
            &sub.spec,
            "change",
            &grant,
            generation,
            qrow.epoch,
            selected.end_seq,
            0,
            None,
            &as_of,
            Some(&sub.id),
        )?;
        let change_ids: Vec<String> = selected.changes.iter().map(|c| c.id.clone()).collect();
        let batch = ViewBatch {
            subscription_id: sub.id.clone(),
            from_cursor_id: cursor.id.clone(),
            next_cursor_id: next_cursor.id.clone(),
            as_of: as_of.clone(),
            change_ids,
            more,
        };
        let stored = StoredBatch {
            batch: batch.clone(),
            changes: selected.changes.clone(),
            rows: selected.rows.clone(),
        };
        let stored_json = serde_json::to_string(&stored)
            .map_err(|e| Failure::Unavailable(format!("批次序列化失败：{e}")))?;
        tx.execute(
            "INSERT INTO events_batches(subscription_id, from_cursor_id, next_cursor_id, batch_json)
             VALUES(?1,?2,?3,?4)",
            rusqlite::params![sub.id, cursor.id, next_cursor.id, stored_json],
        )
        .map_err(db_err)?;
        tx.execute(
            "INSERT OR IGNORE INTO events_subscription_progress(subscription_id, cursor_id, position)
             VALUES(?1,?2,?3)",
            rusqlite::params![sub.id, next_cursor.id, next_cursor.position],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(ChangeBatchResult {
            batch,
            changes: stored.changes,
            rows: stored.rows,
        })
    }

    // ---- CancelView ---------------------------------------------------

    /// 取消本人订阅：重复、未知或他人的句柄对调用者同样无内容；已失去
    /// 内容权时仍允许清理自己的句柄（不要求 allowed，只核对身份可验证）。
    pub fn cancel_view(&mut self, reader: &Reader, action: &CancelView) -> DResult<()> {
        if !store::non_empty(&action.subscription_id) {
            return Err(invalid("CancelView 需要非空 subscriptionId"));
        }
        let identity = self.access.grant(reader, self.now, None);
        if !identity.identity_verified {
            return Err(Failure::Denied);
        }
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let Some(sub) = load_sub(&tx, &action.subscription_id).map_err(db_err)? else {
            tx.commit().map_err(db_err)?;
            return Ok(());
        };
        if sub.archive != reader.archive
            || sub.principal != reader.principal
            || sub.account != reader.account
            || sub.scope != reader.scope
            || sub.purpose != reader.purpose
        {
            // 他人的句柄对调用者同样无内容，不影响他人。
            tx.commit().map_err(db_err)?;
            return Ok(());
        }
        Self::close_sub_tx(&tx, &sub.id)?;
        tx.execute(
            "DELETE FROM events_batches WHERE subscription_id=?1",
            [&sub.id],
        )
        .map_err(db_err)?;
        tx.execute(
            "DELETE FROM events_subscription_progress WHERE subscription_id=?1",
            [&sub.id],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    // ---- 断线暂停/恢复（连接中断不等同于撤权/换代） --------------------

    pub fn pause_view(&mut self, reader: &Reader, subscription_id: &str) -> DResult<()> {
        if !store::non_empty(subscription_id) {
            return Err(invalid("订阅标识不能为空"));
        }
        self.precheck_reader(reader)?;
        let generation = self.generation()?;
        let Some(sub) = load_sub(self.db, subscription_id).map_err(db_err)? else {
            return Err(Failure::Denied);
        };
        if sub.archive != reader.archive
            || sub.principal != reader.principal
            || sub.account != reader.account
            || sub.scope != reader.scope
            || sub.purpose != reader.purpose
        {
            return Err(Failure::Denied);
        }
        let qrow = load_query(self.db, &sub.archive, &sub.query_id)
            .map_err(db_err)?
            .ok_or(Failure::Denied)?;
        let query: ViewQuery = serde_json::from_str(&qrow.spec)
            .map_err(|e| Failure::Unavailable(format!("查询条件损坏：{e}")))?;
        // 查询级拒绝（关闭查询订阅并 Denied）先于状态检查，closed 句柄也
        // 返回 Denied；有效权限下 closed 才返回 Closed。
        let grant = self.precheck_query(reader, &query)?;
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        if sub.state == "closed" {
            return Err(Failure::Closed);
        }
        if !Self::sub_binding_ok(&sub, reader, &grant, generation, qrow.epoch)
            || self.now >= sub.expires_epoch
        {
            Self::close_sub_tx(&tx, &sub.id)?;
            tx.commit().map_err(db_err)?;
            return Err(Failure::Closed);
        }
        if sub.state != "paused" {
            tx.execute(
                "UPDATE events_subscriptions SET state='paused' WHERE id=?1",
                [&sub.id],
            )
            .map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub fn resume_view(
        &mut self,
        reader: &Reader,
        subscription_id: &str,
    ) -> DResult<ViewSubscription> {
        if !store::non_empty(subscription_id) {
            return Err(invalid("订阅标识不能为空"));
        }
        self.precheck_reader(reader)?;
        let generation = self.generation()?;
        let Some(sub) = load_sub(self.db, subscription_id).map_err(db_err)? else {
            return Err(Failure::Denied);
        };
        if sub.archive != reader.archive
            || sub.principal != reader.principal
            || sub.account != reader.account
            || sub.scope != reader.scope
            || sub.purpose != reader.purpose
        {
            return Err(Failure::Denied);
        }
        let qrow = load_query(self.db, &sub.archive, &sub.query_id)
            .map_err(db_err)?
            .ok_or(Failure::Denied)?;
        let query: ViewQuery = serde_json::from_str(&qrow.spec)
            .map_err(|e| Failure::Unavailable(format!("查询条件损坏：{e}")))?;
        // 查询级拒绝（关闭查询订阅并 Denied）先于状态检查，closed 句柄也
        // 返回 Denied；有效权限下 closed 才返回 Closed。
        let grant = self.precheck_query(reader, &query)?;
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        if sub.state == "closed" {
            return Err(Failure::Closed);
        }
        if !Self::sub_binding_ok(&sub, reader, &grant, generation, qrow.epoch)
            || self.now >= sub.expires_epoch
        {
            Self::close_sub_tx(&tx, &sub.id)?;
            tx.commit().map_err(db_err)?;
            return Err(Failure::Closed);
        }
        tx.execute(
            "UPDATE events_subscriptions SET state='live' WHERE id=?1",
            [&sub.id],
        )
        .map_err(db_err)?;
        let mut resumed = sub.clone();
        resumed.state = "live".to_string();
        tx.commit().map_err(db_err)?;
        Ok(Self::view_subscription(&resumed))
    }

    // ---- RebuildView --------------------------------------------------

    /// 重建视图：先鉴权（拒绝时快照端口调用为 0），再从获准来源取完整
    /// 快照，影子构建完成后在同一 SQLite 事务只替换本查询拥有的查询快照
    /// 并递增该查询代次、关闭该查询旧订阅；不覆盖其他查询共享的档案投影。
    /// 失败时原可用视图与旧句柄保持可用。
    pub fn rebuild_view(
        &mut self,
        reader: &Reader,
        action: &RebuildView,
    ) -> DResult<ViewPageResult> {
        self.precheck_reader(reader)?;
        if !store::non_empty(&action.query_id) {
            return Err(invalid("RebuildView 需要非空 queryId"));
        }
        let qrow = load_query(self.db, &reader.archive, &action.query_id)
            .map_err(db_err)?
            .ok_or(Failure::Denied)?;
        Self::ensure_query_owner(&qrow, reader)?;
        let query: ViewQuery = serde_json::from_str(&qrow.spec)
            .map_err(|e| Failure::Unavailable(format!("查询条件损坏：{e}")))?;
        let grant = self.precheck_query(reader, &query)?;
        let generation = self.generation()?;
        let req = ProjectionReadRequest {
            reader: reader.clone(),
            archive: reader.archive.clone(),
            query: query.clone(),
            now: self.now,
        };
        let facts = match self.snapshots.read_projection(&req) {
            RowsRead::Rows(rows) => rows,
            RowsRead::Unavailable(detail) => return Err(Failure::Unavailable(detail)),
            RowsRead::Unsupported(detail) => return Err(Failure::Unsupported(detail)),
        };
        let mut seen_ids: HashSet<String> = HashSet::new();
        for fact in &facts {
            if !store::non_empty(&fact.row_id)
                || !store::non_empty(&fact.source_kind)
                || !store::non_empty(&fact.source_id)
                || fact.revision < 0
                || fact.source_revision < 0
                || (!fact.deleted
                    && !fact
                        .updated_at
                        .as_deref()
                        .map(store::non_empty)
                        .unwrap_or(false))
                || !seen_ids.insert(fact.row_id.clone())
            {
                return Err(reset("重建快照不完整或含重复行"));
            }
        }

        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let current_epoch = load_query(&tx, &reader.archive, &action.query_id)
            .map_err(db_err)?
            .ok_or(Failure::Denied)?
            .epoch;
        let new_epoch = current_epoch + 1;
        // 仅替换本查询拥有的快照，绝不清空档案共享 events_projection。
        tx.execute(
            "DELETE FROM events_query_snapshots WHERE archive=?1 AND query_id=?2",
            rusqlite::params![reader.archive, action.query_id],
        )
        .map_err(db_err)?;
        for fact in &facts {
            let json = serde_json::to_string(fact)
                .map_err(|e| Failure::Unavailable(format!("行序列化失败：{e}")))?;
            let existing_current = load_current(&tx, &reader.archive, &fact.row_id)?;
            let update_current = match &existing_current {
                None => true,
                Some(old) => fact.revision > old.revision,
            };
            if update_current {
                tx.execute(
                    "INSERT INTO events_current(archive, row_id, fact) VALUES(?1,?2,?3)
                     ON CONFLICT(archive, row_id) DO UPDATE SET fact=excluded.fact",
                    rusqlite::params![reader.archive, fact.row_id, json],
                )
                .map_err(db_err)?;
            }
            if !fact.deleted {
                tx.execute(
                    "INSERT INTO events_query_snapshots(archive, query_id, row_id, fact)
                     VALUES(?1,?2,?3,?4)",
                    rusqlite::params![reader.archive, action.query_id, fact.row_id, json],
                )
                .map_err(db_err)?;
            }
        }
        tx.execute(
            "UPDATE events_queries SET epoch=?3, rebuilt=1 WHERE archive=?1 AND query_id=?2",
            rusqlite::params![reader.archive, action.query_id, new_epoch],
        )
        .map_err(db_err)?;
        tx.execute(
            "UPDATE events_subscriptions SET state='closed'
             WHERE archive=?1 AND query_id=?2 AND state != 'closed'",
            rusqlite::params![reader.archive, action.query_id],
        )
        .map_err(db_err)?;
        tx.execute(
            "DELETE FROM events_batches WHERE subscription_id IN (
                SELECT id FROM events_subscriptions WHERE archive=?1 AND query_id=?2)",
            rusqlite::params![reader.archive, action.query_id],
        )
        .map_err(db_err)?;
        tx.execute(
            "DELETE FROM events_subscription_progress WHERE subscription_id IN (
                SELECT id FROM events_subscriptions WHERE archive=?1 AND query_id=?2)",
            rusqlite::params![reader.archive, action.query_id],
        )
        .map_err(db_err)?;
        let rows = self.collect_visible_facts(&tx, reader, &reader.archive, &query, true)?;
        let head = current_log_head(&tx)?;
        let as_of = store::rfc3339(self.now);
        let result = self.make_first_page(
            &tx, reader, &query, &qrow.spec, &grant, generation, new_epoch, rows, as_of, head,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }
}
