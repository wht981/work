use super::store;
use handoff::api::events::{ViewBatch, ViewChanged, ViewPage, ViewQuery, ViewRow};
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

pub(super) fn default_audience() -> Vec<String> {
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

    pub(super) fn message_sequence(&self) -> Option<u64> {
        if self.source_kind != "Message" {
            return None;
        }
        self.provenance
            .iter()
            .find_map(|p| p.strip_prefix("sequence:")?.parse().ok())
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

impl RowFact {
    pub(super) fn complete(&self) -> bool {
        store::non_empty(&self.row_id)
            && store::non_empty(&self.source_kind)
            && store::non_empty(&self.source_id)
            && self.revision >= 0
            && self.source_revision >= 0
            && (self.deleted || self.updated_at.as_deref().is_some_and(store::non_empty))
    }
}
