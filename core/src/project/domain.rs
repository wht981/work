//! 动作实现。每个写动作在单个 SQLite 事务内完成：权限与可见性核对 →
//! 请求号去重 → 修订核对 → 业务规则 → 事实、历史、事件与去重台账同笔提交。
//! 任何拒绝在提交前返回，整笔回滚，不留部分写入。
//! 此处持有端口并裁决单对编辑及两端转移；关联行和历史由 links 管理。
mod dependency;
mod journal;
mod links;
mod plan;
mod ports;
mod projects;
mod readiness;
mod records;
mod removal;
mod tasks;
mod transition;
use super::{basis, conflict, invalid, store, Failure, PortResult};
use handoff::api::project::{
    Project, ProjectLink, SetTaskLink, Task, TaskDependency, TaskLink, TaskLinkChanged,
    TransferTaskLink,
};
pub use ports::{
    AcceptanceFact, AcceptanceQuery, DecisionFact, DeliveryEvidencePort, DeliveryFact,
    DeliveryQuery, DenyAllAccess, EndpointAccessPort, NoDeliveryEvidence, NullTargetCatalog,
    PortOutcome, ReturnFact, ReturnQuery, TargetCatalogPort, TargetFact,
};
use rusqlite::Connection;

/// 模块初始化：幂等 DDL，可重复调用。集成方（#74）在 Core 的同一连接、
/// 同一接入事务内调用；不开第二个数据库文件或连接。
pub fn init(db: &Connection) -> anyhow::Result<()> {
    store::apply(db)
}

pub const PHASE_PENDING: &str = "pending";
pub const PHASE_ACTIVE: &str = "active";
pub const PHASE_REVIEW: &str = "review";
pub const PHASE_COMPLETED: &str = "completed";
pub const PHASE_CANCELLED: &str = "cancelled";
pub const MARK_RELATED: &str = "related";
pub const MARK_ASSIGNED: &str = "assigned";
const LINK_ENDPOINT_KINDS: [&str; 3] = ["Chat", "User", "Bot"];
const PROJECT_TARGET_KINDS: [&str; 3] = ["Chat", "Task", "Source"];
const PREVIEW_TTL_SECS: i64 = 300;
pub struct ProjectView {
    pub project: Project,
    pub links: Vec<ProjectLink>,
}

pub struct Waiting {
    pub task_id: String,
    pub scope: String,
    pub prerequisite_id: String,
}

pub struct TaskView {
    pub task: Task,
    pub children: Vec<String>,
    pub dependencies: Vec<TaskDependency>,
    pub waiting: Vec<Waiting>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct LinkWrite {
    pub container_revision: i64,
    pub changed: bool,
}

pub struct TaskLinksResult {
    pub links: Vec<TaskLink>,
    /// 精查一对且当前无关系时，单独给该对最近修订（0 表示从未建立）。
    pub pair_revision: Option<i64>,
    pub history: Vec<TaskLinkChanged>,
}

pub struct Preview {
    pub preview_id: String,
    pub object_kind: String,
    pub object_id: String,
    pub revision: i64,
    pub references: Vec<String>,
    pub open_items: Vec<String>,
    pub expires_at: String,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct RemovalResult {
    pub object_kind: String,
    pub object_id: String,
    pub last_revision: i64,
    pub invalidated: Vec<String>,
}

pub struct StoredEvent {
    pub seq: i64,
    pub kind: String,
    pub object_id: String,
    pub revision: i64,
    pub payload: serde_json::Value,
}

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

fn port_outcome<T>(outcome: PortOutcome<T>, missing: &str) -> PortResult<T> {
    match outcome {
        PortOutcome::Verified(fact) => Ok(fact),
        PortOutcome::Rejected(detail) => basis(detail),
        PortOutcome::Unsupported => Err(Failure::Unsupported(missing.to_string())),
        PortOutcome::Unavailable => Err(Failure::Unavailable(missing.to_string())),
    }
}

struct ProjectRow {
    project: Project,
    removed: bool,
}

struct TaskRow {
    task: Task,
    returned: bool,
    delivery_revision: Option<i64>,
    removed: bool,
}

/// 项目域核心。`db` 复用 Core 的同一连接；方法不嵌套事务，
/// 写动作各自占一个事务，由档案的唯一核心串行调用。
pub struct ProjectDomain<'c> {
    db: &'c Connection,
    access: &'c dyn EndpointAccessPort,
    catalog: &'c dyn TargetCatalogPort,
    delivery: &'c dyn DeliveryEvidencePort,
    preview_ttl: i64,
}

impl<'c> ProjectDomain<'c> {
    pub fn new(
        db: &'c Connection,
        access: &'c dyn EndpointAccessPort,
        catalog: &'c dyn TargetCatalogPort,
        delivery: &'c dyn DeliveryEvidencePort,
    ) -> Self {
        Self {
            db,
            access,
            catalog,
            delivery,
            preview_ttl: PREVIEW_TTL_SECS,
        }
    }

    /// 测试用：缩短或失效预览有效期。
    pub fn set_preview_ttl(&mut self, secs: i64) {
        self.preview_ttl = secs;
    }

    fn check_endpoint(&self, kind: &str, id: &str) -> PortResult<()> {
        if !self.access.visible(kind, id) || !self.access.writable(kind, id) {
            return Err(Failure::Denied);
        }
        Ok(())
    }

    pub fn set_task_link(&self, actor: &str, req: &SetTaskLink) -> PortResult<i64> {
        let task_id = check_id(&req.task_id, "taskId")?;
        let target_id = check_id(&req.target_id, "targetId")?;
        let kind = check_id(&req.target_kind, "targetKind")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        if !LINK_ENDPOINT_KINDS.contains(&kind.as_str()) {
            return invalid(format!("未知端点种类 {kind}"));
        }
        if req.linked {
            match req.mark.as_deref() {
                Some(MARK_RELATED) | Some(MARK_ASSIGNED) => {}
                _ => return invalid("linked=true 必带 related 或 assigned 标记"),
            }
        } else if req.mark.is_some() {
            return invalid("linked=false 必须省略 mark");
        }
        // 权限核对先于去重：撤权后重放不得披露原结果。
        Self::live_task(&self.db, &task_id)?;
        self.check_endpoint(&kind, &target_id)?;
        self.write(actor, "SetTaskLink", req, |tx| {
            let (mark_now, revision_now) = Self::link_pair(tx, &task_id, &kind, &target_id)?;
            Self::check_mark_known(&mark_now)?;
            if revision_now != req.expected_revision {
                return conflict("该对修订已变化");
            }
            let new_mark: Option<&str> = if req.linked {
                Some(req.mark.as_deref().unwrap_or(MARK_RELATED))
            } else {
                None
            };
            if mark_now.as_deref() == new_mark {
                // 同值无新业务事件。
                return Ok(revision_now);
            }
            let revision = revision_now + 1;
            links::edit(
                tx,
                &task_id,
                actor,
                links::Pair {
                    kind: &kind,
                    id: &target_id,
                    mark: new_mark,
                    revision,
                },
            )?;
            Ok(revision)
        })
    }

    pub fn transfer_task_link(
        &self,
        actor: &str,
        req: &TransferTaskLink,
    ) -> PortResult<(i64, i64)> {
        let task_id = check_id(&req.task_id, "taskId")?;
        let from_id = check_id(&req.from_id, "fromId")?;
        let to_id = check_id(&req.to_id, "toId")?;
        let from_kind = check_id(&req.from_kind, "fromKind")?;
        let to_kind = check_id(&req.to_kind, "toKind")?;
        check_revision(req.from_revision, "fromRevision")?;
        check_revision(req.to_revision, "toRevision")?;
        for kind in [&from_kind, &to_kind] {
            if !LINK_ENDPOINT_KINDS.contains(&kind.as_str()) {
                return invalid(format!("未知端点种类 {kind}"));
            }
        }
        // 只允许 Chat 到 Chat 或 User/Bot 之间。
        if from_id == to_id && from_kind == to_kind {
            return invalid("转移两端相同");
        }
        if (from_kind == "Chat") != (to_kind == "Chat") {
            return invalid("只允许 Chat 到 Chat 或 User/Bot 之间转移");
        }
        Self::live_task(&self.db, &task_id)?;
        self.check_endpoint(&from_kind, &from_id)?;
        self.check_endpoint(&to_kind, &to_id)?;
        self.write(actor, "TransferTaskLink", req, |tx| {
            let (from_mark, from_revision) = Self::link_pair(tx, &task_id, &from_kind, &from_id)?;
            let (to_mark, to_revision) = Self::link_pair(tx, &task_id, &to_kind, &to_id)?;
            Self::check_mark_known(&from_mark)?;
            Self::check_mark_known(&to_mark)?;
            if from_revision != req.from_revision || to_revision != req.to_revision {
                return conflict("关系已变化，请重读");
            }
            // 原端须负责，新端须相关或未关联。
            if from_mark.as_deref() != Some(MARK_ASSIGNED) {
                return invalid("原端不负责");
            }
            if to_mark.as_deref() == Some(MARK_ASSIGNED) {
                return invalid("新端已负责");
            }
            let from_next = from_revision + 1;
            let to_next = to_revision + 1;
            links::transfer(
                tx,
                &task_id,
                actor,
                [
                    links::Pair {
                        kind: &from_kind,
                        id: &from_id,
                        mark: Some(MARK_RELATED),
                        revision: from_next,
                    },
                    links::Pair {
                        kind: &to_kind,
                        id: &to_id,
                        mark: Some(MARK_ASSIGNED),
                        revision: to_next,
                    },
                ],
            )?;
            Ok((from_next, to_next))
        })
    }
}
