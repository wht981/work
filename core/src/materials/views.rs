//! 材料域本地视图和结果。公开协议对象沿用 files 契约。
use handoff::api::files::{
    Branch, Commit, Material, MaterialVersion, Reference, Repository, Source, WorkLocation,
    Worktree,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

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
