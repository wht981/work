//! 主体、范围和外部能力的注入端口。缺失授权时默认拒绝。
use crate::materials::{Candidate, PortResult, SelectionSnapshot};
use handoff::api::files::GitPlan;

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
    /// 打开文件时仍须核对根和目录身份，拒绝越界链接及路径替换。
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
    /// 范围内的索引、工作文件和未跟踪内容共同决定的快照标识。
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
    /// 返回独立批准时冻结的空槽位，含当时核实的根和目标规范路径。
    /// 只读本地许可记录。不能从本次观察或 target_id 重新拼出批准依据。
    fn approved_create_slot(
        &self,
        _actor: &str,
        _plan: &GitPlan,
        _approval_id: &str,
    ) -> PortResult<DirFact> {
        Err(crate::materials::Failure::Unsupported(
            "缺少批准时的工作树目标".into(),
        ))
    }
    /// 只返回已核实并绑定本次批准、范围和请求的当前原检出快照与空槽位。
    /// 与 authorize 一样在本地事务内使用，不进行外读或执行。无法确认空闲即拒绝。
    /// submit 必须在创建点再核对同一绑定、路径身份及许可，不能用路径串重新选址。
    fn prepare_create(
        &self,
        _actor: &str,
        _plan: &GitPlan,
        _approval_id: &str,
        _request_id: &str,
    ) -> PortResult<(GitObservation, DirFact)> {
        Err(crate::materials::Failure::Unsupported(
            "缺少工作树创建前核实能力".into(),
        ))
    }
    fn submit(
        &self,
        actor: &str,
        plan: &GitPlan,
        approval_id: &str,
        request_id: &str,
    ) -> PortResult<RunReply>;
    /// 创建回执需要按原 Run 复核当初批准的目标身份与规范路径。换址不能签回。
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
