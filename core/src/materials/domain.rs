//! 领域逻辑：12 个 contract 动作、观测入口与事件登记。
//! 方法不嵌套事务，写动作各自占一个事务，由档案的唯一核心串行调用。
use crate::materials::store;
use crate::materials::{conflict, invalid, missing, stale, Failure};
use handoff::api::files::{
    Branch, BrowseMaterials, Commit, DiscloseReference, GitPlan, InspectGit, InspectLocation,
    Material, MaterialVersion, PreviewGit, PreviewReference, ReadGit, ReadMaterial, Reference,
    RegisterMaterial, RemoveReference, Repository, RevokeSource, SelectReference, Source,
    SubmitGit, WorkLocation, Worktree,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub type PortResult<T> = Result<T, Failure>;

pub const KIND_TEXT: &str = "text";
pub const KIND_BINARY: &str = "binary";
pub const DIRECTION_FORWARD: &str = "forward";
pub const DIRECTION_BACKWARD: &str = "backward";
pub const STATE_AVAILABLE: &str = "available";
pub const STATE_UNAVAILABLE: &str = "unavailable";
pub const STATE_REVOKED: &str = "revoked";
pub const STATE_SELECTED: &str = "selected";
pub const STATE_REMOVED: &str = "removed";
pub const STATE_VERIFIED: &str = "verified";

const PREVIEW_TTL_SECS: i64 = 300;

fn db_err<E: std::fmt::Display>(_: E) -> Failure {
    Failure::Unknown
}

fn check_id(value: &str, field: &str) -> PortResult<String> {
    let trimmed = store::trim_owned(value);
    if trimmed.is_empty() {
        return invalid(format!("{field} 为空"));
    }
    Ok(trimmed)
}

fn check_revision(value: i64, field: &str) -> PortResult<()> {
    if !(0..9_007_199_254_740_991).contains(&value) {
        return invalid(format!("{field} 不是安全整数"));
    }
    Ok(())
}

// ---- 窄端口 ----------------------------------------------------------

/// 当前调用主体（核实的)权限核对端口。每个 contract 动作按其权限
/// （read/write/external_read/disclose/execute）先经本端口授权；缺省拒绝。
/// 权限事实归 #70（授权）与 #67/#69，接线项登记在 README 与任务记录。
#[derive(Clone, Debug, PartialEq)]
pub struct AccessRequest {
    pub actor: String,
    pub action: String,
    pub permission: String,
    pub source_id: Option<String>,
    pub scope_id: Option<String>,
    pub object_id: Option<String>,
    pub destination_id: Option<String>,
    pub purpose_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AccessVerdict {
    /// 已授权，附当前主体账户/档案身份与授权修订；去重台账按
    /// actor + account 隔离，跨主体同 requestId/request_key 视为冲突。
    Granted {
        account_id: String,
        revision: i64,
    },
    Denied,
    Expired,
    Revoked,
    Unknown,
}

pub trait AccessPort {
    fn authorize(&self, request: &AccessRequest) -> AccessVerdict;
}

/// 缺省权限端口：一律拒绝，任何动作零写入零外调。
pub struct DenyAllAccess;
impl AccessPort for DenyAllAccess {
    fn authorize(&self, _request: &AccessRequest) -> AccessVerdict {
        AccessVerdict::Denied
    }
}

/// 授权范围核对：打开/绑定 Project 或选择工作位置绝不自动授予目录访问，
/// 每次外部读取前逐项核对。权限事实归 #70，#74 接线。
#[derive(Clone, Debug, PartialEq)]
pub struct ScopeQuery {
    pub actor: String,
    pub scope_id: String,
    pub host_id: String,
    pub root_id: String,
    pub directory_id: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ScopeVerdict {
    /// 当前有效，附授权修订。
    Granted { revision: i64 },
    /// 未覆盖该位置或已拒绝。
    Denied,
    /// 已过有效期。
    Expired,
    /// 已撤回。
    Revoked,
    /// 无法核实权限状态；按拒绝处理（未知权限拒绝）。
    Unknown,
}

pub trait ScopeAccessPort {
    fn check(&self, query: &ScopeQuery) -> ScopeVerdict;
}

/// 缺省范围端口：一律拒绝，任何外部读取调用次数为 0。
pub struct DenyAllScope;
impl ScopeAccessPort for DenyAllScope {
    fn check(&self, _query: &ScopeQuery) -> ScopeVerdict {
        ScopeVerdict::Denied
    }
}

static DENY_ALL_ACCESS: DenyAllAccess = DenyAllAccess;

/// 外部文件/目录只读端口。实现方负责真实主机解析；核心在调用前后
/// 各自核对范围与版本。测试只用合成替身，禁止读真实目录。
#[derive(Clone, Debug, PartialEq)]
pub struct InspectRequest {
    pub actor: String,
    pub host_id: String,
    pub root_id: String,
    pub candidate_id: String,
    pub scope_id: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DirFact {
    pub host_id: String,
    pub root_id: String,
    /// 主机核实后的目录身份（位置引用）。
    pub directory_id: String,
    /// 主机核实的选定根规范化绝对路径（仅用于核心前缀包含校验）。
    pub root_path: String,
    /// 规范化后的绝对路径（供前缀校验，不向界面暴露）。
    pub resolved_path: String,
    /// 符号链接终点跳出授权根。
    pub link_escaped: bool,
    /// 涉及检出时由主机带回的绑定（修订以核心登记为准）。
    pub repository_id: Option<String>,
    pub worktree_id: Option<String>,
    /// 主机核实的工作树证据；提供时核心可在同一事务登记仓库与工作树。
    pub worktree_fact: Option<WorktreeFact>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InspectReply {
    Resolved(DirFact),
    /// 同名候选需选择。
    Candidates(Vec<Candidate>),
    /// 主机或目录当前不可核实。
    Unavailable,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadRequest {
    pub actor: String,
    pub host_id: String,
    pub root_id: String,
    pub directory_id: String,
    /// 版本在来源内的相对定位。
    pub relative_id: String,
    pub content_id: String,
    pub start: Option<i64>,
    pub end: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadReply {
    /// 读到的片段（仅请求范围）。
    pub text: String,
    /// 接收时核实的整版内容证据。
    pub content_id: String,
}

pub trait SourceReadPort {
    fn inspect(&self, req: &InspectRequest) -> PortResult<InspectReply>;
    fn read(&self, req: &ReadRequest) -> PortResult<ReadReply>;
}

/// Git 只读核对端口。Git 是可选能力：端口缺席时普通目录动作可用，
/// 依赖检出身份的动作返回 unsupported，不伪造 Git 信息。
#[derive(Clone, Debug, PartialEq)]
pub struct GitObserveRequest {
    pub actor: String,
    pub location_id: String,
    pub directory_id: String,
    pub scope_id: String,
    /// 可选比较版本（Commit id），按仓库与对象标识核对，不是分支名。
    pub compare_ids: Vec<String>,
    pub run_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorktreeFact {
    pub worktree_id: String,
    pub directory_id: String,
    pub registration_id: String,
    pub primary: bool,
    pub manager: String,
    pub harness_id: Option<String>,
    pub creation_run_id: Option<String>,
    /// 分支名（可变引用，移动须换修订），分离检出为 None。
    pub branch: Option<String>,
    /// HEAD 提交对象标识（不可变）。
    pub head: Option<String>,
    pub content_id: String,
    pub risks: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BranchFact {
    pub name: String,
    pub tip: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommitFact {
    pub object_id: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GitObservation {
    pub repository_id: String,
    pub host_id: String,
    pub root_id: String,
    pub worktree: WorktreeFact,
    pub branches: Vec<BranchFact>,
    pub commits: Vec<CommitFact>,
    pub staged: Vec<String>,
    pub unstaged: Vec<String>,
    pub untracked: Vec<String>,
    pub unknown: Vec<String>,
}

pub trait GitReadPort {
    fn observe(&self, req: &GitObserveRequest) -> PortResult<GitObservation>;
}

/// Git 派发与原尝试只读核对端口（E 域入口，#70 拥有许可、Run 与
/// Receipt；SubmitGit 是 SubmitRun 的 Git 业务意图，转交同一
/// requestId 与核心解析的 scopeId；InspectGit 涉及原尝试时只调用
/// reconcile，不再发第二次查询）。
#[derive(Clone, Debug, PartialEq)]
pub enum RunReply {
    Dispatched {
        run_id: String,
        receipt: Option<String>,
    },
    /// 批准记录无法核实，需要重新批准。
    NeedsApproval,
    /// 许可不足或目标冲突。
    Rejected(String),
    /// 结果未知；保留原尝试，禁止自动重发。
    Unknown { run_id: Option<String> },
}

/// 批准核对结果（§09 批准记录归外部域，核心只消费裁决）。
#[derive(Clone, Debug, PartialEq)]
pub enum ApprovalVerdict {
    Approved,
    Denied,
    Expired,
    /// 批准记录无法核实，需要重新批准；不派发。
    NeedsApproval,
}

pub trait GitRunPort {
    /// 执行前核对独立批准记录。默认无法核实（不派发）。
    fn authorize(&self, _actor: &str, _plan: &GitPlan, _approval_id: &str) -> ApprovalVerdict {
        ApprovalVerdict::NeedsApproval
    }
    fn submit(
        &self,
        actor: &str,
        plan: &GitPlan,
        approval_id: &str,
        request_id: &str,
    ) -> PortResult<RunReply>;
    fn reconcile(&self, actor: &str, run_id: &str) -> PortResult<RunReply>;
}

/// 披露端口：只把预览内的片段交还指定目的地。run_id 存在时表示
/// 交还原工具，委托方按 ReturnToolResult 只转交一次（E 域语义）。
#[derive(Clone, Debug, PartialEq)]
pub struct DiscloseRequest {
    pub actor: String,
    pub reference_id: String,
    pub destination_id: String,
    pub purpose_id: String,
    pub run_id: Option<String>,
    pub version_id: String,
    pub content_id: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DiscloseReply {
    Delivered {
        receipt: String,
    },
    /// 交还途中发现撤回。
    Revoked,
    /// 结果未知；保留原尝试。
    Unknown,
}

/// 披露许可裁决。批准归 09，核心只在交付前消费。
#[derive(Clone, Debug, PartialEq)]
pub enum DiscloseVerdict {
    Approved,
    Denied,
    Expired,
    /// 目的或版本已改变，需重新批准。
    PurposeChanged,
}

pub trait DisclosePort {
    /// 交付前核对目的、接收方与精确片段许可。默认拒绝（零交还）。
    fn authorize(&self, _req: &DiscloseRequest) -> DiscloseVerdict {
        DiscloseVerdict::Denied
    }
    fn deliver(&self, req: &DiscloseRequest) -> PortResult<DiscloseReply>;
}

/// 手选快照登记处（04 域，#74 接线）。selectionId 只解析核心已接收的
/// 范围和快照，不接受界面自报的路径或可信身份。
pub trait SelectionPort {
    fn resolve(&self, actor: &str, selection_id: &str) -> Option<SelectionSnapshot>;
}

/// 缺省选择登记处：一律无快照（拒绝，零副作用）。
pub struct NoSelections;
impl SelectionPort for NoSelections {
    fn resolve(&self, _actor: &str, _selection_id: &str) -> Option<SelectionSnapshot> {
        None
    }
}

/// 别名，便于调用方按语义使用。
pub type DenyAllSelections = NoSelections;

/// 项目关联事实端口（#67 拥有 Project 与 ProjectLink）。
#[derive(Clone, Debug, PartialEq)]
pub enum ProjectVerdict {
    /// 项目存在且与该来源有关联，附项目修订。
    Linked { revision: i64 },
    /// 项目与该来源无关联。
    NotLinked,
    /// 项目不存在。
    Unknown,
    /// 事实当前不可核实。
    Unavailable,
}

pub trait ProjectFactPort {
    fn check_source(&self, actor: &str, project_id: &str, source_id: &str) -> ProjectVerdict;
}

// ---- 视图与结果 --------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub candidate_id: String,
    pub host_id: String,
    pub root_id: String,
    pub directory_id: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReferenceView {
    pub reference: Reference,
    /// anchor > focus 的反向选区方向原样保留（与 chat 域一致）。
    pub direction: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StaleNotice {
    pub reference: Reference,
    pub current_version_id: Option<String>,
    /// 无确认映射时不重定位，保留原草稿与原选区。
    pub relocate: bool,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrowseEntry {
    pub material: Material,
    pub versions: Vec<MaterialVersion>,
    /// 本地是否留存有正文（撤回后派生缓存被清除则为 false）。
    pub retained: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContentDiff {
    pub from_version_id: String,
    pub to_version_id: String,
    pub added: usize,
    pub removed: usize,
    pub equal: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrowseView {
    pub source: Source,
    pub materials: Vec<BrowseEntry>,
    pub diff: Option<ContentDiff>,
    /// 请求的版本本地未留存的说明。
    pub missing: Vec<String>,
}

/// 手选快照：selectionId 只指向核心已接收的范围和快照，不接受界面
/// 自报的路径或可信身份。由选择登记处（04 域，#74 接线）提供。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SelectionSnapshot {
    pub selection_id: String,
    pub origin_id: String,
    pub account_id: String,
    pub root_id: String,
    pub host_id: Option<String>,
    pub object_id: String,
    pub content_id: String,
    pub kind: String,
    pub content: Option<String>,
    /// 来源内单调序号（换版核对依据）。
    pub seq: i64,
    pub observed_at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegisterOutcome {
    pub source: Source,
    pub material: Material,
    pub version: MaterialVersion,
    /// 同标识同参重放返回首次提交结果。
    pub replayed: bool,
    /// 本次是否登记了新事实（同事实重报为零副作用）。
    pub changed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PreviewOutcome {
    Excerpt(Excerpt),
    /// 引用已移除或内容未留存；原文件与草稿仍在。
    Missing(String),
    /// 材料已换版，请重新定位；无确认映射不套用旧偏移。
    Stale(StaleNotice),
    /// 来源已撤回，只显示允许保留的缺失原因。
    Revoked(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Excerpt {
    pub reference: ReferenceView,
    pub destination_id: Option<String>,
    pub version_id: String,
    pub content_id: String,
    /// 允许展示的精确片段；二进制为 None。
    pub text: Option<String>,
    pub start: Option<i64>,
    pub end: Option<i64>,
    /// 缺项与披露差异说明。
    pub withheld: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ReadOutcome {
    Content(ReadContent),
    Missing(String),
    Stale(StaleNotice),
    Revoked(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReadContent {
    pub reference: ReferenceView,
    pub version: MaterialVersion,
    /// 受限内容（仅获准片段）；读取成功不授予保存或披露许可。
    pub text: String,
    pub start: Option<i64>,
    pub end: Option<i64>,
    /// 版本证据。
    pub content_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RevokeOutcome {
    pub source: Source,
    /// 受影响的可见引用。
    pub affected_references: Vec<String>,
    /// 已清除的派生内容缓存条数（版本正文 + F3 台账结果）。
    pub cache_cleared: usize,
    /// 无法收回的已交还副本说明（含结果未知的披露）。
    pub retained: Vec<String>,
    /// 清除失败或隔离待处理的缓存条目；整笔事务失败时不返回结果。
    pub pending_cleanup: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum LocationOutcome {
    /// 已核实并登记的位置引用。
    Verified(WorkLocation),
    /// 同名或歧义候选，需按可见候选明确选择。
    Clarify(Vec<Candidate>),
    /// 主机或目录当前不可核实，可稍后手动重查。
    Unavailable(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DiscloseOutcome {
    pub disclosure_id: String,
    pub reference_id: String,
    pub destination_id: String,
    pub run_id: Option<String>,
    pub receipt: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GitView {
    pub repository: Repository,
    pub worktrees: Vec<Worktree>,
    pub branches: Vec<Branch>,
    /// 当前检出的 HEAD 提交（不可变对象）。
    pub head: Option<Commit>,
    /// 缺项按未知列出，不启动扫描也不伪造。
    pub unknown: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum InspectOutcome {
    Observed(GitObservationView),
    /// 原尝试核对结果（经 E 的只读入口）。
    Run(RunState),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GitObservationView {
    pub repository: Repository,
    pub worktree: Worktree,
    pub branches: Vec<Branch>,
    pub commits: Vec<Commit>,
    pub staged: Vec<String>,
    pub unstaged: Vec<String>,
    pub untracked: Vec<String>,
    pub unknown: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunState {
    pub run_id: String,
    pub state: String,
    pub receipt: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SubmitOutcome {
    Dispatched {
        run_id: String,
        receipt: Option<String>,
        plan_id: String,
    },
    /// 批准无法核实，需重新批准；未派发。
    NeedsApproval,
    /// 预览冻结的风险仍存在，阻止；未派发。
    Blocked { reasons: Vec<String> },
    /// 已登记但结果未知；保留原尝试，只允许只读核对。
    Unknown { run_id: Option<String> },
}

/// 版本观测入口的裁决（MaterialVersionObserved 应用语义）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ObserveVerdict {
    /// 下一序号，已登记并前移当前指针。
    Updated,
    /// 同序号同内容，重复观测零副作用。
    Duplicate,
    /// 同序号异内容，隔离待核实，不覆盖。
    Conflict,
    /// 迟到旧版本，归原版登记，不前移指针、不覆盖当前。
    Historical,
    /// 序号有缺口，需重同步，未应用。
    Resync,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VersionObservation {
    pub version_id: String,
    pub content_id: String,
    pub kind: String,
    pub content: Option<String>,
    pub seq: i64,
    pub observed_at: String,
    pub location_id: Option<String>,
    pub repository_id: Option<String>,
    pub commit_id: Option<String>,
    pub relative_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoredEvent {
    pub seq: i64,
    pub event_id: String,
    pub kind: String,
    pub object_id: String,
    pub revision: i64,
    pub payload: Value,
}

/// 台账里持久化的拒绝记录（重放原样返回，零外调）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct RefusalRecord {
    candidate: String,
    detail: String,
    candidates: Vec<Candidate>,
}

fn refusal_record(failure: &Failure) -> RefusalRecord {
    let (detail, candidates) = match failure {
        Failure::Invalid(d)
        | Failure::Range(d)
        | Failure::Stale(d)
        | Failure::Conflict(d)
        | Failure::Missing(d)
        | Failure::Busy(d)
        | Failure::Unsupported(d)
        | Failure::Unavailable(d) => (d.clone(), Vec::new()),
        Failure::Clarify(c) => (String::new(), c.clone()),
        Failure::Denied | Failure::Expired | Failure::Revoked | Failure::Unknown => {
            (String::new(), Vec::new())
        }
    };
    RefusalRecord {
        candidate: failure.candidate().to_string(),
        detail,
        candidates,
    }
}

fn refusal_failure(record: &RefusalRecord) -> Failure {
    match record.candidate.as_str() {
        "invalid" => Failure::Invalid(record.detail.clone()),
        "clarify" => Failure::Clarify(record.candidates.clone()),
        "range" => Failure::Range(record.detail.clone()),
        "denied" => Failure::Denied,
        "expired" => Failure::Expired,
        "revoked" => Failure::Revoked,
        "stale" => Failure::Stale(record.detail.clone()),
        "conflict" => Failure::Conflict(record.detail.clone()),
        "missing" => Failure::Missing(record.detail.clone()),
        "busy" => Failure::Busy(record.detail.clone()),
        "unsupported" => Failure::Unsupported(record.detail.clone()),
        "unavailable" => Failure::Unavailable(record.detail.clone()),
        _ => Failure::Unknown,
    }
}

// ---- 存储行读取 --------------------------------------------------------

fn begin(db: &Connection) -> PortResult<rusqlite::Transaction<'_>> {
    rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)
        .map_err(db_err)
}

fn fetch_source(db: &Connection, id: &str) -> PortResult<Option<Source>> {
    db.query_row(
        "SELECT id,revision,origin_id,account_id,root_id,host_id,state,checked_at
         FROM files_sources WHERE id=?1",
        [id],
        |r| {
            Ok(Source {
                id: r.get(0)?,
                revision: r.get(1)?,
                origin_id: r.get(2)?,
                account_id: r.get(3)?,
                root_id: r.get(4)?,
                host_id: r.get(5)?,
                state: r.get(6)?,
                checked_at: r.get(7)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

fn fetch_material(db: &Connection, id: &str) -> PortResult<Option<Material>> {
    db.query_row(
        "SELECT id,source_id,object_id,revision,version_id FROM files_materials WHERE id=?1",
        [id],
        |r| {
            Ok(Material {
                id: r.get(0)?,
                source_id: r.get(1)?,
                object_id: r.get(2)?,
                revision: r.get(3)?,
                version_id: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

fn fetch_material_by_object(
    db: &Connection,
    source_id: &str,
    object_id: &str,
) -> PortResult<Option<Material>> {
    db.query_row(
        "SELECT id,source_id,object_id,revision,version_id FROM files_materials
         WHERE source_id=?1 AND object_id=?2",
        params![source_id, object_id],
        |r| {
            Ok(Material {
                id: r.get(0)?,
                source_id: r.get(1)?,
                object_id: r.get(2)?,
                revision: r.get(3)?,
                version_id: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

fn fetch_material_seq(db: &Connection, id: &str) -> PortResult<i64> {
    db.query_row("SELECT seq FROM files_materials WHERE id=?1", [id], |r| {
        r.get(0)
    })
    .map_err(db_err)
}

fn fetch_version(db: &Connection, id: &str) -> PortResult<Option<MaterialVersion>> {
    db.query_row(
        "SELECT id,material_id,content_id,location_id,repository_id,commit_id,relative_id,observed_at
         FROM files_versions WHERE id=?1",
        [id],
        |r| {
            Ok(MaterialVersion {
                id: r.get(0)?,
                material_id: r.get(1)?,
                content_id: r.get(2)?,
                location_id: r.get(3)?,
                repository_id: r.get(4)?,
                commit_id: r.get(5)?,
                relative_id: r.get(6)?,
                observed_at: r.get(7)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

pub(crate) struct VersionRow {
    pub(crate) version: MaterialVersion,
    #[allow(dead_code)]
    pub(crate) seq: i64,
    pub(crate) kind: String,
    pub(crate) content: Option<String>,
}

pub(crate) fn fetch_version_row(db: &Connection, id: &str) -> PortResult<Option<VersionRow>> {
    db.query_row(
        "SELECT id,material_id,content_id,location_id,repository_id,commit_id,relative_id,observed_at,
                seq,kind,content
         FROM files_versions WHERE id=?1",
        [id],
        |r| {
            Ok(VersionRow {
                version: MaterialVersion {
                    id: r.get(0)?,
                    material_id: r.get(1)?,
                    content_id: r.get(2)?,
                    location_id: r.get(3)?,
                    repository_id: r.get(4)?,
                    commit_id: r.get(5)?,
                    relative_id: r.get(6)?,
                    observed_at: r.get(7)?,
                },
                seq: r.get(8)?,
                kind: r.get(9)?,
                content: r.get(10)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

fn fetch_reference(db: &Connection, id: &str) -> PortResult<Option<(Reference, String)>> {
    db.query_row(
        "SELECT id,source_id,material_id,version_id,start,end,revision,state,direction
         FROM files_references WHERE id=?1",
        [id],
        |r| {
            Ok((
                Reference {
                    id: r.get(0)?,
                    source_id: r.get(1)?,
                    material_id: r.get(2)?,
                    version_id: r.get(3)?,
                    start: r.get(4)?,
                    end: r.get(5)?,
                    revision: r.get(6)?,
                    state: r.get(7)?,
                },
                r.get(8)?,
            ))
        },
    )
    .optional()
    .map_err(db_err)
}

fn fetch_location(db: &Connection, id: &str) -> PortResult<Option<WorkLocation>> {
    db.query_row(
        "SELECT id,revision,source_id,source_revision,host_id,root_id,directory_id,scope_id,
                project_id,project_revision,repository_id,worktree_id,worktree_revision,
                checked_at,state
         FROM files_locations WHERE id=?1",
        [id],
        |r| {
            Ok(WorkLocation {
                id: r.get(0)?,
                revision: r.get(1)?,
                source_id: r.get(2)?,
                source_revision: r.get(3)?,
                host_id: r.get(4)?,
                root_id: r.get(5)?,
                directory_id: r.get(6)?,
                scope_id: r.get(7)?,
                project_id: r.get(8)?,
                project_revision: r.get(9)?,
                repository_id: r.get(10)?,
                worktree_id: r.get(11)?,
                worktree_revision: r.get(12)?,
                checked_at: r.get(13)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

fn fetch_repository(db: &Connection, id: &str) -> PortResult<Option<Repository>> {
    db.query_row(
        "SELECT id,host_id,root_id,revision FROM files_repositories WHERE id=?1",
        [id],
        |r| {
            Ok(Repository {
                id: r.get(0)?,
                host_id: r.get(1)?,
                root_id: r.get(2)?,
                revision: r.get(3)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

struct WorktreeRow {
    worktree: Worktree,
    unknown: Vec<String>,
}

fn parse_json_list(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

fn fetch_worktree(db: &Connection, id: &str) -> PortResult<Option<WorktreeRow>> {
    db.query_row(
        "SELECT id,repository_id,directory_id,registration_id,revision,\"primary\",manager,
                harness_id,creation_run_id,branch_id,head_id,content_id,risks,unknown,checked_at
         FROM files_worktrees WHERE id=?1",
        [id],
        |r| {
            let risks: String = r.get(12)?;
            let unknown: String = r.get(13)?;
            Ok(WorktreeRow {
                worktree: Worktree {
                    id: r.get(0)?,
                    repository_id: r.get(1)?,
                    directory_id: r.get(2)?,
                    registration_id: r.get(3)?,
                    revision: r.get(4)?,
                    primary: r.get::<_, i64>(5)? != 0,
                    manager: r.get(6)?,
                    harness_id: r.get(7)?,
                    creation_run_id: r.get(8)?,
                    branch_id: r.get(9)?,
                    head_id: r.get(10)?,
                    content_id: r.get(11)?,
                    risks: parse_json_list(&risks),
                    checked_at: r.get(14)?,
                },
                unknown: parse_json_list(&unknown),
            })
        },
    )
    .optional()
    .map_err(db_err)
}

fn fetch_branch(db: &Connection, id: &str) -> PortResult<Option<Branch>> {
    db.query_row(
        "SELECT id,repository_id,name,tip_id,revision FROM files_branches WHERE id=?1",
        [id],
        |r| {
            Ok(Branch {
                id: r.get(0)?,
                repository_id: r.get(1)?,
                name: r.get(2)?,
                tip_id: r.get(3)?,
                revision: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

fn fetch_commit(db: &Connection, id: &str) -> PortResult<Option<Commit>> {
    db.query_row(
        "SELECT id,repository_id,object_id FROM files_commits WHERE id=?1",
        [id],
        |r| {
            Ok(Commit {
                id: r.get(0)?,
                repository_id: r.get(1)?,
                object_id: r.get(2)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

// ---- 请求去重与 F3 查询去重台账 ----------------------------------------

/// 先按全局 requestId 探测归属主体：跨主体同号一律冲突，不泄露旧结果。
fn peek_request_actor(db: &Connection, request_id: &str) -> PortResult<Option<String>> {
    db.query_row(
        "SELECT actor FROM files_requests WHERE request_id=?1",
        [request_id],
        |r| r.get(0),
    )
    .optional()
    .map_err(db_err)
}

fn peek_lookup_actor(db: &Connection, request_key: &str) -> PortResult<Option<String>> {
    db.query_row(
        "SELECT actor FROM files_lookups WHERE request_key=?1",
        [request_key],
        |r| r.get(0),
    )
    .optional()
    .map_err(db_err)
}

/// 同标识异参/跨主体在触碰业务状态前即冲突；不返回已登记结果。
fn request_identity_check(
    db: &Connection,
    actor: &str,
    account_id: &str,
    request_id: &str,
    action: &str,
    frozen: &Value,
) -> PortResult<()> {
    let row: Option<(String, String, String, String)> = db
        .query_row(
            "SELECT actor,account_id,action,frozen FROM files_requests WHERE request_id=?1",
            [request_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(db_err)?;
    if let Some((stored_actor, stored_account, stored_action, stored_frozen)) = row {
        if stored_actor != actor || stored_account != account_id {
            return conflict(format!("requestId {request_id} 属于其他主体"));
        }
        if stored_action != action || stored_frozen != frozen.to_string() {
            return conflict(format!("requestId {request_id} 已用于不同输入"));
        }
    }
    Ok(())
}

/// 读取已登记写请求结果。空串表示「已登记但未完成」（崩溃在途），
/// 返回 Unknown，禁止自动重发。台账按全局 requestId 定位，跨主体
/// （actor 或 accountId 不同）一律冲突，不返回他人结果。
fn load_request(
    db: &Connection,
    actor: &str,
    account_id: &str,
    request_id: &str,
    action: &str,
    frozen: &Value,
) -> PortResult<Option<String>> {
    let row: Option<(String, String, String, String, String)> = db
        .query_row(
            "SELECT actor,account_id,action,frozen,result FROM files_requests WHERE request_id=?1",
            [request_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(db_err)?;
    match row {
        None => Ok(None),
        Some((stored_actor, stored_account, stored_action, stored_frozen, result)) => {
            if stored_actor != actor || stored_account != account_id {
                return conflict(format!("requestId {request_id} 属于其他主体"));
            }
            if stored_action != action || stored_frozen != frozen.to_string() {
                return conflict(format!("requestId {request_id} 已用于不同输入"));
            }
            Ok(Some(result))
        }
    }
}

fn authorize_access(
    access: &dyn AccessPort,
    actor: &str,
    action: &str,
    permission: &str,
    source_id: Option<&str>,
    scope_id: Option<&str>,
    object_id: Option<&str>,
    destination_id: Option<&str>,
    purpose_id: Option<&str>,
) -> PortResult<String> {
    let request = AccessRequest {
        actor: actor.to_string(),
        action: action.to_string(),
        permission: permission.to_string(),
        source_id: source_id.map(str::to_string),
        scope_id: scope_id.map(str::to_string),
        object_id: object_id.map(str::to_string),
        destination_id: destination_id.map(str::to_string),
        purpose_id: purpose_id.map(str::to_string),
    };
    match access.authorize(&request) {
        AccessVerdict::Granted {
            account_id,
            revision,
        } => {
            check_revision(revision, "accessRevision")?;
            let account_id = account_id.trim().to_string();
            if account_id.is_empty() {
                return Err(Failure::Denied);
            }
            Ok(account_id)
        }
        AccessVerdict::Denied | AccessVerdict::Unknown => Err(Failure::Denied),
        AccessVerdict::Expired => Err(Failure::Expired),
        AccessVerdict::Revoked => Err(Failure::Revoked),
    }
}

fn source_owner(db: &Connection, source_id: &str) -> PortResult<Option<(String, String)>> {
    db.query_row(
        "SELECT owner_actor,owner_account FROM files_sources WHERE id=?1",
        [source_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(db_err)
}

fn require_source_owner(
    db: &Connection,
    source_id: &str,
    actor: &str,
    account_id: &str,
) -> PortResult<()> {
    match source_owner(db, source_id)? {
        Some((owner_actor, owner_account))
            if owner_actor == actor && owner_account == account_id =>
        {
            Ok(())
        }
        _ => Err(Failure::Denied),
    }
}

fn repository_owner(db: &Connection, repo_id: &str) -> PortResult<Option<(String, String)>> {
    db.query_row(
        "SELECT owner_actor,owner_account FROM files_repositories WHERE id=?1",
        [repo_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(db_err)
}

fn require_repository_owner(
    db: &Connection,
    repo_id: &str,
    actor: &str,
    account_id: &str,
) -> PortResult<()> {
    match repository_owner(db, repo_id)? {
        Some((owner_actor, owner_account))
            if owner_actor == actor && owner_account == account_id =>
        {
            Ok(())
        }
        _ => Err(Failure::Denied),
    }
}

/// 仓库关联来源撤回后停止新读与新执行。
fn require_repository_active(db: &Connection, repo_id: &str) -> PortResult<()> {
    let source_id: Option<String> = db
        .query_row(
            "SELECT source_id FROM files_repositories WHERE id=?1",
            [repo_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    if let Some(source_id) = source_id.filter(|id| !id.trim().is_empty()) {
        match fetch_source(db, &source_id)? {
            Some(source) if source.state == STATE_REVOKED => return Err(Failure::Revoked),
            Some(source) if source.state == STATE_UNAVAILABLE => {
                return Err(Failure::Unavailable("来源当前不可核实".into()))
            }
            _ => {}
        }
    }
    Ok(())
}

fn decode_result<T: serde::de::DeserializeOwned>(json: &str) -> PortResult<T> {
    if json.is_empty() {
        return Err(Failure::Unknown);
    }
    let parsed: std::result::Result<T, RefusalRecord> =
        serde_json::from_str(json).map_err(|_| Failure::Unavailable("登记结果无法解析".into()))?;
    parsed.map_err(|r| refusal_failure(&r))
}

fn encode_result<T: Serialize>(result: &PortResult<T>) -> String {
    serde_json::to_string(&result.as_ref().map_err(refusal_record)).unwrap_or_default()
}

fn frozen_value<T: Serialize>(value: &T) -> PortResult<Value> {
    serde_json::to_value(value).map_err(|_| Failure::Invalid("请求参数无法冻结".into()))
}

fn request_key_check(value: &str) -> PortResult<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return invalid("request key 为空");
    }
    Ok(trimmed.to_string())
}

// ---- 窄工具 ------------------------------------------------------------

/// 核验候选定位串：只接受相对片段，拒绝绝对路径、`..` 段、NUL 与
/// 控制字符。越界定位在调用外部端口之前即拒绝（外部读取增量为 0）。
fn valid_relative_candidate(candidate_id: &str) -> bool {
    if candidate_id.trim().is_empty() || candidate_id.contains('\0') {
        return false;
    }
    if candidate_id.starts_with('/') || candidate_id.starts_with('\\') {
        return false;
    }
    if candidate_id.as_bytes().get(1) == Some(&b':') {
        return false;
    }
    if candidate_id.chars().any(|c| c.is_control()) {
        return false;
    }
    !candidate_id
        .split(['/', '\\'])
        .any(|segment| segment == ".." || segment == "~")
}

/// 词法规范化绝对路径并检查包含关系：拒绝相对路径、`..` 段（逃逸）
/// 与父目录外的前缀。返回 Some(规范化路径) 表示在授权根内。
fn contained_absolute(root_path: &str, resolved_path: &str) -> Option<String> {
    fn normalize(path: &str) -> Option<String> {
        if !path.starts_with('/') || path.contains('\0') {
            return None;
        }
        let mut parts: Vec<&str> = Vec::new();
        for segment in path.split('/') {
            match segment {
                "" | "." => {}
                ".." => return None,
                other => parts.push(other),
            }
        }
        let mut out = String::from("/");
        out.push_str(&parts.join("/"));
        Some(out)
    }
    let root = normalize(root_path)?;
    let resolved = normalize(resolved_path)?;
    let inside = if root == "/" {
        true
    } else {
        resolved == root || resolved.starts_with(&format!("{root}/"))
    };
    if inside {
        Some(resolved)
    } else {
        None
    }
}

fn scope_verdict(port: &dyn ScopeAccessPort, query: &ScopeQuery) -> PortResult<()> {
    match port.check(query) {
        ScopeVerdict::Granted { .. } => Ok(()),
        ScopeVerdict::Denied | ScopeVerdict::Unknown => Err(Failure::Denied),
        ScopeVerdict::Expired => Err(Failure::Expired),
        ScopeVerdict::Revoked => Err(Failure::Revoked),
    }
}

fn location_scope_query(location: &WorkLocation, actor: &str) -> ScopeQuery {
    ScopeQuery {
        actor: actor.to_string(),
        scope_id: location.scope_id.clone(),
        host_id: location.host_id.clone(),
        root_id: location.root_id.clone(),
        directory_id: location.directory_id.clone(),
    }
}

fn emit_event(
    tx: &Connection,
    kind: &str,
    object_id: &str,
    revision: i64,
    mut payload: Value,
) -> PortResult<String> {
    let event_id = store::next_id(tx, "event").map_err(db_err)?;
    let at = store::rfc3339(store::now_epoch());
    payload["eventId"] = json!(event_id);
    if payload.get("at").is_none() {
        payload["at"] = json!(at);
    }
    tx.execute(
        "INSERT INTO files_events(event_id,kind,object_id,revision,payload)
         VALUES(?1,?2,?3,?4,?5)",
        params![event_id, kind, object_id, revision, payload.to_string()],
    )
    .map_err(db_err)?;
    Ok(event_id)
}

fn ensure_repository(
    tx: &Connection,
    id: &str,
    host_id: &str,
    root_id: &str,
    owner_actor: &str,
    owner_account: &str,
    source_id: &str,
) -> PortResult<Repository> {
    if let Some(repo) = fetch_repository(tx, id)? {
        require_repository_owner(tx, id, owner_actor, owner_account)?;
        if store::non_empty(source_id) {
            tx.execute(
                "INSERT OR IGNORE INTO files_repository_sources(repo_id, source_id) VALUES(?1, ?2)",
                params![id, source_id],
            )
            .map_err(db_err)?;
        }
        return Ok(repo);
    }
    tx.execute(
        "INSERT INTO files_repositories(id,host_id,root_id,revision,owner_actor,owner_account,source_id)
         VALUES(?1,?2,?3,1,?4,?5,?6)",
        params![id, host_id, root_id, owner_actor, owner_account, source_id],
    )
    .map_err(db_err)?;
    if store::non_empty(source_id) {
        tx.execute(
            "INSERT OR IGNORE INTO files_repository_sources(repo_id, source_id) VALUES(?1, ?2)",
            params![id, source_id],
        )
        .map_err(db_err)?;
    }
    Ok(Repository {
        id: id.to_string(),
        host_id: host_id.to_string(),
        root_id: root_id.to_string(),
        revision: 1,
    })
}

fn upsert_worktree_from_fact(
    tx: &Connection,
    repository_id: &str,
    fact: &WorktreeFact,
    now: &str,
) -> PortResult<Worktree> {
    if !store::non_empty(&fact.worktree_id)
        || !store::non_empty(&fact.directory_id)
        || !store::non_empty(&fact.registration_id)
        || !store::non_empty(&fact.content_id)
        || !store::non_empty(&fact.manager)
    {
        return invalid("工作树事实缺少必需字段");
    }
    let branch_id = match &fact.branch {
        Some(name) if store::non_empty(name) => {
            Some(ensure_branch(tx, repository_id, name, None)?.id)
        }
        _ => None,
    };
    let head_id = match &fact.head {
        Some(object_id) if store::non_empty(object_id) => {
            Some(ensure_commit(tx, repository_id, object_id)?.id)
        }
        _ => None,
    };
    let risks_json = serde_json::to_string(&fact.risks)
        .map_err(|_| Failure::Invalid("风险列表无法序列化".into()))?;
    let existing = fetch_worktree(tx, &fact.worktree_id)?;
    match existing {
        Some(row) => {
            let old = row.worktree;
            if old.repository_id != repository_id {
                return Err(Failure::Conflict("工作树已属于其他仓库".into()));
            }
            let changed = old.directory_id != fact.directory_id
                || old.registration_id != fact.registration_id
                || old.primary != fact.primary
                || old.manager != fact.manager
                || old.harness_id != fact.harness_id
                || old.creation_run_id != fact.creation_run_id
                || old.branch_id != branch_id
                || old.head_id != head_id
                || old.content_id != fact.content_id
                || old.risks != fact.risks;
            if !changed {
                return Ok(old);
            }
            let revision = old.revision + 1;
            tx.execute(
                "UPDATE files_worktrees SET directory_id=?1,registration_id=?2,revision=?3,
                    \"primary\"=?4,manager=?5,harness_id=?6,creation_run_id=?7,branch_id=?8,
                    head_id=?9,content_id=?10,risks=?11,checked_at=?12 WHERE id=?13",
                params![
                    fact.directory_id,
                    fact.registration_id,
                    revision,
                    fact.primary as i64,
                    fact.manager,
                    fact.harness_id,
                    fact.creation_run_id,
                    branch_id,
                    head_id,
                    fact.content_id,
                    risks_json,
                    now,
                    old.id
                ],
            )
            .map_err(db_err)?;
            Ok(Worktree {
                directory_id: fact.directory_id.clone(),
                registration_id: fact.registration_id.clone(),
                revision,
                primary: fact.primary,
                manager: fact.manager.clone(),
                harness_id: fact.harness_id.clone(),
                creation_run_id: fact.creation_run_id.clone(),
                branch_id,
                head_id,
                content_id: fact.content_id.clone(),
                risks: fact.risks.clone(),
                checked_at: now.to_string(),
                ..old
            })
        }
        None => {
            let worktree = Worktree {
                id: fact.worktree_id.clone(),
                repository_id: repository_id.to_string(),
                directory_id: fact.directory_id.clone(),
                registration_id: fact.registration_id.clone(),
                revision: 1,
                primary: fact.primary,
                manager: fact.manager.clone(),
                harness_id: fact.harness_id.clone(),
                creation_run_id: fact.creation_run_id.clone(),
                branch_id,
                head_id,
                content_id: fact.content_id.clone(),
                risks: fact.risks.clone(),
                checked_at: now.to_string(),
            };
            tx.execute(
                "INSERT INTO files_worktrees(id,repository_id,directory_id,registration_id,
                    revision,\"primary\",manager,harness_id,creation_run_id,branch_id,head_id,
                    content_id,risks,unknown,checked_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,'[]',?14)",
                params![
                    worktree.id,
                    worktree.repository_id,
                    worktree.directory_id,
                    worktree.registration_id,
                    worktree.revision,
                    worktree.primary as i64,
                    worktree.manager,
                    worktree.harness_id,
                    worktree.creation_run_id,
                    worktree.branch_id,
                    worktree.head_id,
                    worktree.content_id,
                    risks_json,
                    worktree.checked_at
                ],
            )
            .map_err(db_err)?;
            Ok(worktree)
        }
    }
}

fn ensure_commit(tx: &Connection, repository_id: &str, object_id: &str) -> PortResult<Commit> {
    if let Some(existing) = tx
        .query_row(
            "SELECT id,repository_id,object_id FROM files_commits
             WHERE repository_id=?1 AND object_id=?2",
            params![repository_id, object_id],
            |r| {
                Ok(Commit {
                    id: r.get(0)?,
                    repository_id: r.get(1)?,
                    object_id: r.get(2)?,
                })
            },
        )
        .optional()
        .map_err(db_err)?
    {
        return Ok(existing);
    }
    let id = store::next_id(tx, "commit").map_err(db_err)?;
    tx.execute(
        "INSERT INTO files_commits(id,repository_id,object_id) VALUES(?1,?2,?3)",
        params![id, repository_id, object_id],
    )
    .map_err(db_err)?;
    Ok(Commit {
        id,
        repository_id: repository_id.to_string(),
        object_id: object_id.to_string(),
    })
}

fn ensure_branch(
    tx: &Connection,
    repository_id: &str,
    name: &str,
    tip: Option<&str>,
) -> PortResult<Branch> {
    let tip_id = match tip {
        Some(object_id) => Some(ensure_commit(tx, repository_id, object_id)?.id),
        None => None,
    };
    if let Some(existing) = tx
        .query_row(
            "SELECT id,repository_id,name,tip_id,revision FROM files_branches
             WHERE repository_id=?1 AND name=?2",
            params![repository_id, name],
            |r| {
                Ok(Branch {
                    id: r.get(0)?,
                    repository_id: r.get(1)?,
                    name: r.get(2)?,
                    tip_id: r.get(3)?,
                    revision: r.get(4)?,
                })
            },
        )
        .optional()
        .map_err(db_err)?
    {
        if existing.tip_id == tip_id {
            return Ok(existing);
        }
        let revision = existing.revision + 1;
        tx.execute(
            "UPDATE files_branches SET tip_id=?1,revision=?2 WHERE id=?3",
            params![tip_id, revision, existing.id],
        )
        .map_err(db_err)?;
        return Ok(Branch {
            tip_id,
            revision,
            ..existing
        });
    }
    let id = store::next_id(tx, "branch").map_err(db_err)?;
    tx.execute(
        "INSERT INTO files_branches(id,repository_id,name,tip_id,revision) VALUES(?1,?2,?3,?4,1)",
        params![id, repository_id, name, tip_id],
    )
    .map_err(db_err)?;
    Ok(Branch {
        id,
        repository_id: repository_id.to_string(),
        name: name.to_string(),
        tip_id,
        revision: 1,
    })
}

// ---- 版本观测 --------------------------------------------------------

struct ObservationInput<'a> {
    version_id: Option<&'a str>,
    content_id: &'a str,
    kind: &'a str,
    content: Option<&'a str>,
    seq: i64,
    observed_at: &'a str,
    location_id: Option<&'a str>,
    repository_id: Option<&'a str>,
    commit_id: Option<&'a str>,
    relative_id: Option<&'a str>,
}

fn validate_observation(obs: &ObservationInput<'_>) -> PortResult<()> {
    if !store::non_empty(obs.content_id) {
        return invalid("contentId 为空");
    }
    if !matches!(obs.kind, KIND_TEXT | KIND_BINARY) {
        return invalid("kind 必须是 text 或 binary");
    }
    if !store::non_empty(obs.observed_at) {
        return invalid("observedAt 为空");
    }
    if obs.seq < 1 {
        return invalid("seq 必须为正整数");
    }
    if obs.kind == KIND_BINARY && obs.content.is_some() {
        return invalid("二进制不保留文本内容");
    }
    Ok(())
}

/// 应用一条不可变版本观测：同序号同内容为 Duplicate；同序号异内容
/// 隔离为 Conflict 不覆盖；下一序号 Updated 并前移指针；迟到旧序号
/// Historical 归原版登记不前移；序号有缺口 Resync 不应用。
fn apply_observation(
    tx: &Connection,
    material: &Material,
    obs: &ObservationInput<'_>,
) -> PortResult<(ObserveVerdict, MaterialVersion)> {
    validate_observation(obs)?;
    let current_seq = fetch_material_seq(tx, &material.id)?;
    let existing_at_seq: Option<(String, String)> = tx
        .query_row(
            "SELECT id,content_id FROM files_versions WHERE material_id=?1 AND seq=?2 LIMIT 1",
            params![material.id, obs.seq],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db_err)?;
    if let Some((version_id, content_id)) = existing_at_seq {
        let row = fetch_version_row(tx, &version_id)?
            .ok_or_else(|| Failure::Unavailable("版本记录缺失".into()))?;
        if content_id == obs.content_id {
            return Ok((ObserveVerdict::Duplicate, row.version));
        }
        return Err(Failure::Conflict(format!(
            "材料 {} 序号 {} 已有不同内容",
            material.id, obs.seq
        )));
    }
    if let Some(explicit) = obs.version_id {
        if !store::non_empty(explicit) {
            return invalid("versionId 为空");
        }
        if let Some(existing) = fetch_version_row(tx, explicit)? {
            if existing.version.material_id != material.id {
                return Err(Failure::Conflict(format!(
                    "versionId {explicit} 已属于其他材料"
                )));
            }
            return Ok((ObserveVerdict::Duplicate, existing.version));
        }
    }
    if obs.seq > current_seq + 1 {
        return Ok((
            ObserveVerdict::Resync,
            fetch_version(tx, material.version_id.as_deref().unwrap_or(""))?
                .unwrap_or_else(|| placeholder_version(material)),
        ));
    }
    let verdict = if obs.seq == current_seq + 1 {
        ObserveVerdict::Updated
    } else {
        ObserveVerdict::Historical
    };
    let version_id = match obs.version_id {
        Some(id) => id.to_string(),
        None => fresh_version_id(tx)?,
    };
    tx.execute(
        "INSERT INTO files_versions(id,material_id,seq,content_id,kind,content,location_id,
            repository_id,commit_id,relative_id,observed_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![
            version_id,
            material.id,
            obs.seq,
            obs.content_id,
            obs.kind,
            obs.content,
            obs.location_id,
            obs.repository_id,
            obs.commit_id,
            obs.relative_id,
            obs.observed_at
        ],
    )
    .map_err(db_err)?;
    let version = MaterialVersion {
        id: version_id,
        material_id: material.id.clone(),
        content_id: obs.content_id.to_string(),
        location_id: obs.location_id.map(str::to_string),
        repository_id: obs.repository_id.map(str::to_string),
        commit_id: obs.commit_id.map(str::to_string),
        relative_id: obs.relative_id.map(str::to_string),
        observed_at: obs.observed_at.to_string(),
    };
    if verdict == ObserveVerdict::Updated {
        let revision = material.revision + 1;
        tx.execute(
            "UPDATE files_materials SET version_id=?1,seq=?2,revision=?3 WHERE id=?4",
            params![version.id, obs.seq, revision, material.id],
        )
        .map_err(db_err)?;
        emit_event(
            tx,
            "MaterialVersionObserved",
            &material.id,
            revision,
            json!({
                "materialId": material.id,
                "versionId": version.id,
                "revision": revision,
                "at": store::rfc3339(store::now_epoch()),
            }),
        )?;
    } else {
        emit_event(
            tx,
            "MaterialVersionObserved",
            &material.id,
            material.revision,
            json!({
                "materialId": material.id,
                "versionId": version.id,
                "revision": material.revision,
                "at": store::rfc3339(store::now_epoch()),
            }),
        )?;
    }
    Ok((verdict, version))
}

fn placeholder_version(material: &Material) -> MaterialVersion {
    MaterialVersion {
        id: material.version_id.clone().unwrap_or_default(),
        material_id: material.id.clone(),
        content_id: String::new(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: None,
        observed_at: String::new(),
    }
}

// ---- 内容差异 --------------------------------------------------------

fn diff_counts(from: &str, to: &str) -> (usize, usize, bool) {
    if from == to {
        return (0, 0, true);
    }
    let a: Vec<char> = from.chars().collect();
    let b: Vec<char> = to.chars().collect();
    let lcs = if a.len().saturating_mul(b.len()) > 4_000_000 {
        let prefix = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
        let suffix = a
            .iter()
            .rev()
            .zip(b.iter().rev())
            .take_while(|(x, y)| x == y)
            .count()
            .min(a.len().saturating_sub(prefix))
            .min(b.len().saturating_sub(prefix));
        prefix + suffix
    } else {
        let mut prev = vec![0usize; b.len() + 1];
        let mut cur = vec![0usize; b.len() + 1];
        for ca in &a {
            for (j, cb) in b.iter().enumerate() {
                cur[j + 1] = if ca == cb {
                    prev[j] + 1
                } else {
                    prev[j + 1].max(cur[j])
                };
            }
            std::mem::swap(&mut prev, &mut cur);
        }
        prev[b.len()]
    };
    (b.len() - lcs, a.len() - lcs, false)
}

// ---- 领域门面 --------------------------------------------------------

/// 材料、工作位置与可选 Git 引用领域门面。持有只读的共享核心连接，
/// 写动作各自开一个 Immediate 事务（不嵌套、不持有第二个连接）。
pub struct MaterialsDomain<'a> {
    db: &'a Connection,
    actor: String,
    access: &'a dyn AccessPort,
}

impl<'a> MaterialsDomain<'a> {
    /// 缺省权限端口为 `DenyAllAccess`：未显式注入 AccessPort 时一切动作拒绝。
    pub fn new(db: &'a Connection) -> Self {
        Self {
            db,
            actor: "local".to_string(),
            access: &DENY_ALL_ACCESS,
        }
    }

    pub fn with_actor(db: &'a Connection, actor: impl Into<String>) -> Self {
        Self {
            db,
            actor: actor.into(),
            access: &DENY_ALL_ACCESS,
        }
    }

    /// 注入调用主体与权限端口；所有动作按合同权限先经 AccessPort 授权。
    pub fn with_access(
        db: &'a Connection,
        actor: impl Into<String>,
        access: &'a dyn AccessPort,
    ) -> Self {
        Self {
            db,
            actor: actor.into(),
            access,
        }
    }

    // ---- BrowseMaterials (read) --------------------------------------

    pub fn browse_materials(&self, req: &BrowseMaterials) -> PortResult<BrowseView> {
        let source_id = check_id(&req.source_id, "sourceId")?;
        if let Some(mid) = &req.material_id {
            check_id(mid, "materialId")?;
        }
        if let Some(ids) = &req.version_ids {
            if ids.is_empty() || ids.len() > 2 {
                return invalid("versionIds 只能指定 1 或 2 个版本");
            }
            for id in ids {
                check_id(id, "versionId")?;
            }
        }
        let account_id = authorize_access(
            self.access,
            &self.actor,
            "BrowseMaterials",
            "read",
            Some(&source_id),
            None,
            Some(&source_id),
            None,
            None,
        )?;
        let source = fetch_source(self.db, &source_id)?;
        let Some(source) = source else {
            return missing("来源不存在");
        };
        require_source_owner(self.db, &source.id, &self.actor, &account_id)?;
        let mut materials: Vec<Material> = Vec::new();
        if let Some(mid) = &req.material_id {
            let material = fetch_material(self.db, mid.trim())?;
            let Some(material) = material else {
                return missing("材料不存在");
            };
            if material.source_id != source.id {
                return missing("材料不属于该来源");
            }
            materials.push(material);
        } else {
            let mut stmt = self
                .db
                .prepare(
                    "SELECT id,source_id,object_id,revision,version_id FROM files_materials
                     WHERE source_id=?1 ORDER BY id",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map([&source.id], |r| {
                    Ok(Material {
                        id: r.get(0)?,
                        source_id: r.get(1)?,
                        object_id: r.get(2)?,
                        revision: r.get(3)?,
                        version_id: r.get(4)?,
                    })
                })
                .map_err(db_err)?;
            for row in rows {
                materials.push(row.map_err(db_err)?);
            }
        }
        // 若只给版本，跳过不含这些版本的材料。
        if let Some(ids) = &req.version_ids {
            if req.material_id.is_none() {
                let mut owners: Vec<String> = Vec::new();
                for id in ids {
                    if let Some(row) = fetch_version_row(self.db, id.trim())? {
                        let owner_material = fetch_material(self.db, &row.version.material_id)?;
                        let Some(owner_material) = owner_material else {
                            return Err(Failure::Denied);
                        };
                        if owner_material.source_id != source.id {
                            return Err(Failure::Denied);
                        }
                        if !owners.contains(&row.version.material_id) {
                            owners.push(row.version.material_id);
                        }
                    }
                }
                if owners.len() > 1 {
                    return invalid("指定版本属于多个材料，请先给 materialId");
                }
                materials.retain(|m| owners.contains(&m.id));
            }
        }
        let mut missing_versions: Vec<String> = Vec::new();
        if let Some(ids) = &req.version_ids {
            for id in ids {
                let id = id.trim();
                match fetch_version_row(self.db, id)? {
                    None => {
                        if !missing_versions.contains(&id.to_string()) {
                            missing_versions.push(id.to_string());
                        }
                    }
                    Some(row) => {
                        // B5：版本必须属于请求来源（且若指定 material 则属于该材料），
                        // 跨来源/错属在计算差异前即拒绝，不泄露其他来源内容。
                        let owner_material = fetch_material(self.db, &row.version.material_id)?;
                        let Some(owner_material) = owner_material else {
                            return Err(Failure::Denied);
                        };
                        if owner_material.source_id != source.id {
                            return Err(Failure::Denied);
                        }
                        if let Some(mid) = &req.material_id {
                            if row.version.material_id != mid.trim() {
                                return invalid("指定版本不属于该材料");
                            }
                        }
                        if row.content.is_none() {
                            if !missing_versions.contains(&id.to_string()) {
                                missing_versions.push(id.to_string());
                            }
                        }
                    }
                }
            }
        }
        let mut entries: Vec<BrowseEntry> = Vec::new();
        for material in materials {
            let mut stmt = self
                .db
                .prepare(
                    "SELECT id,material_id,content_id,location_id,repository_id,commit_id,
                            relative_id,observed_at
                     FROM files_versions WHERE material_id=?1 ORDER BY seq,id",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map([&material.id], |r| {
                    Ok(MaterialVersion {
                        id: r.get(0)?,
                        material_id: r.get(1)?,
                        content_id: r.get(2)?,
                        location_id: r.get(3)?,
                        repository_id: r.get(4)?,
                        commit_id: r.get(5)?,
                        relative_id: r.get(6)?,
                        observed_at: r.get(7)?,
                    })
                })
                .map_err(db_err)?;
            let mut versions: Vec<MaterialVersion> = Vec::new();
            for row in rows {
                versions.push(row.map_err(db_err)?);
            }
            if let Some(ids) = &req.version_ids {
                let wanted: Vec<String> = ids.iter().map(|s| s.trim().to_string()).collect();
                versions.retain(|v| wanted.contains(&v.id));
            }
            let retained = material
                .version_id
                .as_deref()
                .map(|vid| {
                    fetch_version_row(self.db, vid)
                        .ok()
                        .flatten()
                        .map(|row| row.content.is_some())
                        .unwrap_or(false)
                })
                .unwrap_or(false);
            entries.push(BrowseEntry {
                material,
                versions,
                retained,
            });
        }
        let diff = match &req.version_ids {
            Some(ids) if ids.len() == 2 => {
                let first = fetch_version_row(self.db, ids[0].trim())?;
                let second = fetch_version_row(self.db, ids[1].trim())?;
                match (first, second) {
                    (Some(a), Some(b))
                        if a.version.material_id == b.version.material_id
                            && a.content.is_some() == b.content.is_some()
                            && a.content.is_some() =>
                    {
                        let (added, removed, equal) = diff_counts(
                            a.content.as_deref().unwrap_or(""),
                            b.content.as_deref().unwrap_or(""),
                        );
                        Some(ContentDiff {
                            from_version_id: a.version.id,
                            to_version_id: b.version.id,
                            added,
                            removed,
                            equal,
                        })
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        Ok(BrowseView {
            source,
            materials: entries,
            diff,
            missing: missing_versions,
        })
    }

    // ---- RegisterMaterial (write) ------------------------------------

    pub fn register_material(
        &self,
        req: &RegisterMaterial,
        selections: &dyn SelectionPort,
    ) -> PortResult<RegisterOutcome> {
        let request_id = check_id(&req.request_id, "requestId")?;
        let selection_id = check_id(&req.selection_id, "selectionId")?;
        if let Some(sid) = &req.source_id {
            check_id(sid, "sourceId")?;
        }
        if let Some(rev) = req.expected_revision {
            check_revision(rev, "expectedRevision")?;
        }
        let frozen = frozen_value(req)?;
        let account_id = authorize_access(
            self.access,
            &self.actor,
            "RegisterMaterial",
            "write",
            req.source_id.as_deref().map(str::trim),
            None,
            Some(&selection_id),
            None,
            None,
        )?;
        if let Some(actor) = peek_request_actor(self.db, &request_id)? {
            if actor != self.actor {
                return conflict(format!("requestId {request_id} 属于其他主体"));
            }
        }
        let tx = begin(self.db)?;
        if let Some(json) = load_request(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "RegisterMaterial",
            &frozen,
        )? {
            let mut out: RegisterOutcome = decode_result(&json)?;
            require_source_owner(&tx, &out.source.id, &self.actor, &account_id)?;
            if let Some(source) = fetch_source(&tx, &out.source.id)? {
                if source.state == STATE_REVOKED {
                    return Err(Failure::Revoked);
                }
            }
            out.replayed = true;
            out.changed = false;
            return Ok(out);
        }
        let snapshot = selections
            .resolve(&self.actor, &selection_id)
            .ok_or_else(|| Failure::Missing("selectionId 未登记快照".to_string()))?;
        for (value, field) in [
            (snapshot.origin_id.as_str(), "originId"),
            (snapshot.account_id.as_str(), "accountId"),
            (snapshot.root_id.as_str(), "rootId"),
            (snapshot.object_id.as_str(), "objectId"),
            (snapshot.content_id.as_str(), "contentId"),
            (snapshot.kind.as_str(), "kind"),
            (snapshot.observed_at.as_str(), "observedAt"),
        ] {
            if !store::non_empty(value) {
                return invalid(format!("快照 {field} 为空"));
            }
        }
        if let Some(host) = &snapshot.host_id {
            if !store::non_empty(host) {
                return invalid("快照 hostId 为空");
            }
        }
        if snapshot.seq < 1 {
            return invalid("快照 seq 必须为正整数");
        }
        let obs_kind = snapshot.kind.as_str();
        if !matches!(obs_kind, KIND_TEXT | KIND_BINARY) {
            return invalid("快照 kind 必须是 text 或 binary");
        }
        if obs_kind == KIND_BINARY && snapshot.content.is_some() {
            return invalid("二进制快照不保留文本内容");
        }
        // 来源：复用给定来源或按 origin/account/root/host 复用本主体已有来源；
        // 仍不存在则新建。新建不授予任何目录访问权限。
        let source = match &req.source_id {
            Some(raw) => {
                let sid = raw.trim();
                let source =
                    fetch_source(&tx, sid)?.ok_or_else(|| Failure::Missing("来源不存在".into()))?;
                require_source_owner(&tx, &source.id, &self.actor, &account_id)?;
                if source.state == STATE_REVOKED {
                    return Err(Failure::Revoked);
                }
                let expected = req
                    .expected_revision
                    .ok_or_else(|| Failure::Missing("复用来源需给 expectedRevision".into()))?;
                if expected != source.revision {
                    return stale("来源修订已变化");
                }
                if source.origin_id != snapshot.origin_id
                    || source.account_id != snapshot.account_id
                    || source.root_id != snapshot.root_id
                {
                    return invalid("快照范围与给定来源不符");
                }
                if let (Some(a), Some(b)) = (&source.host_id, &snapshot.host_id) {
                    if a != b {
                        return invalid("快照主机与给定来源不符");
                    }
                }
                if source.host_id.is_some() && snapshot.host_id.is_none() {
                    return invalid("快照缺少来源主机");
                }
                source
            }
            None => {
                let host_param = snapshot.host_id.clone();
                let existing: Option<Source> = tx
                    .query_row(
                        "SELECT id,revision,origin_id,account_id,root_id,host_id,state,checked_at
                         FROM files_sources
                         WHERE origin_id=?1 AND account_id=?2 AND root_id=?3 AND host_id IS ?4
                           AND owner_actor=?5 AND owner_account=?6 AND state != 'revoked'
                         LIMIT 1",
                        params![
                            snapshot.origin_id,
                            snapshot.account_id,
                            snapshot.root_id,
                            host_param,
                            self.actor,
                            account_id
                        ],
                        |r| {
                            Ok(Source {
                                id: r.get(0)?,
                                revision: r.get(1)?,
                                origin_id: r.get(2)?,
                                account_id: r.get(3)?,
                                root_id: r.get(4)?,
                                host_id: r.get(5)?,
                                state: r.get(6)?,
                                checked_at: r.get(7)?,
                            })
                        },
                    )
                    .optional()
                    .map_err(db_err)?;
                if let Some(source) = existing {
                    if source.state == STATE_REVOKED {
                        return Err(Failure::Revoked);
                    }
                    if let Some(expected) = req.expected_revision {
                        if expected != source.revision {
                            return stale("来源修订已变化");
                        }
                    }
                    source
                } else {
                    if let Some(expected) = req.expected_revision {
                        if expected != 0 {
                            return stale("新来源 expectedRevision 应为空或 0");
                        }
                    }
                    let id = store::next_id(&tx, "source").map_err(db_err)?;
                    let now = store::rfc3339(store::now_epoch());
                    tx.execute(
                        "INSERT INTO files_sources(id,revision,origin_id,account_id,root_id,
                            host_id,state,checked_at,owner_actor,owner_account)
                         VALUES(?1,1,?2,?3,?4,?5,?6,?7,?8,?9)",
                        params![
                            id,
                            snapshot.origin_id,
                            snapshot.account_id,
                            snapshot.root_id,
                            snapshot.host_id,
                            STATE_AVAILABLE,
                            now,
                            self.actor,
                            account_id
                        ],
                    )
                    .map_err(db_err)?;
                    emit_event(
                        &tx,
                        "SourceChanged",
                        &id,
                        1,
                        json!({
                            "sourceId": id,
                            "revision": 1,
                            "state": STATE_AVAILABLE,
                            "at": now,
                        }),
                    )?;
                    Source {
                        id,
                        revision: 1,
                        origin_id: snapshot.origin_id.clone(),
                        account_id: snapshot.account_id.clone(),
                        root_id: snapshot.root_id.clone(),
                        host_id: snapshot.host_id.clone(),
                        state: STATE_AVAILABLE.to_string(),
                        checked_at: now,
                    }
                }
            }
        };
        let obs = ObservationInput {
            version_id: None,
            content_id: &snapshot.content_id,
            kind: &snapshot.kind,
            content: snapshot.content.as_deref(),
            seq: snapshot.seq,
            observed_at: &snapshot.observed_at,
            location_id: None,
            repository_id: None,
            commit_id: None,
            relative_id: None,
        };
        validate_observation(&obs)?;
        let (material, version, changed) =
            match fetch_material_by_object(&tx, &source.id, &snapshot.object_id)? {
                Some(existing) => {
                    let (verdict, version) = apply_observation(&tx, &existing, &obs)?;
                    if verdict == ObserveVerdict::Resync {
                        return stale("版本序号有缺口，需重新同步");
                    }
                    let material = fetch_material(&tx, &existing.id)?
                        .ok_or_else(|| Failure::Unavailable("材料记录缺失".into()))?;
                    (material, version, verdict != ObserveVerdict::Duplicate)
                }
                None => {
                    let material_id = store::next_id(&tx, "material").map_err(db_err)?;
                    let version_id = fresh_version_id(&tx)?;
                    tx.execute(
                        "INSERT INTO files_materials(id,source_id,object_id,revision,version_id,seq)
                         VALUES(?1,?2,?3,1,?4,?5)",
                        params![
                            material_id,
                            source.id,
                            snapshot.object_id,
                            version_id,
                            snapshot.seq
                        ],
                    )
                    .map_err(db_err)?;
                    tx.execute(
                        "INSERT INTO files_versions(id,material_id,seq,content_id,kind,content,
                            location_id,repository_id,commit_id,relative_id,observed_at)
                         VALUES(?1,?2,?3,?4,?5,?6,NULL,NULL,NULL,NULL,?7)",
                        params![
                            version_id,
                            material_id,
                            snapshot.seq,
                            snapshot.content_id,
                            snapshot.kind,
                            snapshot.content,
                            snapshot.observed_at
                        ],
                    )
                    .map_err(db_err)?;
                    emit_event(
                        &tx,
                        "MaterialVersionObserved",
                        &material_id,
                        1,
                        json!({
                            "materialId": material_id,
                            "versionId": version_id,
                            "revision": 1,
                            "at": store::rfc3339(store::now_epoch()),
                        }),
                    )?;
                    let material = Material {
                        id: material_id,
                        source_id: source.id.clone(),
                        object_id: snapshot.object_id.clone(),
                        revision: 1,
                        version_id: Some(version_id.clone()),
                    };
                    let version = MaterialVersion {
                        id: version_id,
                        material_id: material.id.clone(),
                        content_id: snapshot.content_id.clone(),
                        location_id: None,
                        repository_id: None,
                        commit_id: None,
                        relative_id: None,
                        observed_at: snapshot.observed_at.clone(),
                    };
                    (material, version, true)
                }
            };
        let outcome = RegisterOutcome {
            source,
            material,
            version,
            replayed: false,
            changed,
        };
        tx.execute(
            "INSERT INTO files_requests(request_id,actor,account_id,action,frozen,result)
             VALUES(?1,?2,?3,'RegisterMaterial',?4,?5)",
            params![
                request_id,
                self.actor,
                account_id,
                frozen.to_string(),
                encode_result(&Ok(outcome.clone()))
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(outcome)
    }

    // ---- SelectReference (write) -------------------------------------

    pub fn select_reference(&self, req: &SelectReference) -> PortResult<ReferenceView> {
        let request_id = check_id(&req.request_id, "requestId")?;
        let material_id = check_id(&req.material_id, "materialId")?;
        let version_id = check_id(&req.version_id, "versionId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        if req.start.is_some() != req.end.is_some() {
            return invalid("start 与 end 必须同有同无");
        }
        let frozen = frozen_value(req)?;
        let account_id = authorize_access(
            self.access,
            &self.actor,
            "SelectReference",
            "write",
            None,
            None,
            Some(&material_id),
            None,
            None,
        )?;
        if let Some(actor) = peek_request_actor(self.db, &request_id)? {
            if actor != self.actor {
                return conflict(format!("requestId {request_id} 属于其他主体"));
            }
        }
        let tx = begin(self.db)?;
        request_identity_check(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "SelectReference",
            &frozen,
        )?;
        let material = fetch_material(&tx, &material_id)?
            .ok_or_else(|| Failure::Missing("材料不存在".into()))?;
        require_source_owner(&tx, &material.source_id, &self.actor, &account_id)?;
        let source = fetch_source(&tx, &material.source_id)?
            .ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        if source.state == STATE_REVOKED {
            return Err(Failure::Revoked);
        }
        if let Some(json) = load_request(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "SelectReference",
            &frozen,
        )? {
            let view: ReferenceView = decode_result(&json)?;
            return Ok(view);
        }
        if material.revision != req.expected_revision {
            return stale("材料修订已变化");
        }
        if source.state == STATE_UNAVAILABLE {
            return Err(Failure::Unavailable("来源当前不可核实".into()));
        }
        if material.version_id.as_deref() != Some(version_id.as_str()) {
            return stale("指定版本不是材料当前版本，需重定位");
        }
        let row = fetch_version_row(&tx, &version_id)?
            .ok_or_else(|| Failure::Missing("版本不存在".into()))?;
        if row.version.material_id != material.id {
            return Err(Failure::Missing("版本不属于该材料".into()));
        }
        let (start, end, direction) = match (req.start, req.end) {
            (None, None) => {
                if row.kind == KIND_BINARY {
                    (None, None, DIRECTION_FORWARD.to_string())
                } else {
                    let content = row
                        .content
                        .as_deref()
                        .ok_or_else(|| Failure::Missing("内容未留存，无法确定整件范围".into()))?;
                    if store::utf16_len(content) == 0 {
                        return Err(Failure::Range("空内容不能作为非空选段".into()));
                    }
                    (None, None, DIRECTION_FORWARD.to_string())
                }
            }
            (Some(a), Some(b)) => {
                if row.kind == KIND_BINARY {
                    return Err(Failure::Range("二进制不接受文本偏移".into()));
                }
                let content = row
                    .content
                    .as_deref()
                    .ok_or_else(|| Failure::Missing("内容未留存".into()))?;
                if !store::valid_offset(content, a) || !store::valid_offset(content, b) {
                    return Err(Failure::Range("偏移越界或切开代理对".into()));
                }
                if a == b {
                    return Err(Failure::Range("空选区".into()));
                }
                if a < b {
                    (Some(a), Some(b), DIRECTION_FORWARD.to_string())
                } else {
                    (Some(b), Some(a), DIRECTION_BACKWARD.to_string())
                }
            }
            _ => unreachable!(),
        };
        let ref_id = store::next_id(&tx, "reference").map_err(db_err)?;
        tx.execute(
            "INSERT INTO files_references(id,source_id,material_id,version_id,start,end,
                direction,revision,state)
             VALUES(?1,?2,?3,?4,?5,?6,?7,1,?8)",
            params![
                ref_id,
                material.source_id,
                material.id,
                version_id,
                start,
                end,
                direction,
                STATE_SELECTED
            ],
        )
        .map_err(db_err)?;
        emit_event(
            &tx,
            "ReferenceChanged",
            &ref_id,
            1,
            json!({
                "referenceId": ref_id,
                "revision": 1,
                "state": STATE_SELECTED,
                "at": store::rfc3339(store::now_epoch()),
            }),
        )?;
        let view = ReferenceView {
            reference: Reference {
                id: ref_id,
                source_id: material.source_id,
                material_id: material.id,
                version_id,
                start,
                end,
                revision: 1,
                state: STATE_SELECTED.to_string(),
            },
            direction,
        };
        tx.execute(
            "INSERT INTO files_requests(request_id,actor,account_id,action,frozen,result)
             VALUES(?1,?2,?3,'SelectReference',?4,?5)",
            params![
                request_id,
                self.actor,
                account_id,
                frozen.to_string(),
                encode_result(&Ok(view.clone()))
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(view)
    }

    // ---- RemoveReference (write) -------------------------------------

    pub fn remove_reference(&self, req: &RemoveReference) -> PortResult<ReferenceView> {
        let request_id = check_id(&req.request_id, "requestId")?;
        let reference_id = check_id(&req.reference_id, "referenceId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        let frozen = frozen_value(req)?;
        let account_id = authorize_access(
            self.access,
            &self.actor,
            "RemoveReference",
            "write",
            None,
            None,
            Some(&reference_id),
            None,
            None,
        )?;
        if let Some(actor) = peek_request_actor(self.db, &request_id)? {
            if actor != self.actor {
                return conflict(format!("requestId {request_id} 属于其他主体"));
            }
        }
        let tx = begin(self.db)?;
        request_identity_check(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "RemoveReference",
            &frozen,
        )?;
        let (reference, direction) = fetch_reference(&tx, &reference_id)?
            .ok_or_else(|| Failure::Missing("引用不存在".into()))?;
        require_source_owner(&tx, &reference.source_id, &self.actor, &account_id)?;
        let source = fetch_source(&tx, &reference.source_id)?
            .ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        if source.state == STATE_REVOKED {
            return Err(Failure::Revoked);
        }
        if let Some(json) = load_request(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "RemoveReference",
            &frozen,
        )? {
            return decode_result(&json);
        }
        if reference.revision != req.expected_revision {
            return stale("引用修订已变化");
        }
        if reference.state != STATE_SELECTED {
            return stale("引用已移除");
        }
        let revision = reference.revision + 1;
        tx.execute(
            "UPDATE files_references SET state=?1,revision=?2 WHERE id=?3",
            params![STATE_REMOVED, revision, reference.id],
        )
        .map_err(db_err)?;
        emit_event(
            &tx,
            "ReferenceChanged",
            &reference.id,
            revision,
            json!({
                "referenceId": reference.id,
                "revision": revision,
                "state": STATE_REMOVED,
                "at": store::rfc3339(store::now_epoch()),
            }),
        )?;
        let view = ReferenceView {
            reference: Reference {
                revision,
                state: STATE_REMOVED.to_string(),
                ..reference
            },
            direction,
        };
        tx.execute(
            "INSERT INTO files_requests(request_id,actor,account_id,action,frozen,result)
             VALUES(?1,?2,?3,'RemoveReference',?4,?5)",
            params![
                request_id,
                self.actor,
                account_id,
                frozen.to_string(),
                encode_result(&Ok(view.clone()))
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(view)
    }

    // ---- PreviewReference (read) -------------------------------------

    pub fn preview_reference(&self, req: &PreviewReference) -> PortResult<PreviewOutcome> {
        let reference_id = check_id(&req.reference_id, "referenceId")?;
        if let Some(dest) = &req.destination_id {
            check_id(dest, "destinationId")?;
        }
        let account_id = authorize_access(
            self.access,
            &self.actor,
            "PreviewReference",
            "read",
            None,
            None,
            Some(&reference_id),
            req.destination_id.as_deref(),
            None,
        )?;
        let Some((reference, direction)) = fetch_reference(self.db, &reference_id)? else {
            return Ok(PreviewOutcome::Missing("引用不存在".into()));
        };
        let Some(source) = fetch_source(self.db, &reference.source_id)? else {
            return Ok(PreviewOutcome::Missing("来源不存在".into()));
        };
        require_source_owner(self.db, &source.id, &self.actor, &account_id)?;
        if source.state == STATE_REVOKED {
            return Ok(PreviewOutcome::Revoked(
                "来源已撤回，仅保留出处与撤回原因".into(),
            ));
        }
        let Some(material) = fetch_material(self.db, &reference.material_id)? else {
            return Ok(PreviewOutcome::Missing("材料不存在".into()));
        };
        if reference.state != STATE_SELECTED {
            return Ok(PreviewOutcome::Missing("引用已移除".into()));
        }
        let Some(row) = fetch_version_row(self.db, &reference.version_id)? else {
            return Ok(PreviewOutcome::Missing("版本不存在".into()));
        };
        if material.version_id.as_deref() != Some(reference.version_id.as_str()) {
            return Ok(PreviewOutcome::Stale(StaleNotice {
                reference,
                current_version_id: material.version_id,
                relocate: false,
                reason: "材料已换版，请重新定位".into(),
            }));
        }
        let view = ReferenceView {
            reference: reference.clone(),
            direction,
        };
        let (text, start, end, withheld) = match row.kind.as_str() {
            KIND_BINARY => (None, None, None, vec!["binary".to_string()]),
            _ => {
                let Some(content) = row.content.as_deref() else {
                    return Ok(PreviewOutcome::Missing("内容未留存".into()));
                };
                let (text, full_len) = match (reference.start, reference.end) {
                    (Some(a), Some(b)) => match store::slice_utf16(content, a, b) {
                        Some(text) => (text, store::utf16_len(content)),
                        None => return Ok(PreviewOutcome::Missing("片段范围无效".into())),
                    },
                    _ => (content.to_string(), store::utf16_len(content)),
                };
                let mut withheld = Vec::new();
                if reference.start.is_some() && text.encode_utf16().count() < full_len {
                    withheld.push("outside_selection".to_string());
                }
                (Some(text), reference.start, reference.end, withheld)
            }
        };
        Ok(PreviewOutcome::Excerpt(Excerpt {
            reference: view,
            destination_id: req.destination_id.clone(),
            version_id: reference.version_id,
            content_id: row.version.content_id,
            text,
            start,
            end,
            withheld,
        }))
    }

    // ---- RevokeSource (write) ----------------------------------------

    pub fn revoke_source(&self, req: &RevokeSource) -> PortResult<RevokeOutcome> {
        let request_id = check_id(&req.request_id, "requestId")?;
        let source_id = check_id(&req.source_id, "sourceId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        let frozen = frozen_value(req)?;
        let account_id = authorize_access(
            self.access,
            &self.actor,
            "RevokeSource",
            "write",
            Some(&source_id),
            None,
            Some(&source_id),
            None,
            None,
        )?;
        if let Some(actor) = peek_request_actor(self.db, &request_id)? {
            if actor != self.actor {
                return conflict(format!("requestId {request_id} 属于其他主体"));
            }
        }
        let tx = begin(self.db)?;
        request_identity_check(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "RevokeSource",
            &frozen,
        )?;
        let source =
            fetch_source(&tx, &source_id)?.ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        require_source_owner(&tx, &source.id, &self.actor, &account_id)?;
        if let Some(json) = load_request(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "RevokeSource",
            &frozen,
        )? {
            return decode_result(&json);
        }
        if source.state == STATE_REVOKED {
            return Err(Failure::Revoked);
        }
        if source.revision != req.expected_revision {
            return stale("来源修订已变化");
        }
        let mut stmt = tx
            .prepare("SELECT id FROM files_references WHERE source_id=?1 AND state=?2 ORDER BY id")
            .map_err(db_err)?;
        let affected: Vec<String> = stmt
            .query_map(params![source.id, STATE_SELECTED], |r| r.get(0))
            .map_err(db_err)?
            .collect::<std::result::Result<_, _>>()
            .map_err(db_err)?;
        drop(stmt);
        let cleared_versions = tx
            .execute(
                "UPDATE files_versions SET content=NULL
                 WHERE content IS NOT NULL AND material_id IN
                   (SELECT id FROM files_materials WHERE source_id=?1)",
                [&source.id],
            )
            .map_err(db_err)?;
        // B2：清除该来源的 F3 派生台账结果（正文、位置、Git 路径等），
        // 撤权后不可从旧缓存恢复；清理失败保持事务回滚并隔离待处理说明。
        let cleared_lookups = tx
            .execute(
                "UPDATE files_lookups SET result=NULL
                 WHERE (source_id=?1 OR source_id='') AND result IS NOT NULL",
                [&source.id],
            )
            .map_err(db_err)?;
        let mut stmt = tx
            .prepare(
                "SELECT request_key FROM files_lookups
                 WHERE (source_id=?1 OR source_id='') AND result IS NOT NULL ORDER BY request_key",
            )
            .map_err(db_err)?;
        let pending_cleanup: Vec<String> = stmt
            .query_map([&source.id], |r| r.get(0))
            .map_err(db_err)?
            .collect::<std::result::Result<_, _>>()
            .map_err(db_err)?;
        drop(stmt);
        let mut stmt = tx
            .prepare(
                "SELECT d.id,d.destination_id FROM files_disclosures d
                 JOIN files_references r ON d.reference_id=r.id
                 WHERE r.source_id=?1 AND d.state IN ('delivered','unknown')
                 ORDER BY d.id",
            )
            .map_err(db_err)?;
        let retained: Vec<String> = stmt
            .query_map([&source.id], |r| {
                Ok(format!(
                    "{}:{}",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?
                ))
            })
            .map_err(db_err)?
            .collect::<std::result::Result<_, _>>()
            .map_err(db_err)?;
        drop(stmt);
        let revision = source.revision + 1;
        let now = store::rfc3339(store::now_epoch());
        tx.execute(
            "UPDATE files_sources SET state=?1,revision=?2,checked_at=?3 WHERE id=?4",
            params![STATE_REVOKED, revision, now, source.id],
        )
        .map_err(db_err)?;
        emit_event(
            &tx,
            "SourceChanged",
            &source.id,
            revision,
            json!({
                "sourceId": source.id,
                "revision": revision,
                "state": STATE_REVOKED,
                "at": now,
            }),
        )?;
        let outcome = RevokeOutcome {
            source: Source {
                revision,
                state: STATE_REVOKED.to_string(),
                checked_at: now,
                ..source
            },
            affected_references: affected,
            cache_cleared: cleared_versions + cleared_lookups,
            retained,
            pending_cleanup,
        };
        tx.execute(
            "INSERT INTO files_requests(request_id,actor,account_id,action,frozen,result)
             VALUES(?1,?2,?3,'RevokeSource',?4,?5)",
            params![
                request_id,
                self.actor,
                account_id,
                frozen.to_string(),
                encode_result(&Ok(outcome.clone()))
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(outcome)
    }

    // ---- 可信来源状态观测 --------------------------------------------

    pub fn observe_source_state(
        &self,
        source_id: &str,
        expected_revision: i64,
        state: &str,
    ) -> PortResult<Source> {
        let source_id = check_id(source_id, "sourceId")?;
        check_revision(expected_revision, "expectedRevision")?;
        if !matches!(state, STATE_AVAILABLE | STATE_UNAVAILABLE) {
            return invalid("来源可信观测只接受 available 或 unavailable");
        }
        let account_id = authorize_access(
            self.access,
            &self.actor,
            "ObserveSourceState",
            "write",
            Some(&source_id),
            None,
            Some(&source_id),
            None,
            None,
        )?;
        let tx = begin(self.db)?;
        let source =
            fetch_source(&tx, &source_id)?.ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        require_source_owner(&tx, &source.id, &self.actor, &account_id)?;
        if source.state == STATE_REVOKED {
            return Err(Failure::Revoked);
        }
        if source.revision != expected_revision {
            return stale("来源修订已变化");
        }
        if source.state == state {
            return Ok(source);
        }
        let revision = source.revision + 1;
        let now = store::rfc3339(store::now_epoch());
        tx.execute(
            "UPDATE files_sources SET state=?1,revision=?2,checked_at=?3 WHERE id=?4",
            params![state, revision, now, source.id],
        )
        .map_err(db_err)?;
        if state == STATE_UNAVAILABLE {
            // 暂时不可核实时不保留来源派生 F3 结果，恢复 available 后旧键也不回放旧正文/位置。
            tx.execute(
                "UPDATE files_lookups SET result=NULL
                 WHERE (source_id=?1 OR source_id='') AND result IS NOT NULL",
                [&source.id],
            )
            .map_err(db_err)?;
        }
        emit_event(
            &tx,
            "SourceChanged",
            &source.id,
            revision,
            json!({
                "sourceId": source.id,
                "revision": revision,
                "state": state,
                "at": now,
            }),
        )?;
        tx.commit().map_err(db_err)?;
        Ok(Source {
            revision,
            state: state.to_string(),
            checked_at: now,
            ..source
        })
    }

    // ---- 材料不可变版本观测 ------------------------------------------

    pub fn observe_material_version(
        &self,
        material_id: &str,
        observation: &VersionObservation,
    ) -> PortResult<ObserveVerdict> {
        let material_id = check_id(material_id, "materialId")?;
        let account_id = authorize_access(
            self.access,
            &self.actor,
            "ObserveMaterialVersion",
            "write",
            None,
            None,
            Some(&material_id),
            None,
            None,
        )?;
        let tx = begin(self.db)?;
        let material = fetch_material(&tx, &material_id)?
            .ok_or_else(|| Failure::Missing("材料不存在".into()))?;
        require_source_owner(&tx, &material.source_id, &self.actor, &account_id)?;
        let source = fetch_source(&tx, &material.source_id)?
            .ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        if source.state == STATE_REVOKED {
            return Err(Failure::Revoked);
        }
        let obs = ObservationInput {
            version_id: if observation.version_id.trim().is_empty() {
                None
            } else {
                Some(observation.version_id.as_str())
            },
            content_id: &observation.content_id,
            kind: &observation.kind,
            content: observation.content.as_deref(),
            seq: observation.seq,
            observed_at: &observation.observed_at,
            location_id: observation.location_id.as_deref(),
            repository_id: observation.repository_id.as_deref(),
            commit_id: observation.commit_id.as_deref(),
            relative_id: observation.relative_id.as_deref(),
        };
        let (verdict, _) = apply_observation(&tx, &material, &obs)?;
        tx.commit().map_err(db_err)?;
        Ok(verdict)
    }

    // ---- 事件读取 ----------------------------------------------------

    /// 受信内部事件读取缝（供同核心投影管线在已鉴权后读取）。外部/门面调用
    /// 使用 [`Self::events_authorized`] 先过 AccessPort 的 read 门控。
    pub fn events(&self) -> PortResult<Vec<StoredEvent>> {
        events(self.db)
    }

    /// 经 AccessPort 授权 `read` 后读取材料事件；无权或跨账户主体拒绝。
    pub fn events_authorized(&self) -> PortResult<Vec<StoredEvent>> {
        authorize_access(
            self.access,
            &self.actor,
            "ReadMaterialEvents",
            "read",
            None,
            None,
            None,
            None,
            None,
        )?;
        events(self.db)
    }
}

pub fn init(db: &Connection) -> anyhow::Result<()> {
    store::apply(db)
}

pub fn events(db: &Connection) -> PortResult<Vec<StoredEvent>> {
    let mut stmt = db
        .prepare(
            "SELECT seq,event_id,kind,object_id,revision,payload FROM files_events ORDER BY seq",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(db_err)?;
    let mut out = Vec::new();
    for row in rows {
        let (seq, event_id, kind, object_id, revision, payload) = row.map_err(db_err)?;
        let payload: Value = serde_json::from_str(&payload)
            .map_err(|_| Failure::Unavailable("事件负载无法解析".into()))?;
        out.push(StoredEvent {
            seq,
            event_id,
            kind,
            object_id,
            revision,
            payload,
        });
    }
    Ok(out)
}

impl<'a> MaterialsDomain<'a> {
    // ---- F3 外部读取去重台账 -----------------------------------------

    fn lookup_identity_check(
        &self,
        key: &str,
        account_id: &str,
        action: &str,
        frozen: &Value,
    ) -> PortResult<()> {
        let key = request_key_check(key)?;
        let row: Option<(String, String, String, String)> = self
            .db
            .query_row(
                "SELECT actor,account_id,action,frozen FROM files_lookups WHERE request_key=?1",
                [&key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(db_err)?;
        if let Some((stored_actor, stored_account, stored_action, stored_frozen)) = row {
            if stored_actor != self.actor || stored_account != account_id {
                return conflict(format!("request key {key} 属于其他主体"));
            }
            if stored_action != action || stored_frozen != frozen.to_string() {
                return conflict(format!("request key {key} 已用于不同输入"));
            }
        }
        Ok(())
    }

    fn lookup_existing(
        &self,
        key: &str,
        account_id: &str,
        action: &str,
        frozen: &Value,
    ) -> PortResult<Option<String>> {
        let key = request_key_check(key)?;
        let row: Option<(String, String, String, String, Option<String>, i64)> = self
            .db
            .query_row(
                "SELECT actor,account_id,action,frozen,result,external
                 FROM files_lookups WHERE request_key=?1",
                [&key],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()
            .map_err(db_err)?;
        match row {
            None => Ok(None),
            Some((
                stored_actor,
                stored_account,
                stored_action,
                stored_frozen,
                result,
                external,
            )) => {
                if stored_actor != self.actor || stored_account != account_id {
                    return conflict(format!("request key {key} 属于其他主体"));
                }
                if stored_action != action || stored_frozen != frozen.to_string() {
                    return conflict(format!("request key {key} 已用于不同输入"));
                }
                match result {
                    Some(json) => Ok(Some(json)),
                    // 已登记并标记外调但未回写（崩溃/中断）→ Unknown，不自动重发。
                    None if external != 0 => Err(Failure::Unknown),
                    // 未外调（external=0）可重查，由 lookup_begin_external 原子认领。
                    None => Ok(None),
                }
            }
        }
    }

    fn lookup_begin_external(
        &self,
        key: &str,
        account_id: &str,
        action: &str,
        frozen: &Value,
        source_id: &str,
    ) -> PortResult<()> {
        let key = key.trim();
        let tx = begin(self.db)?;
        let existing: Option<(String, String, String, String, Option<String>, i64)> = tx
            .query_row(
                "SELECT actor,account_id,action,frozen,result,external
                 FROM files_lookups WHERE request_key=?1",
                [key],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()
            .map_err(db_err)?;
        match existing {
            Some((a, acc, act, fro, None, 0))
                if a == self.actor
                    && acc == account_id
                    && act == action
                    && fro == frozen.to_string() =>
            {
                let changed = tx
                    .execute(
                        "UPDATE files_lookups SET external=1,source_id=?1
                         WHERE request_key=?2 AND result IS NULL AND external=0",
                        params![source_id, key],
                    )
                    .map_err(db_err)?;
                if changed != 1 {
                    return conflict(format!("request key {key} 状态已变化"));
                }
            }
            Some(_) => return conflict(format!("request key {key} 已登记")),
            None => {
                tx.execute(
                    "INSERT INTO files_lookups(request_key,actor,account_id,action,frozen,
                        result,external,source_id)
                     VALUES(?1,?2,?3,?4,?5,NULL,1,?6)",
                    params![
                        key,
                        self.actor,
                        account_id,
                        action,
                        frozen.to_string(),
                        source_id
                    ],
                )
                .map_err(db_err)?;
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    fn lookup_finish<T: Serialize>(
        &self,
        key: &str,
        account_id: &str,
        result: &PortResult<T>,
    ) -> PortResult<()> {
        let key = key.trim();
        let tx = begin(self.db)?;
        Self::lookup_finish_tx(&tx, &self.actor, account_id, key, result)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    fn lookup_finish_tx<T: Serialize>(
        tx: &Connection,
        actor: &str,
        account_id: &str,
        key: &str,
        result: &PortResult<T>,
    ) -> PortResult<()> {
        tx.execute(
            "UPDATE files_lookups SET result=?1
             WHERE request_key=?2 AND actor=?3 AND account_id=?4",
            params![encode_result(result), key, actor, account_id],
        )
        .map_err(db_err)?;
        Ok(())
    }

    /// 外调返回后写回台账前，重新核对主体权限/账户、来源所有者与状态
    /// （revoked/unavailable）及范围；失效即丢弃结果且不复活已清台账。
    #[allow(clippy::too_many_arguments)]
    fn finish_lookup_checked<T: Serialize>(
        &self,
        key: &str,
        account_id: &str,
        action: &str,
        permission: &str,
        source_id: &str,
        scope_id: Option<&str>,
        object_id: Option<&str>,
        scope: Option<(&dyn ScopeAccessPort, &ScopeQuery)>,
        result: &PortResult<T>,
    ) -> PortResult<()> {
        let current_account = authorize_access(
            self.access,
            &self.actor,
            action,
            permission,
            Some(source_id),
            scope_id,
            object_id,
            None,
            None,
        )?;
        if current_account != account_id {
            return Err(Failure::Denied);
        }
        require_source_owner(self.db, source_id, &self.actor, account_id)?;
        let source = fetch_source(self.db, source_id)?
            .ok_or_else(|| Failure::Unavailable("来源当前不可核实".into()))?;
        match source.state.as_str() {
            STATE_REVOKED => return Err(Failure::Revoked),
            STATE_UNAVAILABLE => return Err(Failure::Unavailable("来源当前不可核实".into())),
            _ => {}
        }
        if let Some((port, query)) = scope {
            scope_verdict(port, query)?;
        }
        self.lookup_finish(key, account_id, result)
    }

    // ---- InspectLocation (external_read) -----------------------------

    pub fn inspect_location(
        &self,
        request_key: &str,
        req: &InspectLocation,
        scope: &dyn ScopeAccessPort,
        source_port: Option<&dyn SourceReadPort>,
        project_port: Option<&dyn ProjectFactPort>,
    ) -> PortResult<LocationOutcome> {
        let key = request_key_check(request_key)?;
        let frozen = frozen_value(req)?;
        check_revision(req.source_revision, "sourceRevision")?;
        let source_id = check_id(&req.source_id, "sourceId")?;
        let candidate_id = check_id(&req.candidate_id, "candidateId")?;
        let scope_id = check_id(&req.scope_id, "scopeId")?;
        if let Some(pid) = &req.project_id {
            check_id(pid, "projectId")?;
        }
        if let Some(hid) = &req.harness_id {
            check_id(hid, "harnessId")?;
        }
        if !valid_relative_candidate(&candidate_id) {
            return Err(Failure::Denied);
        }
        let account_id = authorize_access(
            self.access,
            &self.actor,
            "InspectLocation",
            "external_read",
            Some(&source_id),
            Some(&scope_id),
            Some(&candidate_id),
            None,
            None,
        )?;
        if let Some(actor) = peek_lookup_actor(self.db, &key)? {
            if actor != self.actor {
                return conflict(format!("request key {key} 属于其他主体"));
            }
        }
        self.lookup_identity_check(&key, &account_id, "InspectLocation", &frozen)?;
        let source = fetch_source(self.db, &source_id)?
            .ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        require_source_owner(self.db, &source.id, &self.actor, &account_id)?;
        match source.state.as_str() {
            STATE_REVOKED => return Err(Failure::Revoked),
            STATE_UNAVAILABLE => return Err(Failure::Unavailable("来源当前不可核实".into())),
            _ => {}
        }
        if source.revision != req.source_revision {
            return stale("来源修订已变化");
        }
        let host_id = source
            .host_id
            .clone()
            .unwrap_or_else(|| "local".to_string());
        let (project_id, project_revision) = match &req.project_id {
            Some(pid) => {
                let port =
                    project_port.ok_or_else(|| Failure::Unavailable("缺少项目事实端口".into()))?;
                match port.check_source(&self.actor, pid, &source.id) {
                    ProjectVerdict::Linked { revision } => {
                        check_revision(revision, "projectRevision")?;
                        (Some(pid.clone()), Some(revision))
                    }
                    ProjectVerdict::NotLinked => {
                        return Err(Failure::Range("项目与该来源无关联".into()))
                    }
                    ProjectVerdict::Unknown => return Err(Failure::Denied),
                    ProjectVerdict::Unavailable => {
                        return Err(Failure::Unavailable("项目事实不可核实".into()))
                    }
                }
            }
            None => (None, None),
        };
        let pre_query = ScopeQuery {
            actor: self.actor.clone(),
            scope_id: scope_id.clone(),
            host_id: host_id.clone(),
            root_id: source.root_id.clone(),
            directory_id: candidate_id.clone(),
        };
        scope_verdict(scope, &pre_query)?;
        // B1：先完成主体/权限/来源状态/范围复核，再查 F3 台账；失效权限
        // 不能从旧缓存拿回位置事实。
        if let Some(json) = self.lookup_existing(&key, &account_id, "InspectLocation", &frozen)? {
            return decode_result::<LocationOutcome>(&json);
        }
        let port =
            source_port.ok_or_else(|| Failure::Unsupported("文件来源读取端口未提供".into()))?;
        // 通过全部本地核对后才登记 F3 操作标识并标记外读（单事务 external=1）。
        self.lookup_begin_external(&key, &account_id, "InspectLocation", &frozen, &source.id)?;
        let reply = port.inspect(&InspectRequest {
            actor: self.actor.clone(),
            host_id: host_id.clone(),
            root_id: source.root_id.clone(),
            candidate_id: candidate_id.clone(),
            scope_id: scope_id.clone(),
        });
        let guard_scope = pre_query.clone();
        match reply {
            Err(e) => {
                let outcome: PortResult<LocationOutcome> = Err(e);
                self.finish_lookup_checked(
                    &key,
                    &account_id,
                    "InspectLocation",
                    "external_read",
                    &source.id,
                    Some(&scope_id),
                    Some(&candidate_id),
                    Some((scope, &guard_scope)),
                    &outcome,
                )?;
                outcome
            }
            Ok(InspectReply::Unavailable) => {
                let outcome: PortResult<LocationOutcome> = Ok(LocationOutcome::Unavailable(
                    "位置当前不可核实，可稍后手动重查".into(),
                ));
                self.finish_lookup_checked(
                    &key,
                    &account_id,
                    "InspectLocation",
                    "external_read",
                    &source.id,
                    Some(&scope_id),
                    Some(&candidate_id),
                    Some((scope, &guard_scope)),
                    &outcome,
                )?;
                outcome
            }
            Ok(InspectReply::Candidates(candidates)) => {
                let outcome: PortResult<LocationOutcome> = Ok(LocationOutcome::Clarify(candidates));
                self.finish_lookup_checked(
                    &key,
                    &account_id,
                    "InspectLocation",
                    "external_read",
                    &source.id,
                    Some(&scope_id),
                    Some(&candidate_id),
                    Some((scope, &guard_scope)),
                    &outcome,
                )?;
                outcome
            }
            Ok(InspectReply::Resolved(fact)) => {
                let result = self.persist_location(
                    &key,
                    &account_id,
                    &source,
                    req,
                    fact,
                    scope,
                    &host_id,
                    &scope_id,
                    project_id,
                    project_revision,
                );
                if let Err(e) = result {
                    let outcome: PortResult<LocationOutcome> = Err(e);
                    self.finish_lookup_checked(
                        &key,
                        &account_id,
                        "InspectLocation",
                        "external_read",
                        &source.id,
                        Some(&scope_id),
                        Some(&candidate_id),
                        Some((scope, &guard_scope)),
                        &outcome,
                    )?;
                    outcome
                } else {
                    result
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn persist_location(
        &self,
        key: &str,
        account_id: &str,
        source: &Source,
        req: &InspectLocation,
        fact: DirFact,
        scope: &dyn ScopeAccessPort,
        host_id: &str,
        scope_id: &str,
        project_id: Option<String>,
        project_revision: Option<i64>,
    ) -> PortResult<LocationOutcome> {
        // R1/R4：外调返回后先复核主体权限/账户、来源所有者与当前状态/修订、范围。
        let current_account = authorize_access(
            self.access,
            &self.actor,
            "InspectLocation",
            "external_read",
            Some(&source.id),
            Some(scope_id),
            Some(req.candidate_id.trim()),
            None,
            None,
        )?;
        if current_account != account_id {
            return Err(Failure::Denied);
        }
        require_source_owner(self.db, &source.id, &self.actor, account_id)?;
        let fresh = fetch_source(self.db, &source.id)?
            .ok_or_else(|| Failure::Unavailable("来源当前不可核实".into()))?;
        match fresh.state.as_str() {
            STATE_REVOKED => return Err(Failure::Revoked),
            STATE_UNAVAILABLE => return Err(Failure::Unavailable("来源当前不可核实".into())),
            _ => {}
        }
        if fresh.revision != req.source_revision {
            return stale("来源修订已变化");
        }
        if fact.host_id != host_id || fact.root_id != source.root_id {
            return stale("位置主机或选定根与来源不符");
        }
        if !store::non_empty(&fact.directory_id) {
            return invalid("directoryId 为空");
        }
        if fact.link_escaped {
            return Err(Failure::Denied);
        }
        if contained_absolute(&fact.root_path, &fact.resolved_path).is_none() {
            return Err(Failure::Denied);
        }
        let post_query = ScopeQuery {
            actor: self.actor.clone(),
            scope_id: scope_id.to_string(),
            host_id: host_id.to_string(),
            root_id: source.root_id.clone(),
            directory_id: fact.directory_id.clone(),
        };
        scope_verdict(scope, &post_query)?;
        let now = store::rfc3339(store::now_epoch());
        let tx = begin(self.db)?;
        let (repository_id, worktree_id, worktree_revision) =
            match (&fact.repository_id, &fact.worktree_id, &fact.worktree_fact) {
                (None, None, None) => (None, None, None),
                (None, _, _) => return Err(Failure::Unavailable("缺少仓库绑定".into())),
                (Some(repo_id), maybe_wt_id, maybe_wt_fact) => {
                    let repo = ensure_repository(
                        &tx,
                        repo_id,
                        host_id,
                        &source.root_id,
                        &self.actor,
                        account_id,
                        &source.id,
                    )?;
                    if repo.host_id != host_id || repo.root_id != source.root_id {
                        return stale("仓库主机或根与位置不符");
                    }
                    match maybe_wt_fact {
                        Some(wt_fact) => {
                            let wt = upsert_worktree_from_fact(&tx, &repo.id, wt_fact, &now)?;
                            if wt.directory_id != fact.directory_id {
                                return stale("工作树与目录绑定不符");
                            }
                            (Some(repo.id), Some(wt.id), Some(wt.revision))
                        }
                        None => match maybe_wt_id {
                            Some(wt_id) => {
                                let wt = fetch_worktree(&tx, wt_id)?.ok_or_else(|| {
                                    Failure::Unavailable("工作树尚未核对登记".into())
                                })?;
                                if wt.worktree.repository_id != repo.id
                                    || wt.worktree.directory_id != fact.directory_id
                                {
                                    return stale("工作树与目录绑定不符");
                                }
                                (
                                    Some(repo.id),
                                    Some(wt.worktree.id),
                                    Some(wt.worktree.revision),
                                )
                            }
                            None => (Some(repo.id), None, None),
                        },
                    }
                }
            };
        if let Some(repo_id) = &repository_id {
            require_repository_active(&tx, repo_id)?;
        }
        let existing_id: Option<String> = tx
            .query_row(
                "SELECT id FROM files_locations WHERE source_id=?1 AND directory_id=?2",
                params![source.id, fact.directory_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        let existing = match existing_id {
            Some(id) => fetch_location(&tx, &id)?,
            None => None,
        };
        let changed = existing.as_ref().is_some_and(|old| {
            old.source_revision != req.source_revision
                || old.host_id != host_id
                || old.root_id != source.root_id
                || old.scope_id != scope_id
                || old.project_id != project_id
                || old.project_revision != project_revision
                || old.repository_id != repository_id
                || old.worktree_id != worktree_id
                || old.worktree_revision != worktree_revision
        });
        let location = match existing {
            Some(old) if !changed => old,
            Some(old) => {
                let revision = old.revision + 1;
                tx.execute(
                    "UPDATE files_locations SET revision=?1,source_revision=?2,host_id=?3,
                        root_id=?4,scope_id=?5,project_id=?6,project_revision=?7,
                        repository_id=?8,worktree_id=?9,worktree_revision=?10,
                        state=?11,checked_at=?12
                     WHERE id=?13",
                    params![
                        revision,
                        req.source_revision,
                        host_id,
                        source.root_id,
                        scope_id,
                        project_id,
                        project_revision,
                        repository_id,
                        worktree_id,
                        worktree_revision,
                        STATE_VERIFIED,
                        now,
                        old.id
                    ],
                )
                .map_err(db_err)?;
                emit_event(
                    &tx,
                    "LocationChanged",
                    &old.id,
                    revision,
                    json!({
                        "locationId": old.id,
                        "revision": revision,
                        "state": STATE_VERIFIED,
                        "at": now,
                    }),
                )?;
                WorkLocation {
                    id: old.id,
                    revision,
                    source_id: source.id.clone(),
                    source_revision: req.source_revision,
                    host_id: host_id.to_string(),
                    root_id: source.root_id.clone(),
                    directory_id: fact.directory_id.clone(),
                    scope_id: scope_id.to_string(),
                    project_id,
                    project_revision,
                    repository_id,
                    worktree_id,
                    worktree_revision,
                    checked_at: now,
                }
            }
            None => {
                let id = store::next_id(&tx, "location").map_err(db_err)?;
                let location = WorkLocation {
                    id,
                    revision: 1,
                    source_id: source.id.clone(),
                    source_revision: req.source_revision,
                    host_id: host_id.to_string(),
                    root_id: source.root_id.clone(),
                    directory_id: fact.directory_id.clone(),
                    scope_id: scope_id.to_string(),
                    project_id,
                    project_revision,
                    repository_id,
                    worktree_id,
                    worktree_revision,
                    checked_at: now.clone(),
                };
                tx.execute(
                    "INSERT INTO files_locations(id,revision,source_id,source_revision,host_id,
                        root_id,directory_id,scope_id,project_id,project_revision,repository_id,
                        worktree_id,worktree_revision,state,checked_at)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
                    params![
                        location.id,
                        location.revision,
                        location.source_id,
                        location.source_revision,
                        location.host_id,
                        location.root_id,
                        location.directory_id,
                        location.scope_id,
                        location.project_id,
                        location.project_revision,
                        location.repository_id,
                        location.worktree_id,
                        location.worktree_revision,
                        STATE_VERIFIED,
                        location.checked_at
                    ],
                )
                .map_err(db_err)?;
                emit_event(
                    &tx,
                    "LocationChanged",
                    &location.id,
                    1,
                    json!({
                        "locationId": location.id,
                        "revision": 1,
                        "state": STATE_VERIFIED,
                        "at": location.checked_at,
                    }),
                )?;
                location
            }
        };
        let outcome = LocationOutcome::Verified(location);
        Self::lookup_finish_tx(&tx, &self.actor, account_id, key, &Ok(outcome.clone()))?;
        tx.commit().map_err(db_err)?;
        Ok(outcome)
    }

    // ---- ReadMaterial (external_read) --------------------------------

    pub fn read_material(
        &self,
        request_key: &str,
        req: &ReadMaterial,
        scope: &dyn ScopeAccessPort,
        source_port: Option<&dyn SourceReadPort>,
    ) -> PortResult<ReadOutcome> {
        let key = request_key_check(request_key)?;
        let frozen = frozen_value(req)?;
        let location_id = check_id(&req.location_id, "locationId")?;
        let reference_id = check_id(&req.reference_id, "referenceId")?;
        check_revision(req.location_revision, "locationRevision")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        // R6：身份/权限/主体/账户授权先于任何对象/引用读取与 actor 探测，
        // 无权时存在与不存在的引用均返回同一 Denied。
        let account_id = authorize_access(
            self.access,
            &self.actor,
            "ReadMaterial",
            "external_read",
            None,
            None,
            Some(&reference_id),
            None,
            None,
        )?;
        if let Some(actor) = peek_lookup_actor(self.db, &key)? {
            if actor != self.actor {
                return conflict(format!("request key {key} 属于其他主体"));
            }
        }
        let (reference, direction) = fetch_reference(self.db, &reference_id)?
            .ok_or_else(|| Failure::Missing("引用不存在".into()))?;
        self.lookup_identity_check(&key, &account_id, "ReadMaterial", &frozen)?;
        require_source_owner(self.db, &reference.source_id, &self.actor, &account_id)?;
        let source = fetch_source(self.db, &reference.source_id)?
            .ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        match source.state.as_str() {
            STATE_REVOKED => return Ok(ReadOutcome::Revoked("来源已撤回，停止新读取".into())),
            STATE_UNAVAILABLE => return Err(Failure::Unavailable("来源当前不可核实".into())),
            _ => {}
        }
        if reference.revision != req.expected_revision {
            return stale("引用修订已变化");
        }
        if reference.state != STATE_SELECTED {
            return Ok(ReadOutcome::Missing("引用已移除".into()));
        }
        let location = fetch_location(self.db, &location_id)?
            .ok_or_else(|| Failure::Missing("位置不存在".into()))?;
        if location.revision != req.location_revision {
            return stale("位置修订已变化");
        }
        if location.source_id != reference.source_id {
            return Err(Failure::Denied);
        }
        let location_state: Option<String> = self
            .db
            .query_row(
                "SELECT state FROM files_locations WHERE id=?1",
                [&location.id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if location_state.as_deref() != Some(STATE_VERIFIED) {
            return Err(Failure::Unavailable("位置未核实".into()));
        }
        scope_verdict(scope, &location_scope_query(&location, &self.actor))?;
        let material = fetch_material(self.db, &reference.material_id)?
            .ok_or_else(|| Failure::Missing("材料不存在".into()))?;
        if material.version_id.as_deref() != Some(reference.version_id.as_str()) {
            return Ok(ReadOutcome::Stale(StaleNotice {
                reference: reference.clone(),
                current_version_id: material.version_id.clone(),
                relocate: false,
                reason: "材料已换版，请重新定位".into(),
            }));
        }
        let version_row = fetch_version_row(self.db, &reference.version_id)?
            .ok_or_else(|| Failure::Missing("版本不存在".into()))?;
        if version_row.kind == KIND_BINARY {
            return Err(Failure::Range("二进制内容不能按文本读取".into()));
        }
        let relative_id = version_row
            .version
            .relative_id
            .clone()
            .unwrap_or_else(|| material.object_id.clone());
        if !store::non_empty(&relative_id) {
            return Err(Failure::Missing("版本缺少来源相对定位".into()));
        }
        // B1：以上主体/权限/来源状态/范围/引用/版本复核先于 F3 台账查重。
        if let Some(json) = self.lookup_existing(&key, &account_id, "ReadMaterial", &frozen)? {
            return decode_result::<ReadOutcome>(&json);
        }
        let port =
            source_port.ok_or_else(|| Failure::Unsupported("文件来源读取端口未提供".into()))?;
        self.lookup_begin_external(
            &key,
            &account_id,
            "ReadMaterial",
            &frozen,
            &reference.source_id,
        )?;
        let reply = port.read(&ReadRequest {
            actor: self.actor.clone(),
            host_id: location.host_id.clone(),
            root_id: location.root_id.clone(),
            directory_id: location.directory_id.clone(),
            relative_id,
            content_id: version_row.version.content_id.clone(),
            start: reference.start,
            end: reference.end,
        });
        let outcome = match reply {
            Err(e) => Err(e),
            Ok(reply) => {
                self.finish_read(&reference, &direction, &location, reply, scope, &account_id)
            }
        };
        // 在途撤权可返回业务结果 Revoked，但不得把结果写回已清台账。
        if matches!(outcome, Ok(ReadOutcome::Revoked(_))) {
            return outcome;
        }
        let guard_query = location_scope_query(&location, &self.actor);
        self.finish_lookup_checked(
            &key,
            &account_id,
            "ReadMaterial",
            "external_read",
            &reference.source_id,
            Some(&location.scope_id),
            Some(&reference.id),
            Some((scope, &guard_query)),
            &outcome,
        )?;
        outcome
    }

    fn finish_read(
        &self,
        reference: &Reference,
        direction: &str,
        location: &WorkLocation,
        reply: ReadReply,
        scope: &dyn ScopeAccessPort,
        account_id: &str,
    ) -> PortResult<ReadOutcome> {
        let source = fetch_source(self.db, &reference.source_id)?;
        match source {
            Some(s) if s.state == STATE_REVOKED => {
                return Ok(ReadOutcome::Revoked(
                    "来源在读取期间撤回，丢弃在途内容".into(),
                ))
            }
            Some(s) if s.state == STATE_UNAVAILABLE => {
                return Err(Failure::Unavailable(
                    "来源在读取期间不可核实，丢弃在途内容".into(),
                ))
            }
            Some(_) => {}
            None => return Err(Failure::Unavailable("来源当前不可核实".into())),
        }
        let location_now = fetch_location(self.db, &location.id)?;
        if location_now.as_ref().map(|l| l.revision) != Some(location.revision) {
            return Ok(ReadOutcome::Stale(StaleNotice {
                reference: reference.clone(),
                current_version_id: current_version_id(self.db, &reference.material_id),
                relocate: false,
                reason: "位置在读取期间已变化".into(),
            }));
        }
        let reference_now = fetch_reference(self.db, &reference.id)?;
        let unchanged = matches!(
            reference_now,
            Some((ref r, _)) if r.state == STATE_SELECTED && r.revision == reference.revision
        );
        if !unchanged {
            return Ok(ReadOutcome::Stale(StaleNotice {
                reference: reference.clone(),
                current_version_id: current_version_id(self.db, &reference.material_id),
                relocate: false,
                reason: "引用在读取期间已变化，需重新定位".into(),
            }));
        }
        let material_now = fetch_material(self.db, &reference.material_id)?;
        if material_now.as_ref().and_then(|m| m.version_id.as_deref())
            != Some(reference.version_id.as_str())
        {
            return Ok(ReadOutcome::Stale(StaleNotice {
                reference: reference.clone(),
                current_version_id: material_now.and_then(|m| m.version_id),
                relocate: false,
                reason: "材料在读取期间换版，旧偏移不应用于新正文".into(),
            }));
        }
        let current_account = authorize_access(
            self.access,
            &self.actor,
            "ReadMaterial",
            "external_read",
            Some(&reference.source_id),
            Some(&location.scope_id),
            Some(&reference.id),
            None,
            None,
        )?;
        if current_account != account_id {
            return Err(Failure::Denied);
        }
        require_source_owner(self.db, &reference.source_id, &self.actor, account_id)?;
        scope_verdict(scope, &location_scope_query(location, &self.actor))?;
        let row = fetch_version_row(self.db, &reference.version_id)?
            .ok_or_else(|| Failure::Missing("版本不存在".into()))?;
        if reply.content_id != row.version.content_id {
            return Ok(ReadOutcome::Stale(StaleNotice {
                reference: reference.clone(),
                current_version_id: Some(row.version.id.clone()),
                relocate: false,
                reason: "外部内容版本已变化".into(),
            }));
        }
        if let (Some(a), Some(b)) = (reference.start, reference.end) {
            if store::utf16_len(&reply.text) != (b - a) as usize {
                return Err(Failure::Unavailable("读取片段范围与请求不符".into()));
            }
        }
        if let Some(content) = row.content.as_deref() {
            let expected = match (reference.start, reference.end) {
                (Some(a), Some(b)) => store::slice_utf16(content, a, b),
                _ => Some(content.to_string()),
            };
            if expected.as_deref() != Some(reply.text.as_str()) {
                return Err(Failure::Unavailable("读取内容与已登记版本不一致".into()));
            }
        }
        Ok(ReadOutcome::Content(ReadContent {
            reference: ReferenceView {
                reference: reference.clone(),
                direction: direction.to_string(),
            },
            version: row.version.clone(),
            text: reply.text,
            start: reference.start,
            end: reference.end,
            content_id: row.version.content_id,
        }))
    }

    // ---- DiscloseReference (disclose) --------------------------------

    pub fn disclose_reference(
        &self,
        req: &DiscloseReference,
        port: &dyn DisclosePort,
    ) -> PortResult<DiscloseOutcome> {
        let request_id = check_id(&req.request_id, "requestId")?;
        let reference_id = check_id(&req.reference_id, "referenceId")?;
        let destination_id = check_id(&req.destination_id, "destinationId")?;
        let purpose_id = check_id(&req.purpose_id, "purposeId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        if let Some(run_id) = &req.run_id {
            check_id(run_id, "runId")?;
        }
        let frozen = frozen_value(req)?;
        let account_id = authorize_access(
            self.access,
            &self.actor,
            "DiscloseReference",
            "disclose",
            None,
            None,
            Some(&reference_id),
            Some(&destination_id),
            Some(&purpose_id),
        )?;
        if let Some(actor) = peek_request_actor(self.db, &request_id)? {
            if actor != self.actor {
                return conflict(format!("requestId {request_id} 属于其他主体"));
            }
        }
        let tx = begin(self.db)?;
        request_identity_check(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "DiscloseReference",
            &frozen,
        )?;
        let (reference, _direction) = fetch_reference(&tx, &reference_id)?
            .ok_or_else(|| Failure::Missing("引用不存在".into()))?;
        require_source_owner(&tx, &reference.source_id, &self.actor, &account_id)?;
        let source = fetch_source(&tx, &reference.source_id)?
            .ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        if source.state == STATE_REVOKED {
            return Err(Failure::Revoked);
        }
        if let Some(json) = load_request(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "DiscloseReference",
            &frozen,
        )? {
            let outcome: DiscloseOutcome = decode_result(&json)?;
            return Ok(outcome);
        }
        if reference.revision != req.expected_revision {
            return stale("引用修订已变化");
        }
        if reference.state != STATE_SELECTED {
            return Err(Failure::Missing("引用已移除".into()));
        }
        if source.state == STATE_UNAVAILABLE {
            return Err(Failure::Unavailable("来源当前不可核实".into()));
        }
        let material = fetch_material(&tx, &reference.material_id)?
            .ok_or_else(|| Failure::Missing("材料不存在".into()))?;
        if material.version_id.as_deref() != Some(reference.version_id.as_str()) {
            return stale("材料已换版，请重新定位后再披露");
        }
        let row = fetch_version_row(&tx, &reference.version_id)?
            .ok_or_else(|| Failure::Missing("版本不存在".into()))?;
        let content = row
            .content
            .as_deref()
            .ok_or_else(|| Failure::Missing("内容未留存".into()))?;
        if row.kind != KIND_TEXT {
            return Err(Failure::Range("二进制内容不能按文本披露".into()));
        }
        let text = match (reference.start, reference.end) {
            (Some(a), Some(b)) => store::slice_utf16(content, a, b)
                .ok_or_else(|| Failure::Range("片段范围无效".into()))?,
            _ => content.to_string(),
        };
        let request = DiscloseRequest {
            actor: self.actor.clone(),
            reference_id: reference.id.clone(),
            destination_id: destination_id.clone(),
            purpose_id: purpose_id.clone(),
            run_id: req.run_id.clone(),
            version_id: reference.version_id.clone(),
            content_id: row.version.content_id.clone(),
            text,
        };
        match port.authorize(&request) {
            DiscloseVerdict::Approved => {}
            DiscloseVerdict::Denied => return Err(Failure::Denied),
            DiscloseVerdict::Expired => return Err(Failure::Expired),
            DiscloseVerdict::PurposeChanged => {
                return Err(Failure::Range("目的已改变，需重新批准".into()))
            }
        }
        // 持久登记尝试与请求号（result 空串 = 在途）后才交付一次。
        let disclosure_id = store::next_id(&tx, "disclosure").map_err(db_err)?;
        let now = store::rfc3339(store::now_epoch());
        tx.execute(
            "INSERT INTO files_disclosures(id,reference_id,reference_revision,destination_id,
                purpose_id,run_id,state,receipt,at)
             VALUES(?1,?2,?3,?4,?5,?6,'pending',NULL,?7)",
            params![
                disclosure_id,
                reference.id,
                reference.revision,
                destination_id,
                purpose_id,
                req.run_id,
                now
            ],
        )
        .map_err(db_err)?;
        tx.execute(
            "INSERT INTO files_requests(request_id,actor,account_id,action,frozen,result)
             VALUES(?1,?2,?3,'DiscloseReference',?4,'')",
            params![request_id, self.actor, account_id, frozen.to_string()],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;

        let result: PortResult<DiscloseOutcome> = match port.deliver(&request) {
            Ok(DiscloseReply::Delivered { receipt }) => {
                let outcome = DiscloseOutcome {
                    disclosure_id: disclosure_id.clone(),
                    reference_id: reference.id.clone(),
                    destination_id: destination_id.clone(),
                    run_id: request.run_id.clone(),
                    receipt: receipt.clone(),
                };
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_disclosures SET state='delivered',receipt=?1 WHERE id=?2",
                    params![receipt, disclosure_id],
                )
                .map_err(db_err)?;
                tx.execute(
                    "UPDATE files_requests SET result=?1
                     WHERE request_id=?2 AND actor=?3 AND account_id=?4",
                    params![
                        encode_result(&Ok(outcome.clone())),
                        request_id,
                        self.actor,
                        account_id
                    ],
                )
                .map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                Ok(outcome)
            }
            Ok(DiscloseReply::Revoked) => {
                let outcome: PortResult<DiscloseOutcome> = Err(Failure::Revoked);
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_disclosures SET state='revoked' WHERE id=?1",
                    [&disclosure_id],
                )
                .map_err(db_err)?;
                tx.execute(
                    "UPDATE files_requests SET result=?1
                     WHERE request_id=?2 AND actor=?3 AND account_id=?4",
                    params![encode_result(&outcome), request_id, self.actor, account_id],
                )
                .map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                outcome
            }
            Ok(DiscloseReply::Unknown) => {
                let outcome: PortResult<DiscloseOutcome> = Err(Failure::Unknown);
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_disclosures SET state='unknown' WHERE id=?1",
                    [&disclosure_id],
                )
                .map_err(db_err)?;
                tx.execute(
                    "UPDATE files_requests SET result=?1
                     WHERE request_id=?2 AND actor=?3 AND account_id=?4",
                    params![encode_result(&outcome), request_id, self.actor, account_id],
                )
                .map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                outcome
            }
            Err(e) => {
                let outcome: PortResult<DiscloseOutcome> = Err(e);
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_disclosures SET state='failed' WHERE id=?1",
                    [&disclosure_id],
                )
                .map_err(db_err)?;
                tx.execute(
                    "UPDATE files_requests SET result=?1
                     WHERE request_id=?2 AND actor=?3 AND account_id=?4",
                    params![encode_result(&outcome), request_id, self.actor, account_id],
                )
                .map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                outcome
            }
        };
        result
    }

    // ---- ReadGit (read) ----------------------------------------------

    pub fn read_git(&self, req: &ReadGit) -> PortResult<GitView> {
        let repository_id = check_id(&req.repository_id, "repositoryId")?;
        if let Some(wid) = &req.worktree_id {
            check_id(wid, "worktreeId")?;
        }
        let account_id = authorize_access(
            self.access,
            &self.actor,
            "ReadGit",
            "read",
            None,
            None,
            Some(&repository_id),
            None,
            None,
        )?;
        let repository = fetch_repository(self.db, &repository_id)?
            .ok_or_else(|| Failure::Missing("仓库不存在".into()))?;
        require_repository_owner(self.db, &repository.id, &self.actor, &account_id)?;
        require_repository_active(self.db, &repository.id)?;
        let mut stmt = self
            .db
            .prepare("SELECT id FROM files_worktrees WHERE repository_id=?1 ORDER BY id")
            .map_err(db_err)?;
        let ids: Vec<String> = stmt
            .query_map([&repository.id], |r| r.get(0))
            .map_err(db_err)?
            .collect::<std::result::Result<_, _>>()
            .map_err(db_err)?;
        let mut worktrees = Vec::new();
        let mut unknown = Vec::new();
        for id in ids {
            if let Some(wid) = &req.worktree_id {
                if id != wid.trim() {
                    continue;
                }
            }
            if let Some(row) = fetch_worktree(self.db, &id)? {
                if row.worktree.repository_id != repository.id {
                    continue;
                }
                for item in &row.unknown {
                    if !unknown.contains(item) {
                        unknown.push(item.clone());
                    }
                }
                worktrees.push(row.worktree);
            }
        }
        if req.worktree_id.is_some() && worktrees.is_empty() {
            return missing("工作树不存在");
        }
        let mut stmt = self
            .db
            .prepare(
                "SELECT id,repository_id,name,tip_id,revision FROM files_branches
                 WHERE repository_id=?1 ORDER BY id",
            )
            .map_err(db_err)?;
        let branches: Vec<Branch> = stmt
            .query_map([&repository.id], |r| {
                Ok(Branch {
                    id: r.get(0)?,
                    repository_id: r.get(1)?,
                    name: r.get(2)?,
                    tip_id: r.get(3)?,
                    revision: r.get(4)?,
                })
            })
            .map_err(db_err)?
            .collect::<std::result::Result<_, _>>()
            .map_err(db_err)?;
        let head = if req.worktree_id.is_some() || worktrees.len() == 1 {
            match worktrees.first().and_then(|w| w.head_id.clone()) {
                Some(cid) => fetch_commit(self.db, &cid)?,
                None => None,
            }
        } else {
            None
        };
        Ok(GitView {
            repository,
            worktrees,
            branches,
            head,
            unknown,
        })
    }

    // ---- InspectGit (external_read) ----------------------------------

    pub fn inspect_git(
        &self,
        request_key: &str,
        req: &InspectGit,
        scope: &dyn ScopeAccessPort,
        git: Option<&dyn GitReadPort>,
        run: Option<&dyn GitRunPort>,
    ) -> PortResult<InspectOutcome> {
        let key = request_key_check(request_key)?;
        let frozen = frozen_value(req)?;
        let location_id = check_id(&req.location_id, "locationId")?;
        let scope_id = check_id(&req.scope_id, "scopeId")?;
        check_revision(req.location_revision, "locationRevision")?;
        if let Some(run_id) = &req.run_id {
            check_id(run_id, "runId")?;
        }
        let compare_ids: Vec<String> = match &req.compare_ids {
            Some(ids) => {
                if ids.len() > 2 {
                    return invalid("compareIds 至多两个");
                }
                let mut out = Vec::new();
                for id in ids {
                    let id = check_id(id, "compareId")?;
                    if !out.contains(&id) {
                        out.push(id);
                    }
                }
                out
            }
            None => Vec::new(),
        };
        let account_id = authorize_access(
            self.access,
            &self.actor,
            "InspectGit",
            "external_read",
            None,
            Some(&scope_id),
            Some(&location_id),
            None,
            None,
        )?;
        if let Some(actor) = peek_lookup_actor(self.db, &key)? {
            if actor != self.actor {
                return conflict(format!("request key {key} 属于其他主体"));
            }
        }
        self.lookup_identity_check(&key, &account_id, "InspectGit", &frozen)?;
        let location = fetch_location(self.db, &location_id)?
            .ok_or_else(|| Failure::Missing("位置不存在".into()))?;
        require_source_owner(self.db, &location.source_id, &self.actor, &account_id)?;
        let source = fetch_source(self.db, &location.source_id)?
            .ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        match source.state.as_str() {
            STATE_REVOKED => return Err(Failure::Revoked),
            STATE_UNAVAILABLE => return Err(Failure::Unavailable("来源当前不可核实".into())),
            _ => {}
        }
        if location.revision != req.location_revision {
            return stale("位置修订已变化");
        }
        if location.scope_id != scope_id {
            return Err(Failure::Denied);
        }
        let location_state: Option<String> = self
            .db
            .query_row(
                "SELECT state FROM files_locations WHERE id=?1",
                [&location.id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if location_state.as_deref() != Some(STATE_VERIFIED) {
            return Err(Failure::Unavailable("位置未核实".into()));
        }
        scope_verdict(scope, &location_scope_query(&location, &self.actor))?;
        if let Some(repo_id) = &location.repository_id {
            require_repository_owner(self.db, repo_id, &self.actor, &account_id)?;
        }
        // B1：主体/权限/来源/位置/范围复核先于 F3 台账查重。
        if let Some(json) = self.lookup_existing(&key, &account_id, "InspectGit", &frozen)? {
            return decode_result::<InspectOutcome>(&json);
        }
        if let Some(run_id) = &req.run_id {
            let port = run.ok_or_else(|| Failure::Unsupported("执行核对端口未提供".into()))?;
            self.lookup_begin_external(
                &key,
                &account_id,
                "InspectGit",
                &frozen,
                &location.source_id,
            )?;
            let outcome: PortResult<InspectOutcome> = match port.reconcile(&self.actor, run_id) {
                Ok(RunReply::Dispatched {
                    run_id: id,
                    receipt,
                }) => {
                    let state = if receipt.is_some() {
                        "verified"
                    } else {
                        "dispatched"
                    };
                    Ok(InspectOutcome::Run(RunState {
                        run_id: id,
                        state: state.to_string(),
                        receipt,
                    }))
                }
                Ok(RunReply::NeedsApproval) => Err(Failure::Missing("批准记录无法核实".into())),
                Ok(RunReply::Rejected(_)) => Err(Failure::Denied),
                Ok(RunReply::Unknown { run_id: id }) => Ok(InspectOutcome::Run(RunState {
                    run_id: id.unwrap_or_else(|| run_id.clone()),
                    state: "unknown".to_string(),
                    receipt: None,
                })),
                Err(e) => Err(e),
            };
            let guard_query = location_scope_query(&location, &self.actor);
            self.finish_lookup_checked(
                &key,
                &account_id,
                "InspectGit",
                "external_read",
                &location.source_id,
                Some(&scope_id),
                Some(&location_id),
                Some((scope, &guard_query)),
                &outcome,
            )?;
            return outcome;
        }
        if location.repository_id.is_none() || location.worktree_id.is_none() {
            return Err(Failure::Unsupported("位置未绑定检出，Git 不可用".into()));
        }
        let port = git.ok_or_else(|| Failure::Unsupported("Git 读取端口未提供".into()))?;
        self.lookup_begin_external(
            &key,
            &account_id,
            "InspectGit",
            &frozen,
            &location.source_id,
        )?;
        let reply = port.observe(&GitObserveRequest {
            actor: self.actor.clone(),
            location_id: location.id.clone(),
            directory_id: location.directory_id.clone(),
            scope_id: scope_id.clone(),
            compare_ids: compare_ids.clone(),
            run_id: None,
        });
        let outcome = match reply {
            Err(e) => Err(e),
            Ok(obs) => {
                self.finish_inspect_git(&key, &account_id, &location, scope, &compare_ids, obs)
            }
        };
        if let Err(e) = &outcome {
            let stored: PortResult<InspectOutcome> = Err(e.clone());
            let guard_query = location_scope_query(&location, &self.actor);
            self.finish_lookup_checked(
                &key,
                &account_id,
                "InspectGit",
                "external_read",
                &location.source_id,
                Some(&scope_id),
                Some(&location_id),
                Some((scope, &guard_query)),
                &stored,
            )?;
        }
        outcome
    }

    fn finish_inspect_git(
        &self,
        key: &str,
        account_id: &str,
        location: &WorkLocation,
        scope: &dyn ScopeAccessPort,
        compare_ids: &[String],
        obs: GitObservation,
    ) -> PortResult<InspectOutcome> {
        let expected_repo = location
            .repository_id
            .clone()
            .ok_or_else(|| Failure::Unsupported("位置未绑定仓库".into()))?;
        let expected_wt = location
            .worktree_id
            .clone()
            .ok_or_else(|| Failure::Unsupported("位置未绑定工作树".into()))?;
        if obs.host_id != location.host_id || obs.root_id != location.root_id {
            return stale("Git 观察的主机或根与位置不符");
        }
        if obs.repository_id != expected_repo {
            return stale("仓库身份已变化");
        }
        if obs.worktree.worktree_id != expected_wt {
            return stale("工作树身份已变化");
        }
        if obs.worktree.directory_id != location.directory_id {
            return stale("工作树目录与位置不符");
        }
        // 比较版本必须按提交对象标识核对，不能把浮动分支名当不可变版本。
        for compare in compare_ids {
            let is_commit = obs.commits.iter().any(|c| &c.object_id == compare)
                || obs.worktree.head.as_deref() == Some(compare.as_str());
            if !is_commit {
                return Err(Failure::Missing(format!(
                    "比较版本 {compare} 不是已观察到的提交对象"
                )));
            }
        }
        let current_account = authorize_access(
            self.access,
            &self.actor,
            "InspectGit",
            "external_read",
            Some(&location.source_id),
            Some(&location.scope_id),
            Some(&location.id),
            None,
            None,
        )?;
        if current_account != account_id {
            return Err(Failure::Denied);
        }
        require_source_owner(self.db, &location.source_id, &self.actor, account_id)?;
        let fresh_source = fetch_source(self.db, &location.source_id)?
            .ok_or_else(|| Failure::Unavailable("来源当前不可核实".into()))?;
        match fresh_source.state.as_str() {
            STATE_REVOKED => return Err(Failure::Revoked),
            STATE_UNAVAILABLE => return Err(Failure::Unavailable("来源当前不可核实".into())),
            _ => {}
        }
        if fresh_source.revision != location.source_revision {
            return stale("来源修订在观察期间已变化");
        }
        require_repository_owner(self.db, &expected_repo, &self.actor, account_id)?;
        require_repository_active(self.db, &expected_repo)?;
        let location_now = fetch_location(self.db, &location.id)?;
        match location_now {
            Some(l) if l.revision == location.revision => {
                let location_state: Option<String> = self
                    .db
                    .query_row(
                        "SELECT state FROM files_locations WHERE id=?1",
                        [&location.id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(db_err)?;
                if location_state.as_deref() != Some(STATE_VERIFIED) {
                    return Err(Failure::Unavailable("位置未核实".into()));
                }
            }
            Some(_) => return stale("位置在观察期间已变化"),
            None => return Err(Failure::Missing("位置不存在".into())),
        }
        scope_verdict(scope, &location_scope_query(location, &self.actor))?;
        let now = store::rfc3339(store::now_epoch());
        let tx = begin(self.db)?;
        let repo = fetch_repository(&tx, &expected_repo)?
            .ok_or_else(|| Failure::Missing("仓库不存在".into()))?;
        if repo.host_id != obs.host_id || repo.root_id != obs.root_id {
            return stale("仓库主机或根与观察不符");
        }
        let existing_branches: Vec<Branch> = {
            let mut stmt = tx
                .prepare(
                    "SELECT id,repository_id,name,tip_id,revision FROM files_branches
                     WHERE repository_id=?1",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map([&repo.id], |r| {
                    Ok(Branch {
                        id: r.get(0)?,
                        repository_id: r.get(1)?,
                        name: r.get(2)?,
                        tip_id: r.get(3)?,
                        revision: r.get(4)?,
                    })
                })
                .map_err(db_err)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(db_err)?);
            }
            out
        };
        let existing_commits: Vec<String> = {
            let mut stmt = tx
                .prepare("SELECT object_id FROM files_commits WHERE repository_id=?1")
                .map_err(db_err)?;
            let rows = stmt
                .query_map([&repo.id], |r| r.get::<_, String>(0))
                .map_err(db_err)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(db_err)?);
            }
            out
        };
        let mut repo_changed = false;

        let mut observed_branches: Vec<Branch> = Vec::new();
        for fact in &obs.branches {
            let old_tip = existing_branches
                .iter()
                .find(|b| b.name == fact.name)
                .and_then(|b| b.tip_id.clone());
            if !existing_branches.iter().any(|b| b.name == fact.name) {
                repo_changed = true;
            }
            let branch = ensure_branch(&tx, &repo.id, &fact.name, fact.tip.as_deref())?;
            if old_tip != branch.tip_id {
                repo_changed = true;
            }
            observed_branches.push(branch);
        }
        let branch_id = match &obs.worktree.branch {
            Some(name) => {
                let tip = obs
                    .branches
                    .iter()
                    .find(|b| &b.name == name)
                    .and_then(|b| b.tip.as_deref());
                let old_tip = existing_branches
                    .iter()
                    .find(|b| &b.name == name)
                    .and_then(|b| b.tip_id.clone());
                if !existing_branches.iter().any(|b| &b.name == name) {
                    repo_changed = true;
                }
                let branch = ensure_branch(&tx, &repo.id, name, tip)?;
                if old_tip != branch.tip_id {
                    repo_changed = true;
                }
                if !observed_branches.iter().any(|b| b.id == branch.id) {
                    observed_branches.push(branch.clone());
                }
                Some(branch.id)
            }
            None => None,
        };
        let head_commit = match &obs.worktree.head {
            Some(object_id) => Some(ensure_commit(&tx, &repo.id, object_id)?),
            None => None,
        };
        let head_id = head_commit.as_ref().map(|c| c.id.clone());
        if let Some(object_id) = &obs.worktree.head {
            if !existing_commits.contains(object_id) {
                repo_changed = true;
            }
        }

        let mut observed_commits: Vec<Commit> = Vec::new();
        for fact in &obs.commits {
            if !existing_commits.contains(&fact.object_id) {
                repo_changed = true;
            }
            let commit = ensure_commit(&tx, &repo.id, &fact.object_id)?;
            if !observed_commits.iter().any(|c| c.id == commit.id) {
                observed_commits.push(commit);
            }
        }
        if let Some(head) = &head_commit {
            if !observed_commits.iter().any(|c| c.id == head.id) {
                observed_commits.push(head.clone());
            }
        }
        let risks_json = serde_json::to_string(&obs.worktree.risks)
            .map_err(|_| Failure::Invalid("风险列表无法序列化".into()))?;
        let unknown_json = serde_json::to_string(&obs.unknown)
            .map_err(|_| Failure::Invalid("未知列表无法序列化".into()))?;
        let existing = fetch_worktree(&tx, &expected_wt)?;
        let worktree = match existing {
            Some(row) => {
                let old = row.worktree;
                let changed = old.directory_id != obs.worktree.directory_id
                    || old.registration_id != obs.worktree.registration_id
                    || old.primary != obs.worktree.primary
                    || old.manager != obs.worktree.manager
                    || old.harness_id != obs.worktree.harness_id
                    || old.creation_run_id != obs.worktree.creation_run_id
                    || old.branch_id != branch_id
                    || old.head_id != head_id
                    || old.content_id != obs.worktree.content_id
                    || old.risks != obs.worktree.risks
                    || row.unknown != obs.unknown;
                if changed {
                    repo_changed = true;
                    let revision = old.revision + 1;
                    tx.execute(
                        "UPDATE files_worktrees SET directory_id=?1,registration_id=?2,
                            revision=?3,\"primary\"=?4,manager=?5,harness_id=?6,creation_run_id=?7,
                            branch_id=?8,head_id=?9,content_id=?10,risks=?11,unknown=?12,
                            checked_at=?13 WHERE id=?14",
                        params![
                            obs.worktree.directory_id,
                            obs.worktree.registration_id,
                            revision,
                            obs.worktree.primary as i64,
                            obs.worktree.manager,
                            obs.worktree.harness_id,
                            obs.worktree.creation_run_id,
                            branch_id,
                            head_id,
                            obs.worktree.content_id,
                            risks_json,
                            unknown_json,
                            now,
                            old.id
                        ],
                    )
                    .map_err(db_err)?;
                    Worktree {
                        directory_id: obs.worktree.directory_id,
                        registration_id: obs.worktree.registration_id,
                        revision,
                        primary: obs.worktree.primary,
                        manager: obs.worktree.manager,
                        harness_id: obs.worktree.harness_id,
                        creation_run_id: obs.worktree.creation_run_id,
                        branch_id,
                        head_id,
                        content_id: obs.worktree.content_id,
                        risks: obs.worktree.risks,
                        checked_at: now.clone(),
                        ..old
                    }
                } else {
                    old
                }
            }
            None => {
                repo_changed = true;
                let worktree = Worktree {
                    id: obs.worktree.worktree_id,
                    repository_id: repo.id.clone(),
                    directory_id: obs.worktree.directory_id,
                    registration_id: obs.worktree.registration_id,
                    revision: 1,
                    primary: obs.worktree.primary,
                    manager: obs.worktree.manager,
                    harness_id: obs.worktree.harness_id,
                    creation_run_id: obs.worktree.creation_run_id,
                    branch_id,
                    head_id,
                    content_id: obs.worktree.content_id,
                    risks: obs.worktree.risks,
                    checked_at: now.clone(),
                };
                tx.execute(
                    "INSERT INTO files_worktrees(id,repository_id,directory_id,registration_id,
                        revision,\"primary\",manager,harness_id,creation_run_id,branch_id,head_id,
                        content_id,risks,unknown,checked_at)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
                    params![
                        worktree.id,
                        worktree.repository_id,
                        worktree.directory_id,
                        worktree.registration_id,
                        worktree.revision,
                        worktree.primary as i64,
                        worktree.manager,
                        worktree.harness_id,
                        worktree.creation_run_id,
                        worktree.branch_id,
                        worktree.head_id,
                        worktree.content_id,
                        risks_json,
                        unknown_json,
                        worktree.checked_at
                    ],
                )
                .map_err(db_err)?;
                worktree
            }
        };
        // 无变化的复核不升仓库修订，也不发 GitObserved（不使已冻结计划失效）。
        let repository = if repo_changed {
            let revision = repo.revision + 1;
            tx.execute(
                "UPDATE files_repositories SET revision=?1 WHERE id=?2",
                params![revision, repo.id],
            )
            .map_err(db_err)?;
            Repository {
                id: repo.id.clone(),
                host_id: repo.host_id.clone(),
                root_id: repo.root_id.clone(),
                revision,
            }
        } else {
            repo.clone()
        };
        if repo_changed {
            let mut payload = json!({
                "repositoryId": repository.id,
                "revision": repository.revision,
                "at": now,
            });
            payload["worktreeId"] = json!(worktree.id);
            emit_event(
                &tx,
                "GitObserved",
                &repository.id,
                repository.revision,
                payload,
            )?;
        }
        let view = GitObservationView {
            repository: repository.clone(),
            worktree: worktree.clone(),
            branches: observed_branches,
            commits: observed_commits,
            staged: obs.staged,
            unstaged: obs.unstaged,
            untracked: obs.untracked,
            unknown: obs.unknown,
        };
        let outcome = Ok(InspectOutcome::Observed(view));
        Self::lookup_finish_tx(&tx, &self.actor, account_id, key, &outcome)?;
        tx.commit().map_err(db_err)?;
        outcome
    }

    // ---- PreviewGit (read) -------------------------------------------

    pub fn preview_git(&self, req: &PreviewGit) -> PortResult<GitPlan> {
        let operation = check_id(&req.operation, "operation")?;
        let repository_id = check_id(&req.repository_id, "repositoryId")?;
        let target_id = check_id(&req.target_id, "targetId")?;
        let scope_id = check_id(&req.scope_id, "scopeId")?;
        if let Some(v) = &req.base_id {
            check_id(v, "baseId")?;
        }
        if let Some(v) = &req.branch_id {
            check_id(v, "branchId")?;
        }
        if let Some(v) = &req.remote_id {
            check_id(v, "remoteId")?;
        }
        if !matches!(
            operation.as_str(),
            "create" | "switch" | "commit" | "deleteBranch" | "fetch" | "pull" | "push" | "remove"
        ) {
            return invalid("未知 Git 操作意图");
        }
        let account_id = authorize_access(
            self.access,
            &self.actor,
            "PreviewGit",
            "read",
            None,
            None,
            Some(&repository_id),
            None,
            None,
        )?;
        let repo = fetch_repository(self.db, &repository_id)?
            .ok_or_else(|| Failure::Missing("仓库不存在".into()))?;
        require_repository_owner(self.db, &repo.id, &self.actor, &account_id)?;
        require_repository_active(self.db, &repo.id)?;
        let base_commit = match &req.base_id {
            Some(value) => Some(
                find_commit(self.db, &repo.id, value.trim())?
                    .ok_or_else(|| Failure::Missing("基准提交未登记".into()))?,
            ),
            None => None,
        };
        let branch = match &req.branch_id {
            Some(value) => find_branch(self.db, &repo.id, value.trim())?,
            None => None,
        };
        let mut risks: Vec<String> = Vec::new();
        let mut worktree_id: Option<String> = None;
        let mut worktree_revision: Option<i64> = None;
        let mut branch_id = branch
            .as_ref()
            .map(|b| b.id.clone())
            .or_else(|| req.branch_id.as_ref().map(|v| v.trim().to_string()));
        let mut base_id = base_commit.as_ref().map(|c| c.id.clone());
        match operation.as_str() {
            "create" => {
                let commit = base_commit
                    .as_ref()
                    .ok_or_else(|| Failure::Missing("create 需要 baseId".into()))?;
                base_id = Some(commit.id.clone());
                if branch_id.is_none() {
                    return Err(Failure::Missing("create 需要 branchId".into()));
                }
                if branch.is_some() {
                    risks.push("occupied_branch".into());
                }
                if worktree_dir_exists(self.db, &repo.id, &target_id)? {
                    risks.push("occupied_path".into());
                }
            }
            "switch" => {
                let wt = fetch_worktree(self.db, &target_id)?
                    .ok_or_else(|| Failure::Missing("目标工作树不存在".into()))?;
                if wt.worktree.repository_id != repo.id {
                    return stale("工作树不属于该仓库");
                }
                if req.branch_id.is_none() && req.base_id.is_none() {
                    return Err(Failure::Missing("switch 需要 branchId 或 baseId".into()));
                }
                if req.branch_id.is_some() && branch.is_none() {
                    return Err(Failure::Missing("目标分支不存在".into()));
                }
                worktree_id = Some(wt.worktree.id.clone());
                worktree_revision = Some(wt.worktree.revision);
                risks.extend(wt.worktree.risks.clone());
                risks.extend(wt.unknown.clone());
            }
            "commit" => {
                let wt = fetch_worktree(self.db, &target_id)?
                    .ok_or_else(|| Failure::Missing("目标工作树不存在".into()))?;
                if wt.worktree.repository_id != repo.id {
                    return stale("工作树不属于该仓库");
                }
                let commit = base_commit
                    .as_ref()
                    .ok_or_else(|| Failure::Missing("commit 需要 baseId".into()))?;
                base_id = Some(commit.id.clone());
                worktree_id = Some(wt.worktree.id.clone());
                worktree_revision = Some(wt.worktree.revision);
                branch_id = wt.worktree.branch_id.clone();
                risks.extend(wt.worktree.risks.clone());
                risks.extend(wt.unknown.clone());
            }
            "deleteBranch" => {
                let target = branch
                    .as_ref()
                    .ok_or_else(|| Failure::Missing("deleteBranch 需要已登记 branchId".into()))?;
                branch_id = Some(target.id.clone());
                if branches_using(self.db, &target.id)? > 0 {
                    risks.push("branch_in_use".into());
                }
                risks.push("merge_unverified".into());
            }
            "fetch" => {
                if req.remote_id.is_none() {
                    return Err(Failure::Missing("fetch 需要 remoteId".into()));
                }
            }
            "pull" => {
                if req.remote_id.is_none() {
                    return Err(Failure::Missing("pull 需要 remoteId".into()));
                }
                let target = branch
                    .as_ref()
                    .ok_or_else(|| Failure::Missing("pull 需要已登记 branchId".into()))?;
                branch_id = Some(target.id.clone());
                let wt = fetch_worktree(self.db, &target_id)?
                    .ok_or_else(|| Failure::Missing("目标工作树不存在".into()))?;
                if wt.worktree.repository_id != repo.id {
                    return stale("工作树不属于该仓库");
                }
                worktree_id = Some(wt.worktree.id.clone());
                worktree_revision = Some(wt.worktree.revision);
                risks.extend(wt.worktree.risks.clone());
                risks.extend(wt.unknown.clone());
            }
            "push" => {
                if req.remote_id.is_none() {
                    return Err(Failure::Missing("push 需要 remoteId".into()));
                }
                let target = branch
                    .as_ref()
                    .ok_or_else(|| Failure::Missing("push 需要已登记 branchId".into()))?;
                branch_id = Some(target.id.clone());
                let wt = fetch_worktree(self.db, &target_id)?
                    .ok_or_else(|| Failure::Missing("目标工作树不存在".into()))?;
                if wt.worktree.repository_id != repo.id {
                    return stale("工作树不属于该仓库");
                }
                worktree_id = Some(wt.worktree.id.clone());
                worktree_revision = Some(wt.worktree.revision);
                risks.extend(wt.worktree.risks.clone());
                risks.extend(wt.unknown.clone());
            }
            "remove" => {
                let wt = fetch_worktree(self.db, &target_id)?
                    .ok_or_else(|| Failure::Missing("目标工作树不存在".into()))?;
                if wt.worktree.repository_id != repo.id {
                    return stale("工作树不属于该仓库");
                }
                worktree_id = Some(wt.worktree.id.clone());
                worktree_revision = Some(wt.worktree.revision);
                risks.extend(wt.worktree.risks.clone());
                risks.extend(wt.unknown.clone());
                if wt.worktree.primary {
                    risks.push("main".into());
                }
                if wt.worktree.manager != "work" {
                    risks.push(format!("manager:{}", wt.worktree.manager));
                } else if wt.worktree.creation_run_id.is_none() {
                    risks.push("creation_evidence_missing".into());
                }
            }
            _ => unreachable!(),
        }
        dedup_strings(&mut risks);
        let risks_json = serde_json::to_string(&risks)
            .map_err(|_| Failure::Invalid("风险列表无法序列化".into()))?;
        let now = store::now_epoch();
        let expires_at = store::rfc3339(now + PREVIEW_TTL_SECS);
        let tx = begin(self.db)?;
        let id = store::next_id(&tx, "plan").map_err(db_err)?;
        tx.execute(
            "INSERT INTO files_plans(id,revision,operation,repository_id,repository_revision,
                target_id,scope_id,worktree_id,worktree_revision,branch_id,base_id,remote_id,
                risks,expires_at)
             VALUES(?1,1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![
                id,
                operation,
                repo.id,
                repo.revision,
                target_id,
                scope_id,
                worktree_id,
                worktree_revision,
                branch_id,
                base_id,
                req.remote_id,
                risks_json,
                expires_at
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(GitPlan {
            id,
            revision: 1,
            operation,
            repository_id: repo.id,
            repository_revision: repo.revision,
            target_id,
            scope_id,
            worktree_id,
            worktree_revision,
            branch_id,
            base_id,
            remote_id: req.remote_id.clone(),
            risks,
            expires_at,
        })
    }

    // ---- SubmitGit (dispatch) ----------------------------------------

    pub fn submit_git(&self, req: &SubmitGit, run: &dyn GitRunPort) -> PortResult<SubmitOutcome> {
        let request_id = check_id(&req.request_id, "requestId")?;
        let plan_id = check_id(&req.plan_id, "planId")?;
        let approval_id = check_id(&req.approval_id, "approvalId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        let frozen = frozen_value(req)?;
        let account_id = authorize_access(
            self.access,
            &self.actor,
            "SubmitGit",
            "execute",
            None,
            None,
            Some(&plan_id),
            None,
            Some(&approval_id),
        )?;
        if let Some(actor) = peek_request_actor(self.db, &request_id)? {
            if actor != self.actor {
                return conflict(format!("requestId {request_id} 属于其他主体"));
            }
        }
        let tx = begin(self.db)?;
        request_identity_check(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "SubmitGit",
            &frozen,
        )?;
        let plan =
            fetch_plan(&tx, &plan_id)?.ok_or_else(|| Failure::Missing("冻结计划不存在".into()))?;
        let repo = fetch_repository(&tx, &plan.repository_id)?
            .ok_or_else(|| Failure::Missing("仓库不存在".into()))?;
        require_repository_owner(&tx, &repo.id, &self.actor, &account_id)?;
        require_repository_active(&tx, &repo.id)?;
        if let Some(json) = load_request(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "SubmitGit",
            &frozen,
        )? {
            if json.is_empty() {
                let run_id: Option<String> = tx
                    .query_row(
                        "SELECT run_id FROM files_runs
                         WHERE request_id=?1 AND actor=?2 AND account_id=?3 LIMIT 1",
                        params![request_id, self.actor, account_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(db_err)?
                    .flatten();
                return Ok(SubmitOutcome::Unknown { run_id });
            }
            return decode_result(&json);
        }
        if plan.revision != req.expected_revision {
            return stale("计划修订已变化，请重新预览");
        }
        let now = store::now_epoch();
        if store::rfc3339(now) >= plan.expires_at {
            return Err(Failure::Expired);
        }
        let blockers = self.submit_blockers(&tx, &plan)?;
        if !blockers.is_empty() {
            return Ok(SubmitOutcome::Blocked { reasons: blockers });
        }
        // B4：同计划或同批准的已登记尝试（含已派发/未知）一律拒绝换号重发。
        let plan_used: i64 = tx
            .query_row(
                "SELECT count(*) FROM files_runs WHERE plan_id=?1",
                [&plan.id],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        let approval_used: i64 = tx
            .query_row(
                "SELECT count(*) FROM files_runs WHERE approval_id=?1",
                [&approval_id],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        if plan_used > 0 || approval_used > 0 {
            return Err(Failure::Conflict(
                "该计划或批准已登记执行尝试，换号不能绕过".into(),
            ));
        }
        match run.authorize(&self.actor, &plan, &approval_id) {
            ApprovalVerdict::Approved => {}
            ApprovalVerdict::NeedsApproval => return Ok(SubmitOutcome::NeedsApproval),
            ApprovalVerdict::Denied => return Err(Failure::Denied),
            ApprovalVerdict::Expired => return Err(Failure::Expired),
        }
        // 持久登记在途尝试与请求号后才派发一次。
        let attempt_id = store::next_id(&tx, "attempt").map_err(db_err)?;
        let now_text = store::rfc3339(now);
        tx.execute(
            "INSERT INTO files_runs(id,plan_id,approval_id,request_id,actor,account_id,
                run_id,state,receipt,created_at)
             VALUES(?1,?2,?3,?4,?5,?6,NULL,'pending',NULL,?7)",
            params![
                attempt_id,
                plan.id,
                approval_id,
                request_id,
                self.actor,
                account_id,
                now_text
            ],
        )
        .map_err(db_err)?;
        tx.execute(
            "INSERT INTO files_requests(request_id,actor,account_id,action,frozen,result)
             VALUES(?1,?2,?3,'SubmitGit',?4,'')",
            params![request_id, self.actor, account_id, frozen.to_string()],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;

        let reply = run.submit(&self.actor, &plan, &approval_id, &request_id);
        let outcome: PortResult<SubmitOutcome> = match reply {
            Ok(RunReply::Dispatched { run_id, receipt }) => {
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_runs SET run_id=?1,state='dispatched',receipt=?2 WHERE id=?3",
                    params![run_id, receipt, attempt_id],
                )
                .map_err(db_err)?;
                let outcome = SubmitOutcome::Dispatched {
                    run_id: run_id.clone(),
                    receipt: receipt.clone(),
                    plan_id: plan.id.clone(),
                };
                tx.execute(
                    "UPDATE files_requests SET result=?1
                     WHERE request_id=?2 AND actor=?3 AND account_id=?4",
                    params![
                        encode_result(&Ok(outcome.clone())),
                        request_id,
                        self.actor,
                        account_id
                    ],
                )
                .map_err(db_err)?;
                let mut payload = json!({
                    "repositoryId": plan.repository_id,
                    "revision": plan.repository_revision,
                    "at": store::rfc3339(store::now_epoch()),
                });
                if let Some(worktree_id) = &plan.worktree_id {
                    payload["worktreeId"] = json!(worktree_id);
                }
                payload["runId"] = json!(run_id);
                emit_event(
                    &tx,
                    "GitObserved",
                    &plan.repository_id,
                    plan.repository_revision,
                    payload,
                )?;
                tx.commit().map_err(db_err)?;
                Ok(outcome)
            }
            Ok(RunReply::NeedsApproval) => {
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_runs SET state='not_sent' WHERE id=?1",
                    [&attempt_id],
                )
                .map_err(db_err)?;
                tx.execute(
                    "DELETE FROM files_requests WHERE request_id=?1",
                    [&request_id],
                )
                .map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                Ok(SubmitOutcome::NeedsApproval)
            }
            Ok(RunReply::Rejected(reason)) => {
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_runs SET state='not_sent' WHERE id=?1",
                    [&attempt_id],
                )
                .map_err(db_err)?;
                tx.execute(
                    "DELETE FROM files_requests WHERE request_id=?1",
                    [&request_id],
                )
                .map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                Err(Failure::Invalid(format!("执行域拒绝：{reason}")))
            }
            Ok(RunReply::Unknown { run_id }) => {
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_runs SET run_id=?1,state='unknown' WHERE id=?2",
                    params![run_id, attempt_id],
                )
                .map_err(db_err)?;
                let outcome = SubmitOutcome::Unknown {
                    run_id: run_id.clone(),
                };
                tx.execute(
                    "UPDATE files_requests SET result=?1
                     WHERE request_id=?2 AND actor=?3 AND account_id=?4",
                    params![
                        encode_result(&Ok(outcome.clone())),
                        request_id,
                        self.actor,
                        account_id
                    ],
                )
                .map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                Ok(outcome)
            }
            Err(e) => match e {
                Failure::Denied | Failure::Expired | Failure::Invalid(_) => {
                    let tx = begin(self.db)?;
                    tx.execute(
                        "UPDATE files_runs SET state='not_sent' WHERE id=?1",
                        [&attempt_id],
                    )
                    .map_err(db_err)?;
                    tx.execute(
                        "DELETE FROM files_requests WHERE request_id=?1",
                        [&request_id],
                    )
                    .map_err(db_err)?;
                    tx.commit().map_err(db_err)?;
                    Err(e)
                }
                _ => {
                    let tx = begin(self.db)?;
                    tx.execute(
                        "UPDATE files_runs SET state='unknown' WHERE id=?1",
                        [&attempt_id],
                    )
                    .map_err(db_err)?;
                    let outcome = SubmitOutcome::Unknown { run_id: None };
                    tx.execute(
                        "UPDATE files_requests SET result=?1
                         WHERE request_id=?2 AND actor=?3 AND account_id=?4",
                        params![
                            encode_result(&Ok(outcome.clone())),
                            request_id,
                            self.actor,
                            account_id
                        ],
                    )
                    .map_err(db_err)?;
                    tx.commit().map_err(db_err)?;
                    Ok(outcome)
                }
            },
        };
        outcome
    }

    fn submit_blockers(&self, db: &Connection, plan: &GitPlan) -> PortResult<Vec<String>> {
        let repo = fetch_repository(db, &plan.repository_id)?
            .ok_or_else(|| Failure::Missing("仓库不存在".into()))?;
        if repo.revision != plan.repository_revision {
            return stale("仓库已变化，请重新预览");
        }
        if !plan.risks.is_empty() {
            return Ok(plan.risks.clone());
        }
        let mut reasons: Vec<String> = Vec::new();
        match plan.operation.as_str() {
            "remove" => {
                let wt = fetch_worktree(db, &plan.target_id)?;
                let Some(wt) = wt else {
                    return Ok(vec!["target_missing".into()]);
                };
                if wt.worktree.repository_id != plan.repository_id {
                    return Ok(vec!["target_mismatch".into()]);
                }
                if plan.worktree_revision != Some(wt.worktree.revision) {
                    return stale("工作树已变化，请重新预览");
                }
                if wt.worktree.primary {
                    reasons.push("main".into());
                }
                if wt.worktree.manager != "work" {
                    reasons.push(format!("manager:{}", wt.worktree.manager));
                } else if wt.worktree.creation_run_id.is_none() {
                    reasons.push("creation_evidence_missing".into());
                }
                reasons.extend(wt.worktree.risks.clone());
                reasons.extend(wt.unknown.clone());
            }
            "create" => {
                if worktree_dir_exists(db, &plan.repository_id, &plan.target_id)? {
                    reasons.push("occupied_path".into());
                }
                if let Some(bid) = &plan.branch_id {
                    if find_branch(db, &plan.repository_id, bid)?.is_some() {
                        reasons.push("occupied_branch".into());
                    }
                }
            }
            "deleteBranch" => {
                let Some(bid) = &plan.branch_id else {
                    reasons.push("branch_missing".into());
                    return Ok(reasons);
                };
                let Some(branch) = fetch_branch(db, bid)? else {
                    reasons.push("branch_missing".into());
                    return Ok(reasons);
                };
                if branch.repository_id != plan.repository_id {
                    reasons.push("branch_missing".into());
                }
                if branches_using(db, &branch.id)? > 0 {
                    reasons.push("branch_in_use".into());
                }
                reasons.push("merge_unverified".into());
            }
            "switch" | "commit" | "pull" | "push" => {
                if let Some(wid) = &plan.worktree_id {
                    let Some(wt) = fetch_worktree(db, wid)? else {
                        reasons.push("target_missing".into());
                        return Ok(reasons);
                    };
                    if wt.worktree.repository_id != plan.repository_id {
                        reasons.push("target_mismatch".into());
                    }
                    if plan.worktree_revision != Some(wt.worktree.revision) {
                        return stale("工作树已变化，请重新预览");
                    }
                    reasons.extend(wt.worktree.risks.clone());
                    reasons.extend(wt.unknown.clone());
                }
            }
            "fetch" => {}
            _ => return Err(Failure::Invalid("未知 Git 操作意图".into())),
        }
        dedup_strings(&mut reasons);
        Ok(reasons)
    }
}

fn current_version_id(db: &Connection, material_id: &str) -> Option<String> {
    fetch_material(db, material_id)
        .ok()
        .flatten()
        .and_then(|m| m.version_id)
}

fn dedup_strings(values: &mut Vec<String>) {
    let mut out: Vec<String> = Vec::new();
    for value in values.drain(..) {
        if !out.contains(&value) {
            out.push(value);
        }
    }
    *values = out;
}

fn fresh_version_id(tx: &Connection) -> PortResult<String> {
    loop {
        let id = store::next_id(tx, "version").map_err(db_err)?;
        if fetch_version_row(tx, &id)?.is_none() {
            return Ok(id);
        }
    }
}

fn fetch_plan(db: &Connection, id: &str) -> PortResult<Option<GitPlan>> {
    db.query_row(
        "SELECT id,revision,operation,repository_id,repository_revision,target_id,scope_id,
                worktree_id,worktree_revision,branch_id,base_id,remote_id,risks,expires_at
         FROM files_plans WHERE id=?1",
        [id],
        |r| {
            let risks: String = r.get(12)?;
            Ok(GitPlan {
                id: r.get(0)?,
                revision: r.get(1)?,
                operation: r.get(2)?,
                repository_id: r.get(3)?,
                repository_revision: r.get(4)?,
                target_id: r.get(5)?,
                scope_id: r.get(6)?,
                worktree_id: r.get(7)?,
                worktree_revision: r.get(8)?,
                branch_id: r.get(9)?,
                base_id: r.get(10)?,
                remote_id: r.get(11)?,
                risks: parse_json_list(&risks),
                expires_at: r.get(13)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

fn find_branch(db: &Connection, repository_id: &str, key: &str) -> PortResult<Option<Branch>> {
    db.query_row(
        "SELECT id,repository_id,name,tip_id,revision FROM files_branches
         WHERE repository_id=?1 AND (id=?2 OR name=?2) ORDER BY id LIMIT 1",
        params![repository_id, key],
        |r| {
            Ok(Branch {
                id: r.get(0)?,
                repository_id: r.get(1)?,
                name: r.get(2)?,
                tip_id: r.get(3)?,
                revision: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

fn find_commit(db: &Connection, repository_id: &str, key: &str) -> PortResult<Option<Commit>> {
    db.query_row(
        "SELECT id,repository_id,object_id FROM files_commits
         WHERE repository_id=?1 AND (id=?2 OR object_id=?2) ORDER BY id LIMIT 1",
        params![repository_id, key],
        |r| {
            Ok(Commit {
                id: r.get(0)?,
                repository_id: r.get(1)?,
                object_id: r.get(2)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

fn worktree_dir_exists(db: &Connection, repository_id: &str, dir_id: &str) -> PortResult<bool> {
    db.query_row(
        "SELECT count(*) FROM files_worktrees WHERE repository_id=?1 AND directory_id=?2",
        params![repository_id, dir_id],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .map_err(db_err)
}

fn branches_using(db: &Connection, branch_id: &str) -> PortResult<i64> {
    db.query_row(
        "SELECT count(*) FROM files_worktrees WHERE branch_id=?1",
        [branch_id],
        |r| r.get(0),
    )
    .map_err(db_err)
}
