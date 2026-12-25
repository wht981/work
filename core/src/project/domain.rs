//! 动作实现。每个写动作在单个 SQLite 事务内完成：权限与可见性核对 →
//! 请求号去重 → 修订核对 → 业务规则 → 事实、历史、事件与去重台账同笔提交。
//! 任何拒绝在提交前返回，整笔回滚，不留部分写入。
use super::store;
use super::{basis, conflict, invalid, Failure, PortResult};
use handoff::api::project::{
    ChangeProject, ChangeTask, ConfirmRemoval, CreateGoal, CreateProject, CreateTask, Goal,
    PreviewRemoval, Project, ProjectChanged, ProjectLink, ReadProject, ReadTask, ReadTaskLinks,
    SetProjectLink, SetTaskDependency, SetTaskLink, Task, TaskChanged, TaskDependency, TaskLink,
    TaskLinkChanged, TransferTaskLink,
};
use rusqlite::{Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Serialize};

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

/// TaskLink 端点（Chat/User/Bot）的可见与可写核对。读两端关系须两端
/// 可见，编辑还须两端写权；无权与不存在不提供可区分的细节。
pub trait EndpointAccessPort {
    fn visible(&self, kind: &str, id: &str) -> bool;
    fn writable(&self, kind: &str, id: &str) -> bool;
}

/// 缺提供方时的默认：一切端点不可见不可写，写入拒绝、读取收缩。
pub struct DenyAllAccess;
impl EndpointAccessPort for DenyAllAccess {
    fn visible(&self, _kind: &str, _id: &str) -> bool {
        false
    }
    fn writable(&self, _kind: &str, _id: &str) -> bool {
        false
    }
}

/// Chat/Source 目标的当前事实（#66/#68 拥有）。Task 目标由本模块本地核对。
pub struct TargetFact {
    pub revision: i64,
    pub state: String,
}

pub trait TargetCatalogPort {
    fn target(&self, kind: &str, id: &str) -> Option<TargetFact>;
}

/// 缺提供方时的默认：查不到任何目标，按 Denied 处理。
pub struct NullTargetCatalog;
impl TargetCatalogPort for NullTargetCatalog {
    fn target(&self, _kind: &str, _id: &str) -> Option<TargetFact> {
        None
    }
}

/// submit / 无验收完成时核对交付本身（F 行：deliveryId、任务归属、
/// 适用目标及版本、各自修订）。
pub struct DeliveryQuery {
    pub delivery_id: String,
    pub task_id: String,
    pub version: String,
    pub delivery_revision: i64,
}

pub struct DeliveryFact {
    pub revision: i64,
    pub version: String,
    pub task_ids: Vec<String>,
    pub criteria: String,
}

/// complete 前核对验收：对应交付、对象、版本和标准的所有必需判断。
pub struct AcceptanceQuery {
    pub delivery_id: String,
    pub task_id: String,
    pub version: String,
    pub criteria: String,
}

pub struct DecisionFact {
    pub point_id: String,
    pub point_revision: i64,
    pub decision_id: String,
    pub decision_revision: i64,
    pub criterion: String,
    pub accepted: bool,
}

pub struct AcceptanceFact {
    pub delivery_revision: i64,
    pub decisions: Vec<DecisionFact>,
}

/// return 前核对 12 已生效的退回决定。
pub struct ReturnQuery {
    pub decision_id: String,
    pub delivery_id: String,
    pub task_id: String,
    pub version: String,
}

pub struct ReturnFact {
    pub decision_revision: i64,
    pub point_id: String,
    pub returned: bool,
}

pub enum PortOutcome<T> {
    Verified(T),
    Rejected(String),
    Unsupported,
    Unavailable,
}

/// 交付验收判断点窄只读端口（#72 的 delivery 实现接入，#74 接线）。
/// 模块逻辑只通过该端口核对：返回不支持/不可用/不匹配或缺有效决定时
/// 显式拒绝，绝不把任务标成已完成。
pub trait DeliveryEvidencePort {
    fn check_delivery(&self, query: &DeliveryQuery) -> PortOutcome<DeliveryFact>;
    fn check_acceptance(&self, query: &AcceptanceQuery) -> PortOutcome<AcceptanceFact>;
    fn check_return(&self, query: &ReturnQuery) -> PortOutcome<ReturnFact>;
}

/// 端口未接入时的默认：一律不支持，所有依赖交付事实的写入拒绝。
pub struct NoDeliveryEvidence;
impl DeliveryEvidencePort for NoDeliveryEvidence {
    fn check_delivery(&self, _query: &DeliveryQuery) -> PortOutcome<DeliveryFact> {
        PortOutcome::Unsupported
    }
    fn check_acceptance(&self, _query: &AcceptanceQuery) -> PortOutcome<AcceptanceFact> {
        PortOutcome::Unsupported
    }
    fn check_return(&self, _query: &ReturnQuery) -> PortOutcome<ReturnFact> {
        PortOutcome::Unsupported
    }
}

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

    // ---- 内部读取 ----------------------------------------------------

    fn load_project(db: &Connection, id: &str) -> PortResult<Option<ProjectRow>> {
        let row = db
            .query_row(
                "SELECT name, revision, archived, removed FROM project_projects WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(db_err)?;
        Ok(row.map(|(name, revision, archived, removed)| ProjectRow {
            project: Project {
                id: id.to_string(),
                name,
                revision,
                archived: archived != 0,
            },
            removed: removed != 0,
        }))
    }

    fn load_task(db: &Connection, id: &str) -> PortResult<Option<TaskRow>> {
        let row = db
            .query_row(
                "SELECT title, revision, phase, criteria, review_required, paused, archived,
                        returned, parent_id, delivery_id, delivery_revision, decision_id,
                        version, reason, removed
                 FROM project_tasks WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, i64>(7)?,
                        r.get::<_, Option<String>>(8)?,
                        r.get::<_, Option<String>>(9)?,
                        r.get::<_, Option<i64>>(10)?,
                        r.get::<_, Option<String>>(11)?,
                        r.get::<_, Option<String>>(12)?,
                        r.get::<_, Option<String>>(13)?,
                        r.get::<_, i64>(14)?,
                    ))
                },
            )
            .optional()
            .map_err(db_err)?;
        match row {
            None => Ok(None),
            Some((
                title,
                revision,
                phase,
                criteria,
                review_required,
                paused,
                archived,
                returned,
                parent_id,
                delivery_id,
                delivery_revision,
                decision_id,
                version,
                reason,
                removed,
            )) => {
                let mut stmt = db
                    .prepare("SELECT goal_id FROM project_task_goals WHERE task_id = ?1 ORDER BY goal_id")
                    .map_err(db_err)?;
                let goal_ids: Vec<String> = stmt
                    .query_map([id], |r| r.get(0))
                    .map_err(db_err)?
                    .collect::<Result<_, _>>()
                    .map_err(db_err)?;
                Ok(Some(TaskRow {
                    task: Task {
                        id: id.to_string(),
                        title,
                        revision,
                        phase,
                        criteria,
                        review_required: review_required != 0,
                        paused: paused != 0,
                        archived: archived != 0,
                        parent_id,
                        goal_ids,
                        delivery_id,
                        decision_id,
                        version,
                        reason,
                    },
                    returned: returned != 0,
                    delivery_revision,
                    removed: removed != 0,
                }))
            }
        }
    }

    fn live_project(db: &Connection, id: &str) -> PortResult<Project> {
        match Self::load_project(db, id)? {
            Some(row) if !row.removed => Ok(row.project),
            _ => Err(Failure::Denied),
        }
    }

    fn live_task(db: &Connection, id: &str) -> PortResult<TaskRow> {
        match Self::load_task(db, id)? {
            Some(row) if !row.removed => Ok(row),
            _ => Err(Failure::Denied),
        }
    }

    fn link_pair(
        db: &Connection,
        task: &str,
        kind: &str,
        id: &str,
    ) -> PortResult<(Option<String>, i64)> {
        let row = db
            .query_row(
                "SELECT mark, revision FROM project_task_links
                 WHERE task_id = ?1 AND target_kind = ?2 AND target_id = ?3",
                rusqlite::params![task, kind, id],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        Ok(row.unwrap_or((None, 0)))
    }

    fn check_mark_known(mark: &Option<String>) -> PortResult<()> {
        if let Some(mark) = mark {
            if mark != MARK_RELATED && mark != MARK_ASSIGNED {
                return Err(Failure::Unsupported(format!("不可解释的负责标记 {mark}")));
            }
        }
        Ok(())
    }

    fn bump_project(db: &Connection, id: &str, revision: i64) -> PortResult<()> {
        db.execute(
            "UPDATE project_projects SET revision = ?2 WHERE id = ?1",
            rusqlite::params![id, revision],
        )
        .map_err(db_err)?;
        Ok(())
    }

    fn save_task(db: &Connection, row: &TaskRow) -> PortResult<()> {
        let t = &row.task;
        db.execute(
            "UPDATE project_tasks SET title=?2, revision=?3, phase=?4, criteria=?5, review_required=?6,
                    paused=?7, archived=?8, returned=?9, parent_id=?10, delivery_id=?11,
                    delivery_revision=?12, decision_id=?13, version=?14, reason=?15
             WHERE id=?1",
            rusqlite::params![
                t.id,
                t.title,
                t.revision,
                t.phase,
                t.criteria,
                t.review_required as i64,
                t.paused as i64,
                t.archived as i64,
                row.returned as i64,
                t.parent_id,
                t.delivery_id,
                row.delivery_revision,
                t.decision_id,
                t.version,
                t.reason,
            ],
        )
        .map_err(db_err)?;
        Ok(())
    }

    // ---- 事件 --------------------------------------------------------

    fn emit(
        db: &Connection,
        kind: &str,
        object_id: &str,
        revision: i64,
        payload: &impl Serialize,
    ) -> PortResult<()> {
        let event_id = store::next_id(db, "evt").map_err(db_err)?;
        let mut payload = serde_json::to_value(payload).map_err(db_err)?;
        payload["eventId"] = serde_json::Value::from(event_id.clone());
        db.execute(
            "INSERT INTO project_events(event_id, kind, object_id, revision, payload)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                event_id,
                kind,
                object_id,
                revision,
                serde_json::to_string(&payload).map_err(db_err)?
            ],
        )
        .map_err(db_err)?;
        Ok(())
    }

    fn emit_project(
        db: &Connection,
        project_id: &str,
        revision: i64,
        intent: &str,
    ) -> PortResult<()> {
        Self::emit(
            db,
            "ProjectChanged",
            project_id,
            revision,
            &ProjectChanged {
                event_id: String::new(),
                project_id: project_id.to_string(),
                revision,
                intent: intent.to_string(),
            },
        )
    }

    fn emit_task(db: &Connection, task_id: &str, revision: i64, intent: &str) -> PortResult<()> {
        Self::emit(
            db,
            "TaskChanged",
            task_id,
            revision,
            &TaskChanged {
                event_id: String::new(),
                task_id: task_id.to_string(),
                revision,
                intent: intent.to_string(),
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_link(
        db: &Connection,
        task_id: &str,
        kind: &str,
        id: &str,
        revision: i64,
        linked: bool,
        mark: Option<&str>,
        change_id: &str,
        actor: &str,
        at: &str,
    ) -> PortResult<()> {
        let event_id = store::next_id(db, "evt").map_err(db_err)?;
        let event = TaskLinkChanged {
            event_id: event_id.clone(),
            task_id: task_id.to_string(),
            target_kind: kind.to_string(),
            target_id: id.to_string(),
            revision,
            linked,
            mark: mark.map(str::to_string),
            change_id: change_id.to_string(),
            actor_id: actor.to_string(),
            at: at.to_string(),
        };
        db.execute(
            "INSERT INTO project_task_link_history(task_id, target_kind, target_id, revision, linked,
                    mark, actor_id, at, change_id, event_id)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                task_id,
                kind,
                id,
                revision,
                linked as i64,
                mark,
                actor,
                at,
                change_id,
                event_id
            ],
        )
        .map_err(db_err)?;
        db.execute(
            "INSERT INTO project_events(event_id, kind, object_id, revision, payload)
             VALUES(?1, 'TaskLinkChanged', ?2, ?3, ?4)",
            rusqlite::params![
                event_id,
                task_id,
                revision,
                serde_json::to_string(&event).map_err(db_err)?
            ],
        )
        .map_err(db_err)?;
        Ok(())
    }

    /// 本域已提交事件（供 #73 投影与本模块测试；按提交序升序）。
    pub fn events(&self) -> PortResult<Vec<StoredEvent>> {
        let mut stmt = self
            .db
            .prepare(
                "SELECT seq, kind, object_id, revision, payload FROM project_events ORDER BY seq",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .map_err(db_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_err)?;
        rows.into_iter()
            .map(|(seq, kind, object_id, revision, payload)| {
                Ok(StoredEvent {
                    seq,
                    kind,
                    object_id,
                    revision,
                    payload: serde_json::from_str(&payload).map_err(db_err)?,
                })
            })
            .collect()
    }

    // ---- 去重台账 ----------------------------------------------------

    /// 权限核对通过后调用：同号同内容返回首次提交结果，同号换内容报 reused。
    fn dedup_lookup(
        db: &Connection,
        actor: &str,
        action: &str,
        request_id: &str,
        frozen: &str,
    ) -> PortResult<Option<String>> {
        let row = db
            .query_row(
                "SELECT action, frozen, result FROM project_requests
                 WHERE actor = ?1 AND request_id = ?2",
                rusqlite::params![actor, request_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(db_err)?;
        match row {
            None => Ok(None),
            Some((stored_action, stored_frozen, result)) => {
                if stored_action == action && stored_frozen == frozen {
                    Ok(Some(result))
                } else {
                    Err(Failure::Reused(format!(
                        "请求号 {request_id} 已用于其他内容"
                    )))
                }
            }
        }
    }

    fn dedup_record(
        db: &Connection,
        actor: &str,
        action: &str,
        request_id: &str,
        frozen: &str,
        result: &str,
    ) -> PortResult<()> {
        db.execute(
            "INSERT INTO project_requests(actor, request_id, action, frozen, result)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![actor, request_id, action, frozen, result],
        )
        .map_err(db_err)?;
        Ok(())
    }

    /// 写动作骨架：冻结输入 → 单事务 → 去重 → 执行 → 记录结果 → 提交。
    fn write<R, F>(
        &self,
        actor: &str,
        action: &str,
        request: &impl Serialize,
        run: F,
    ) -> PortResult<R>
    where
        R: Serialize + DeserializeOwned,
        F: FnOnce(&Connection) -> PortResult<R>,
    {
        let request_id = serde_json::to_value(request).map_err(db_err)?["requestId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        check_id(&request_id, "requestId")?;
        let frozen = serde_json::to_string(request).map_err(db_err)?;
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let outcome = (|| {
            if let Some(result) = Self::dedup_lookup(&tx, actor, action, &request_id, &frozen)? {
                return serde_json::from_str(&result).map_err(db_err);
            }
            let result = run(&tx)?;
            Self::dedup_record(
                &tx,
                actor,
                action,
                &request_id,
                &frozen,
                &serde_json::to_string(&result).map_err(db_err)?,
            )?;
            Ok(result)
        })();
        match outcome {
            Ok(result) => {
                tx.commit().map_err(db_err)?;
                Ok(result)
            }
            Err(failure) => Err(failure),
        }
    }

    // ---- 01 轻量项目与来源 -------------------------------------------

    pub fn read_project(&self, req: &ReadProject) -> PortResult<Vec<ProjectView>> {
        let project_id = req
            .project_id
            .as_deref()
            .map(|s| store::trim_owned(s))
            .filter(|s| !s.is_empty());
        let name = req
            .name
            .as_deref()
            .map(|s| store::trim_owned(s))
            .filter(|s| !s.is_empty());
        let mut sql = "SELECT id FROM project_projects WHERE removed = 0".to_string();
        let mut params: Vec<String> = Vec::new();
        if let Some(id) = &project_id {
            params.push(id.clone());
            sql.push_str(&format!(" AND id = ?{}", params.len()));
        }
        if let Some(name) = &name {
            params.push(name.clone());
            sql.push_str(&format!(" AND name = ?{}", params.len()));
        }
        if !req.include_archived {
            sql.push_str(" AND archived = 0");
        }
        sql.push_str(" ORDER BY id");
        let mut stmt = self.db.prepare(&sql).map_err(db_err)?;
        let ids: Vec<String> = stmt
            .query_map(rusqlite::params_from_iter(params.iter()), |r| r.get(0))
            .map_err(db_err)?
            .collect::<Result<_, _>>()
            .map_err(db_err)?;
        if project_id.is_some() && ids.is_empty() {
            // 无权与目标不存在不提供可区分的细节。
            return Err(Failure::Denied);
        }
        let mut views = Vec::new();
        for id in &ids {
            let row = Self::load_project(&self.db, id)?.expect("listed project");
            let mut stmt = self
                .db
                .prepare(
                    "SELECT target_kind, target_id, revision FROM project_links
                     WHERE project_id = ?1 AND linked = 1
                     ORDER BY target_kind, target_id",
                )
                .map_err(db_err)?;
            let links: Vec<ProjectLink> = stmt
                .query_map([id], |r| {
                    Ok(ProjectLink {
                        project_id: id.clone(),
                        target_kind: r.get(0)?,
                        target_id: r.get(1)?,
                        revision: r.get(2)?,
                    })
                })
                .map_err(db_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(db_err)?
                .into_iter()
                .filter(|l| {
                    !LINK_ENDPOINT_KINDS.contains(&l.target_kind.as_str())
                        || self.access.visible(&l.target_kind, &l.target_id)
                })
                .collect();
            views.push(ProjectView {
                project: row.project,
                links,
            });
        }
        // 重名返回候选供本人按稳定引用选择；未选择时不执行写入。
        if name.is_some() && project_id.is_none() && views.len() > 1 {
            return Err(Failure::Ambiguous(
                views.into_iter().map(|v| v.project).collect(),
            ));
        }
        Ok(views)
    }

    pub fn create_project(&self, actor: &str, req: &CreateProject) -> PortResult<Project> {
        let name = check_id(&req.name, "name")?;
        if req.source_id.is_some() != req.source_revision.is_some() {
            return invalid("sourceId 与 sourceRevision 须成对传");
        }
        if let Some(revision) = req.source_revision {
            check_revision(revision, "sourceRevision")?;
        }
        let source = req
            .source_id
            .as_deref()
            .map(|s| check_id(s, "sourceId"))
            .transpose()?;
        self.write(actor, "CreateProject", req, |tx| {
            if let Some(source_id) = &source {
                // 来源由 06/#68 核实；失联或状态不可用时拒绝，不暗建空项目。
                let fact = self
                    .catalog
                    .target("Source", source_id)
                    .ok_or(Failure::Denied)?;
                if fact.revision != req.source_revision.unwrap_or_default() {
                    return conflict("来源修订已变化");
                }
                if fact.state != "available" {
                    return Err(Failure::Unavailable("来源当前不可核实".to_string()));
                }
            }
            let id = store::next_id(tx, "prj").map_err(db_err)?;
            tx.execute(
                "INSERT INTO project_projects(id, name, revision, archived, removed)
                 VALUES(?1, ?2, 1, 0, 0)",
                rusqlite::params![id, name],
            )
            .map_err(db_err)?;
            if let Some(source_id) = &source {
                tx.execute(
                    "INSERT INTO project_links(project_id, target_kind, target_id, linked, revision)
                     VALUES(?1, 'Source', ?2, 1, 1)",
                    rusqlite::params![id, source_id],
                )
                .map_err(db_err)?;
            }
            Self::emit_project(tx, &id, 1, "create")?;
            Ok(Project {
                id,
                name,
                revision: 1,
                archived: false,
            })
        })
    }

    pub fn change_project(&self, actor: &str, req: &ChangeProject) -> PortResult<Project> {
        let project_id = check_id(&req.project_id, "projectId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        let intent = req.intent.as_str();
        match intent {
            "rename" => {
                let name = req
                    .name
                    .as_deref()
                    .ok_or_else(|| Failure::Invalid("改名需要 name".to_string()))?;
                check_id(name, "name")?;
            }
            "archive" | "restore" => {
                if req.name.is_some() {
                    return invalid("归档或恢复不接受 name");
                }
            }
            _ => return invalid(format!("未知 intent {intent}")),
        }
        self.write(actor, "ChangeProject", req, |tx| {
            let current = Self::live_project(tx, &project_id)?;
            if current.revision != req.expected_revision {
                return conflict("项目修订已变化");
            }
            let mut next = current.clone();
            let mut changed = true;
            match intent {
                "rename" => {
                    let name = store::trim_owned(req.name.as_deref().unwrap_or_default());
                    if name == current.name {
                        changed = false;
                    } else {
                        next.name = name;
                    }
                }
                "archive" => {
                    if current.archived {
                        changed = false;
                    } else {
                        next.archived = true;
                    }
                }
                "restore" => {
                    if !current.archived {
                        changed = false;
                    } else {
                        next.archived = false;
                    }
                }
                _ => unreachable!(),
            }
            if changed {
                next.revision += 1;
                tx.execute(
                    "UPDATE project_projects SET name = ?2, revision = ?3, archived = ?4 WHERE id = ?1",
                    rusqlite::params![next.id, next.name, next.revision, next.archived as i64],
                )
                .map_err(db_err)?;
                Self::emit_project(tx, &next.id, next.revision, intent)?;
            }
            Ok(next)
        })
    }

    pub fn set_project_link(&self, actor: &str, req: &SetProjectLink) -> PortResult<LinkWrite> {
        let project_id = check_id(&req.project_id, "projectId")?;
        let target_id = check_id(&req.target_id, "targetId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        check_revision(req.target_revision, "targetRevision")?;
        let kind = req.target_kind.as_str();
        if !PROJECT_TARGET_KINDS.contains(&kind) {
            // User/Bot × Project 由协调域 SetParticipation 唯一维护。
            return invalid(format!("SetProjectLink 只写 Chat/Task/Source，收到 {kind}"));
        }
        // 权限核对先于去重：撤权后重放不得披露原结果。
        match kind {
            "Task" => {
                Self::live_task(&self.db, &target_id)?;
            }
            _ => {
                self.catalog
                    .target(kind, &target_id)
                    .ok_or(Failure::Denied)?;
            }
        }
        self.write(actor, "SetProjectLink", req, |tx| {
            let project = Self::live_project(tx, &project_id)?;
            if project.revision != req.expected_revision {
                return conflict("项目修订已变化");
            }
            match kind {
                "Task" => {
                    let target = Self::live_task(tx, &target_id)?;
                    if target.task.revision != req.target_revision {
                        return conflict("目标修订已变化");
                    }
                }
                _ => {
                    let fact = self
                        .catalog
                        .target(kind, &target_id)
                        .ok_or(Failure::Denied)?;
                    if fact.revision != req.target_revision {
                        return conflict("目标修订已变化");
                    }
                    if req.linked && kind == "Source" && fact.state != "available" {
                        return Err(Failure::Unavailable("来源当前不可核实".to_string()));
                    }
                }
            }
            let current: Option<i64> = tx
                .query_row(
                    "SELECT linked FROM project_links
                     WHERE project_id = ?1 AND target_kind = ?2 AND target_id = ?3",
                    rusqlite::params![project_id, kind, target_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err)?;
            let linked_now = current.map(|v| v != 0).unwrap_or(false);
            if linked_now == req.linked {
                // 同值无新业务事件；解除后同请求重放由去重拦截，不复活。
                return Ok(LinkWrite {
                    container_revision: project.revision,
                    changed: false,
                });
            }
            let revision = project.revision + 1;
            tx.execute(
                "INSERT INTO project_links(project_id, target_kind, target_id, linked, revision)
                 VALUES(?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(project_id, target_kind, target_id)
                 DO UPDATE SET linked = ?4, revision = ?5",
                rusqlite::params![project_id, kind, target_id, req.linked as i64, revision],
            )
            .map_err(db_err)?;
            Self::bump_project(tx, &project_id, revision)?;
            Self::emit_project(
                tx,
                &project_id,
                revision,
                if req.linked { "link" } else { "unlink" },
            )?;
            Ok(LinkWrite {
                container_revision: revision,
                changed: true,
            })
        })
    }

    // ---- 02 目标、阶段和等待 -----------------------------------------

    fn task_view(&self, row: TaskRow) -> PortResult<TaskView> {
        let id = &row.task.id;
        let mut stmt = self
            .db
            .prepare(
                "SELECT id FROM project_tasks WHERE parent_id = ?1 AND removed = 0 ORDER BY id",
            )
            .map_err(db_err)?;
        let children: Vec<String> = stmt
            .query_map([id], |r| r.get(0))
            .map_err(db_err)?
            .collect::<Result<_, _>>()
            .map_err(db_err)?;
        let mut stmt = self
            .db
            .prepare(
                "SELECT prerequisite_id, scope, condition, revision FROM project_task_dependencies
                 WHERE task_id = ?1 AND linked = 1 ORDER BY prerequisite_id, scope",
            )
            .map_err(db_err)?;
        let dependencies: Vec<TaskDependency> = stmt
            .query_map([id], |r| {
                Ok(TaskDependency {
                    task_id: id.clone(),
                    prerequisite_id: r.get(0)?,
                    scope: r.get(1)?,
                    condition: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    revision: r.get(3)?,
                })
            })
            .map_err(db_err)?
            .collect::<Result<_, _>>()
            .map_err(db_err)?;
        let mut waiting = Vec::new();
        for dep in &dependencies {
            let prereq = Self::load_task(&self.db, &dep.prerequisite_id)?;
            let done = prereq
                .as_ref()
                .map(|p| p.task.phase == PHASE_COMPLETED)
                .unwrap_or(false);
            if !done {
                waiting.push(Waiting {
                    task_id: id.clone(),
                    scope: dep.scope.clone(),
                    prerequisite_id: dep.prerequisite_id.clone(),
                });
            }
        }
        Ok(TaskView {
            task: row.task,
            children,
            dependencies,
            waiting,
        })
    }

    pub fn read_task(&self, req: &ReadTask) -> PortResult<Vec<TaskView>> {
        let task_id = req
            .task_id
            .as_deref()
            .map(|s| store::trim_owned(s))
            .filter(|s| !s.is_empty());
        let goal_id = req
            .goal_id
            .as_deref()
            .map(|s| store::trim_owned(s))
            .filter(|s| !s.is_empty());
        if let Some(id) = &task_id {
            let row = Self::live_task(&self.db, id)?;
            if let Some(goal) = &goal_id {
                if !row.task.goal_ids.contains(goal) {
                    return Ok(vec![]);
                }
            }
            if row.task.archived && !req.include_archived {
                return Ok(vec![]);
            }
            return Ok(vec![self.task_view(row)?]);
        }
        let mut sql = "SELECT id FROM project_tasks WHERE removed = 0".to_string();
        let mut params: Vec<String> = Vec::new();
        if let Some(goal) = &goal_id {
            params.push(goal.clone());
            sql.push_str(&format!(
                " AND id IN (SELECT task_id FROM project_task_goals WHERE goal_id = ?{})",
                params.len()
            ));
        }
        if !req.include_archived {
            sql.push_str(" AND archived = 0");
        }
        sql.push_str(" ORDER BY id");
        let mut stmt = self.db.prepare(&sql).map_err(db_err)?;
        let ids: Vec<String> = stmt
            .query_map(rusqlite::params_from_iter(params.iter()), |r| r.get(0))
            .map_err(db_err)?
            .collect::<Result<_, _>>()
            .map_err(db_err)?;
        ids.into_iter()
            .map(|id| {
                let row = Self::load_task(&self.db, &id)?.expect("listed task");
                self.task_view(row)
            })
            .collect()
    }

    pub fn create_goal(&self, actor: &str, req: &CreateGoal) -> PortResult<Goal> {
        let outcome = check_id(&req.outcome, "outcome")?;
        self.write(actor, "CreateGoal", req, |tx| {
            let id = store::next_id(tx, "goal").map_err(db_err)?;
            tx.execute(
                "INSERT INTO project_goals(id, outcome, revision) VALUES(?1, ?2, 1)",
                rusqlite::params![id, outcome],
            )
            .map_err(db_err)?;
            Self::emit(
                tx,
                "GoalCreated",
                &id,
                1,
                &handoff::api::project::GoalCreated {
                    event_id: String::new(),
                    goal_id: id.clone(),
                    revision: 1,
                },
            )?;
            Ok(Goal {
                id,
                outcome,
                revision: 1,
            })
        })
    }

    pub fn create_task(&self, actor: &str, req: &CreateTask) -> PortResult<Task> {
        let title = check_id(&req.title, "title")?;
        let criteria = check_id(&req.criteria, "criteria")?;
        if req.parent_id.is_some() != req.parent_revision.is_some() {
            return invalid("parentId 与 parentRevision 须成对传");
        }
        if let Some(revision) = req.parent_revision {
            check_revision(revision, "parentRevision")?;
        }
        let mut goal_ids: Vec<String> = Vec::new();
        for goal in &req.goal_ids {
            let goal = check_id(goal, "goalIds")?;
            if !goal_ids.contains(&goal) {
                goal_ids.push(goal);
            }
        }
        let parent_id = req
            .parent_id
            .as_deref()
            .map(|s| check_id(s, "parentId"))
            .transpose()?;
        self.write(actor, "CreateTask", req, |tx| {
            for goal in &goal_ids {
                let exists: Option<i64> = tx
                    .query_row(
                        "SELECT revision FROM project_goals WHERE id = ?1",
                        [goal],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(db_err)?;
                if exists.is_none() {
                    return Err(Failure::TargetMissing(format!("目标 {goal} 不存在")));
                }
            }
            let mut parent_revision = None;
            if let Some(parent_id) = &parent_id {
                let parent = Self::live_task(tx, parent_id)?;
                if parent.task.revision != req.parent_revision.unwrap_or_default() {
                    return conflict("父项修订已变化");
                }
                parent_revision = Some(parent.task.revision + 1);
            }
            let id = store::next_id(tx, "task").map_err(db_err)?;
            tx.execute(
                "INSERT INTO project_tasks(id, title, revision, phase, criteria, review_required,
                        paused, archived, returned, parent_id)
                 VALUES(?1, ?2, 1, ?3, ?4, ?5, 0, 0, 0, ?6)",
                rusqlite::params![
                    id,
                    title,
                    PHASE_PENDING,
                    criteria,
                    req.review_required as i64,
                    parent_id
                ],
            )
            .map_err(db_err)?;
            for goal in &goal_ids {
                tx.execute(
                    "INSERT INTO project_task_goals(task_id, goal_id) VALUES(?1, ?2)",
                    rusqlite::params![id, goal],
                )
                .map_err(db_err)?;
            }
            if let (Some(parent_id), Some(revision)) = (&parent_id, parent_revision) {
                // 拆分：同事务核实父项并更新其树修订。
                tx.execute(
                    "UPDATE project_tasks SET revision = ?2 WHERE id = ?1",
                    rusqlite::params![parent_id, revision],
                )
                .map_err(db_err)?;
                Self::emit_task(tx, parent_id, revision, "split")?;
            }
            Self::emit_task(tx, &id, 1, "create")?;
            let row = Self::load_task(tx, &id)?.expect("created task");
            Ok(row.task)
        })
    }

    pub fn set_task_dependency(&self, actor: &str, req: &SetTaskDependency) -> PortResult<Task> {
        let task_id = check_id(&req.task_id, "taskId")?;
        let prerequisite_id = check_id(&req.prerequisite_id, "prerequisiteId")?;
        let scope = check_id(&req.scope, "scope")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        check_revision(req.prerequisite_revision, "prerequisiteRevision")?;
        if task_id == prerequisite_id {
            return Err(Failure::Cycle("自我依赖".to_string()));
        }
        if req.linked {
            match req.condition.as_deref() {
                Some(condition) if store::non_empty(condition) => {}
                _ => return invalid("新增前置需要 condition"),
            }
        } else if req.condition.is_some() {
            return invalid("解除前置必须省略 condition");
        }
        self.write(actor, "SetTaskDependency", req, |tx| {
            let task = Self::live_task(tx, &task_id)?;
            if task.task.revision != req.expected_revision {
                return conflict("任务修订已变化");
            }
            let prerequisite = Self::live_task(tx, &prerequisite_id)?;
            if prerequisite.task.revision != req.prerequisite_revision {
                return conflict("前置修订已变化");
            }
            let current: Option<(i64, Option<String>, i64)> = tx
                .query_row(
                    "SELECT linked, condition, revision FROM project_task_dependencies
                     WHERE task_id = ?1 AND prerequisite_id = ?2 AND scope = ?3",
                    rusqlite::params![task_id, prerequisite_id, scope],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(db_err)?;
            let linked_now = current.as_ref().map(|(l, _, _)| *l != 0).unwrap_or(false);
            if linked_now == req.linked {
                return Ok(task.task);
            }
            if req.linked {
                // 单写事务检查整张前置图（含不可见路径）：新边
                // task→prerequisite 若使 prerequisite 可达 task 即成环。
                let mut stack = vec![prerequisite_id.clone()];
                let mut seen = std::collections::HashSet::new();
                while let Some(node) = stack.pop() {
                    if node == task_id {
                        return Err(Failure::Cycle("前置成环".to_string()));
                    }
                    if seen.insert(node.clone()) {
                        let mut stmt = tx
                            .prepare(
                                "SELECT prerequisite_id FROM project_task_dependencies
                                 WHERE task_id = ?1 AND linked = 1",
                            )
                            .map_err(db_err)?;
                        let next: Vec<String> = stmt
                            .query_map([&node], |r| r.get(0))
                            .map_err(db_err)?
                            .collect::<Result<_, _>>()
                            .map_err(db_err)?;
                        stack.extend(next);
                    }
                }
            }
            let revision = task.task.revision + 1;
            tx.execute(
                "INSERT INTO project_task_dependencies(task_id, prerequisite_id, scope, linked, condition, revision)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(task_id, prerequisite_id, scope)
                 DO UPDATE SET linked = ?4, condition = ?5, revision = ?6",
                rusqlite::params![
                    task_id,
                    prerequisite_id,
                    scope,
                    req.linked as i64,
                    if req.linked {
                        req.condition.clone()
                    } else {
                        None
                    },
                    revision
                ],
            )
            .map_err(db_err)?;
            let mut next = Self::load_task(tx, &task_id)?.expect("dependency task");
            next.task.revision = revision;
            Self::save_task(tx, &next)?;
            Self::emit_task(tx, &task_id, revision, "dependency")?;
            Ok(next.task)
        })
    }

    fn verify_delivery(
        &self,
        task_id: &str,
        delivery_id: &str,
        version: &str,
        revision: i64,
    ) -> PortResult<DeliveryFact> {
        let fact = port_outcome(
            self.delivery.check_delivery(&DeliveryQuery {
                delivery_id: delivery_id.to_string(),
                task_id: task_id.to_string(),
                version: version.to_string(),
                delivery_revision: revision,
            }),
            "缺交付提供方",
        )?;
        if fact.version != version {
            return basis("交付版本不匹配");
        }
        if !fact.task_ids.iter().any(|t| t == task_id) {
            return basis("交付不含该任务");
        }
        if fact.revision != revision {
            return basis("交付修订不匹配");
        }
        Ok(fact)
    }

    pub fn change_task(&self, actor: &str, req: &ChangeTask) -> PortResult<Task> {
        let task_id = check_id(&req.task_id, "taskId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        let intent = req.intent.as_str();
        const INTENTS: [&str; 10] = [
            "start", "pause", "resume", "submit", "return", "complete", "cancel", "reopen",
            "archive", "restore",
        ];
        if !INTENTS.contains(&intent) {
            return invalid(format!("未知 intent {intent}"));
        }
        if req.basis_revision.is_some() && req.basis_id.is_none() {
            return invalid("依据引用与修订成对传");
        }
        self.write(actor, "ChangeTask", req, |tx| {
            let row = Self::live_task(tx, &task_id)?;
            if row.task.revision != req.expected_revision {
                return conflict("任务修订已变化");
            }
            let mut row = row;
            let phase = row.task.phase.clone();
            let mut changed = true;
            match intent {
                "archive" | "restore" => {
                    if req.reason.is_some() || req.basis_id.is_some() || req.version.is_some() {
                        return invalid("归档或恢复不接受额外字段");
                    }
                    let archived = intent == "archive";
                    if row.task.archived == archived {
                        changed = false;
                    } else {
                        row.task.archived = archived;
                    }
                }
                "cancel" => {
                    if req.basis_id.is_some() || req.version.is_some() {
                        return invalid("取消不接受依据字段");
                    }
                    if !matches!(phase.as_str(), PHASE_PENDING | PHASE_ACTIVE | PHASE_REVIEW) {
                        return invalid("当前阶段不能取消");
                    }
                    let reason = req.reason.as_deref().map(store::trim_owned);
                    match reason {
                        Some(reason) if !reason.is_empty() => {
                            row.task.phase = PHASE_CANCELLED.to_string();
                            row.task.paused = false;
                            row.task.reason = Some(reason);
                        }
                        _ => return basis("取消须明确原因"),
                    }
                }
                "reopen" => {
                    if req.reason.is_some() || req.basis_id.is_some() || req.version.is_some() {
                        return invalid("重开不接受额外字段");
                    }
                    if !matches!(phase.as_str(), PHASE_CANCELLED | PHASE_COMPLETED) {
                        return invalid("仅已完成或已取消可重开");
                    }
                    // 显式重开：清除当前依据与暂停位，保留历史及归档位。
                    row.task.phase = PHASE_PENDING.to_string();
                    row.task.paused = false;
                    row.task.version = None;
                    row.task.delivery_id = None;
                    row.task.decision_id = None;
                    row.task.reason = None;
                    row.delivery_revision = None;
                    row.returned = false;
                }
                "pause" | "resume" => {
                    if req.basis_id.is_some() || req.version.is_some() {
                        return invalid("暂停或恢复不接受依据字段");
                    }
                    if intent == "resume" && req.reason.is_some() {
                        return invalid("恢复不接受 reason");
                    }
                    if !matches!(phase.as_str(), PHASE_PENDING | PHASE_ACTIVE | PHASE_REVIEW) {
                        return invalid("当前阶段不能暂停或恢复");
                    }
                    if intent == "pause" {
                        let reason = req.reason.as_deref().map(store::trim_owned);
                        match reason {
                            Some(reason) if !reason.is_empty() => {
                                if row.task.paused {
                                    changed = false;
                                } else {
                                    row.task.paused = true;
                                    row.task.reason = Some(reason);
                                }
                            }
                            _ => return invalid("暂停须 reason"),
                        }
                    } else if !row.task.paused {
                        changed = false;
                    } else {
                        row.task.paused = false;
                    }
                }
                _ => {
                    if row.task.paused {
                        return Err(Failure::Paused);
                    }
                    match intent {
                        "start" => {
                            if req.version.is_some() || req.reason.is_some() {
                                return invalid("接手不接受 version 或 reason");
                            }
                            let from_returned_review = phase == PHASE_REVIEW && row.returned;
                            if phase != PHASE_PENDING && !from_returned_review {
                                return invalid("当前阶段不能接手");
                            }
                            let basis_id = req.basis_id.as_deref().map(store::trim_owned);
                            match (basis_id, req.basis_revision) {
                                (Some(id), Some(revision)) if !id.is_empty() => {
                                    check_revision(revision, "basisRevision")?;
                                }
                                _ => return basis("缺实际开始或明确接手依据"),
                            }
                            // 新一轮接手清空上一轮当前依据。
                            row.task.phase = PHASE_ACTIVE.to_string();
                            row.task.version = None;
                            row.task.delivery_id = None;
                            row.task.decision_id = None;
                            row.task.reason = None;
                            row.delivery_revision = None;
                            row.returned = false;
                        }
                        "submit" => {
                            if req.reason.is_some() {
                                return invalid("提交不接受 reason");
                            }
                            if phase != PHASE_ACTIVE {
                                return invalid("仅进行中可提交验收");
                            }
                            let delivery_id = req.basis_id.as_deref().map(store::trim_owned);
                            let version = req.version.as_deref().map(store::trim_owned);
                            match (delivery_id, version, req.basis_revision) {
                                (Some(d), Some(v), Some(r)) if !d.is_empty() && !v.is_empty() => {
                                    check_revision(r, "basisRevision")?;
                                    self.verify_delivery(&task_id, &d, &v, r)?;
                                    row.task.phase = PHASE_REVIEW.to_string();
                                    row.task.delivery_id = Some(d);
                                    row.task.version = Some(v);
                                    row.delivery_revision = Some(r);
                                }
                                _ => return basis("提交须带交付引用、版本与修订"),
                            }
                        }
                        "return" => {
                            if req.version.is_some() {
                                return invalid("退回不接受 version");
                            }
                            if phase != PHASE_REVIEW {
                                return invalid("仅待验收可退回");
                            }
                            if row.returned {
                                return basis("本轮已退回，等重新接手");
                            }
                            let decision_id = req.basis_id.as_deref().map(store::trim_owned);
                            let reason = req.reason.as_deref().map(store::trim_owned);
                            match (decision_id, reason) {
                                (Some(d), Some(r)) if !d.is_empty() && !r.is_empty() => {
                                    let delivery_id =
                                        row.task.delivery_id.clone().ok_or_else(|| {
                                            Failure::Basis("缺交付引用".to_string())
                                        })?;
                                    let version =
                                        row.task.version.clone().ok_or_else(|| {
                                            Failure::Basis("缺交付版本".to_string())
                                        })?;
                                    let fact = port_outcome(
                                        self.delivery.check_return(&ReturnQuery {
                                            decision_id: d.clone(),
                                            delivery_id,
                                            task_id: task_id.clone(),
                                            version,
                                        }),
                                        "缺决定提供方",
                                    )?;
                                    if !fact.returned {
                                        return basis("决定不是有效退回");
                                    }
                                    row.returned = true;
                                    row.task.decision_id = Some(d);
                                    row.task.reason = Some(r);
                                }
                                _ => return basis("退回须带生效决定与原因"),
                            }
                        }
                        "complete" => {
                            if req.reason.is_some() {
                                return invalid("完成不接受 reason");
                            }
                            if row.task.review_required {
                                if req.basis_id.is_some() || req.version.is_some() {
                                    return invalid("需验收任务的完成依据以登记交付为准");
                                }
                                if phase != PHASE_REVIEW {
                                    return invalid("需验收任务仅在待验收可完成");
                                }
                                if row.returned {
                                    return basis("已退回，等重新接手");
                                }
                                let delivery_id = row
                                    .task
                                    .delivery_id
                                    .clone()
                                    .ok_or_else(|| Failure::Basis("缺交付引用".to_string()))?;
                                let version = row
                                    .task
                                    .version
                                    .clone()
                                    .ok_or_else(|| Failure::Basis("缺交付版本".to_string()))?;
                                let delivery_revision = row
                                    .delivery_revision
                                    .ok_or_else(|| Failure::Basis("缺交付修订".to_string()))?;
                                // F 行：核对交付、对象、版本、标准、有效决定及各自修订。
                                let fact = port_outcome(
                                    self.delivery.check_acceptance(&AcceptanceQuery {
                                        delivery_id,
                                        task_id: task_id.clone(),
                                        version,
                                        criteria: row.task.criteria.clone(),
                                    }),
                                    "缺验收提供方",
                                )?;
                                if fact.delivery_revision != delivery_revision {
                                    return basis("交付修订已变化");
                                }
                                if fact.decisions.is_empty()
                                    || !fact.decisions.iter().all(|d| d.accepted)
                                {
                                    return basis("必需判断未全部有效验收");
                                }
                                row.task.phase = PHASE_COMPLETED.to_string();
                            } else {
                                match phase.as_str() {
                                    PHASE_ACTIVE => {
                                        // 无需人工验收：以事先约定且经核实的完成依据直接结束。
                                        let delivery_id =
                                            req.basis_id.as_deref().map(store::trim_owned);
                                        let version = req.version.as_deref().map(store::trim_owned);
                                        match (delivery_id, version, req.basis_revision) {
                                            (Some(d), Some(v), Some(r))
                                                if !d.is_empty() && !v.is_empty() =>
                                            {
                                                check_revision(r, "basisRevision")?;
                                                self.verify_delivery(&task_id, &d, &v, r)?;
                                                row.task.delivery_id = Some(d);
                                                row.task.version = Some(v);
                                                row.delivery_revision = Some(r);
                                            }
                                            _ => return basis("完成须带事先约定且经核实的依据"),
                                        }
                                    }
                                    PHASE_REVIEW => {
                                        if req.basis_id.is_some() || req.version.is_some() {
                                            return invalid("完成依据以登记交付为准");
                                        }
                                        if row.returned {
                                            return basis("已退回，等重新接手");
                                        }
                                        let d = row.task.delivery_id.clone().ok_or_else(|| {
                                            Failure::Basis("缺交付引用".to_string())
                                        })?;
                                        let v = row.task.version.clone().ok_or_else(|| {
                                            Failure::Basis("缺交付版本".to_string())
                                        })?;
                                        let r = row.delivery_revision.ok_or_else(|| {
                                            Failure::Basis("缺交付修订".to_string())
                                        })?;
                                        self.verify_delivery(&task_id, &d, &v, r)?;
                                    }
                                    _ => return invalid("当前阶段不能完成"),
                                }
                                row.task.phase = PHASE_COMPLETED.to_string();
                            }
                        }
                        _ => unreachable!(),
                    }
                }
            }
            if !changed {
                return Ok(row.task);
            }
            row.task.revision += 1;
            Self::save_task(tx, &row)?;
            Self::emit_task(tx, &task_id, row.task.revision, intent)?;
            Ok(row.task)
        })
    }

    // ---- 07 任务与对话、人员之间的双向查改 -----------------------------

    fn check_endpoint(&self, kind: &str, id: &str) -> PortResult<()> {
        if !self.access.visible(kind, id) || !self.access.writable(kind, id) {
            return Err(Failure::Denied);
        }
        Ok(())
    }

    pub fn read_task_links(&self, req: &ReadTaskLinks) -> PortResult<TaskLinksResult> {
        let task_id = req
            .task_id
            .as_deref()
            .map(|s| store::trim_owned(s))
            .filter(|s| !s.is_empty());
        let target_kind = req
            .target_kind
            .as_deref()
            .map(|s| store::trim_owned(s))
            .filter(|s| !s.is_empty());
        let target_id = req
            .target_id
            .as_deref()
            .map(|s| store::trim_owned(s))
            .filter(|s| !s.is_empty());
        if target_kind.is_some() != target_id.is_some() {
            return invalid("targetKind 与 targetId 须成对传");
        }
        if let Some(mark) = req.mark.as_deref() {
            if mark != MARK_RELATED && mark != MARK_ASSIGNED {
                return invalid(format!("未知标记 {mark}"));
            }
        }
        if let Some(kind) = &target_kind {
            if !LINK_ENDPOINT_KINDS.contains(&kind.as_str()) {
                return invalid(format!("未知端点种类 {kind}"));
            }
        }
        if task_id.is_none() && target_id.is_none() {
            return invalid("taskId 或完整目标端至少给一项");
        }
        if let Some(id) = &task_id {
            Self::live_task(&self.db, id)?;
        }
        let mut sql =
            "SELECT task_id, target_kind, target_id, mark, revision FROM project_task_links"
                .to_string();
        let mut params: Vec<String> = Vec::new();
        let mut clauses: Vec<String> = Vec::new();
        if let Some(id) = &task_id {
            params.push(id.clone());
            clauses.push(format!("task_id = ?{}", params.len()));
        }
        if let Some(kind) = &target_kind {
            params.push(kind.clone());
            clauses.push(format!("target_kind = ?{}", params.len()));
        }
        if let Some(id) = &target_id {
            params.push(id.clone());
            clauses.push(format!("target_id = ?{}", params.len()));
        }
        if !clauses.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&clauses.join(" AND "));
        }
        sql.push_str(" ORDER BY task_id, target_kind, target_id");
        let mut stmt = self.db.prepare(&sql).map_err(db_err)?;
        let rows: Vec<(String, String, String, Option<String>, i64)> = stmt
            .query_map(rusqlite::params_from_iter(params.iter()), |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .map_err(db_err)?
            .collect::<Result<_, _>>()
            .map_err(db_err)?;
        let mut links = Vec::new();
        let mut pair_revision = None;
        for (task, kind, id, mark, revision) in rows {
            Self::check_mark_known(&mark)?;
            let Some(mark) = mark else {
                // 当前无显式关系；精查一对时单独给最近修订。
                if task_id.is_some() && target_id.is_some() {
                    pair_revision = Some(revision);
                }
                continue;
            };
            // 读两端关系须两端可见。
            if !self.access.visible(&kind, &id) {
                continue;
            }
            // 筛选 related 包括普通相关及负责，筛选 assigned 只看负责。
            if req.mark.as_deref() == Some(MARK_ASSIGNED) && mark != MARK_ASSIGNED {
                continue;
            }
            links.push(TaskLink {
                task_id: task,
                target_kind: kind,
                target_id: id,
                mark,
                revision,
            });
        }
        if task_id.is_some() && target_id.is_some() && pair_revision.is_none() && links.is_empty() {
            pair_revision = Some(0);
        }
        let mut history = Vec::new();
        if req.history {
            let mut sql = "SELECT event_id, task_id, target_kind, target_id, revision, linked,
                           mark, change_id, actor_id, at FROM project_task_link_history"
                .to_string();
            let mut params: Vec<String> = Vec::new();
            let mut clauses: Vec<String> = Vec::new();
            if let Some(id) = &task_id {
                params.push(id.clone());
                clauses.push(format!("task_id = ?{}", params.len()));
            }
            if let Some(kind) = &target_kind {
                params.push(kind.clone());
                clauses.push(format!("target_kind = ?{}", params.len()));
            }
            if let Some(id) = &target_id {
                params.push(id.clone());
                clauses.push(format!("target_id = ?{}", params.len()));
            }
            if !clauses.is_empty() {
                sql.push_str(" WHERE ");
                sql.push_str(&clauses.join(" AND "));
            }
            sql.push_str(" ORDER BY seq");
            let mut stmt = self.db.prepare(&sql).map_err(db_err)?;
            let events: Vec<TaskLinkChanged> = stmt
                .query_map(rusqlite::params_from_iter(params.iter()), |r| {
                    Ok(TaskLinkChanged {
                        event_id: r.get(0)?,
                        task_id: r.get(1)?,
                        target_kind: r.get(2)?,
                        target_id: r.get(3)?,
                        revision: r.get(4)?,
                        linked: r.get::<_, i64>(5)? != 0,
                        mark: r.get(6)?,
                        change_id: r.get(7)?,
                        actor_id: r.get(8)?,
                        at: r.get(9)?,
                    })
                })
                .map_err(db_err)?
                .collect::<Result<_, _>>()
                .map_err(db_err)?;
            for event in events {
                if self.access.visible(&event.target_kind, &event.target_id) {
                    history.push(event);
                }
            }
        }
        Ok(TaskLinksResult {
            links,
            pair_revision,
            history,
        })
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
            tx.execute(
                "INSERT INTO project_task_links(task_id, target_kind, target_id, mark, revision)
                 VALUES(?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(task_id, target_kind, target_id)
                 DO UPDATE SET mark = ?4, revision = ?5",
                rusqlite::params![task_id, kind, target_id, new_mark, revision],
            )
            .map_err(db_err)?;
            let change_id = store::next_id(tx, "chg").map_err(db_err)?;
            let at = store::rfc3339(store::now_epoch());
            Self::emit_link(
                tx, &task_id, &kind, &target_id, revision, req.linked, new_mark, &change_id, actor,
                &at,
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
            let change_id = store::next_id(tx, "chg").map_err(db_err)?;
            let at = store::rfc3339(store::now_epoch());
            let from_next = from_revision + 1;
            let to_next = to_revision + 1;
            tx.execute(
                "INSERT INTO project_task_links(task_id, target_kind, target_id, mark, revision)
                 VALUES(?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(task_id, target_kind, target_id)
                 DO UPDATE SET mark = ?4, revision = ?5",
                rusqlite::params![task_id, from_kind, from_id, MARK_RELATED, from_next],
            )
            .map_err(db_err)?;
            Self::emit_link(
                tx,
                &task_id,
                &from_kind,
                &from_id,
                from_next,
                true,
                Some(MARK_RELATED),
                &change_id,
                actor,
                &at,
            )?;
            tx.execute(
                "INSERT INTO project_task_links(task_id, target_kind, target_id, mark, revision)
                 VALUES(?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(task_id, target_kind, target_id)
                 DO UPDATE SET mark = ?4, revision = ?5",
                rusqlite::params![task_id, to_kind, to_id, MARK_ASSIGNED, to_next],
            )
            .map_err(db_err)?;
            Self::emit_link(
                tx,
                &task_id,
                &to_kind,
                &to_id,
                to_next,
                true,
                Some(MARK_ASSIGNED),
                &change_id,
                actor,
                &at,
            )?;
            Ok((from_next, to_next))
        })
    }

    // ---- 移除与恢复 -----------------------------------------------------

    fn removal_snapshot(
        &self,
        kind: &str,
        id: &str,
    ) -> PortResult<(i64, Vec<String>, Vec<String>)> {
        match kind {
            "Project" => {
                let project = Self::live_project(&self.db, id)?;
                let mut stmt = self
                    .db
                    .prepare(
                        "SELECT target_kind, target_id FROM project_links
                         WHERE project_id = ?1 AND linked = 1
                         ORDER BY target_kind, target_id",
                    )
                    .map_err(db_err)?;
                let raw_refs: Vec<(String, String)> = stmt
                    .query_map([id], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })
                    .map_err(db_err)?
                    .collect::<Result<_, _>>()
                    .map_err(db_err)?;
                let refs: Vec<String> = raw_refs
                    .into_iter()
                    .filter(|(k, tid)| {
                        !LINK_ENDPOINT_KINDS.contains(&k.as_str()) || self.access.visible(k, tid)
                    })
                    .map(|(k, tid)| format!("{k}:{tid}"))
                    .collect();
                // 未结任务：关联到本项目且未完成、未取消的任务。
                let mut stmt = self
                    .db
                    .prepare(
                        "SELECT t.id FROM project_tasks t
                         JOIN project_links l ON l.target_kind = 'Task' AND l.target_id = t.id
                         WHERE l.project_id = ?1 AND l.linked = 1 AND t.removed = 0
                           AND t.phase NOT IN ('completed', 'cancelled')
                         ORDER BY t.id",
                    )
                    .map_err(db_err)?;
                let open: Vec<String> = stmt
                    .query_map([id], |r| Ok(format!("task:{}", r.get::<_, String>(0)?)))
                    .map_err(db_err)?
                    .collect::<Result<_, _>>()
                    .map_err(db_err)?;
                Ok((project.revision, refs, open))
            }
            "Task" => {
                let row = Self::live_task(&self.db, id)?;
                let mut stmt = self
                    .db
                    .prepare(
                        "SELECT target_kind, target_id FROM project_task_links
                         WHERE task_id = ?1 AND mark IS NOT NULL
                         ORDER BY target_kind, target_id",
                    )
                    .map_err(db_err)?;
                let raw_refs: Vec<(String, String)> = stmt
                    .query_map([id], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })
                    .map_err(db_err)?
                    .collect::<Result<_, _>>()
                    .map_err(db_err)?;
                let refs: Vec<String> = raw_refs
                    .into_iter()
                    .filter(|(k, tid)| {
                        !LINK_ENDPOINT_KINDS.contains(&k.as_str()) || self.access.visible(k, tid)
                    })
                    .map(|(k, tid)| format!("{k}:{tid}"))
                    .collect();
                let mut blockers: Vec<String> = Vec::new();
                let mut stmt = self
                    .db
                    .prepare(
                        "SELECT id FROM project_tasks WHERE parent_id = ?1 AND removed = 0 ORDER BY id",
                    )
                    .map_err(db_err)?;
                let children: Vec<String> = stmt
                    .query_map([id], |r| Ok(format!("child:{}", r.get::<_, String>(0)?)))
                    .map_err(db_err)?
                    .collect::<Result<_, _>>()
                    .map_err(db_err)?;
                blockers.extend(children);
                let mut stmt = self
                    .db
                    .prepare(
                        "SELECT task_id FROM project_task_dependencies
                         WHERE prerequisite_id = ?1 AND linked = 1 ORDER BY task_id",
                    )
                    .map_err(db_err)?;
                let dependents: Vec<String> = stmt
                    .query_map([id], |r| {
                        Ok(format!("dependent:{}", r.get::<_, String>(0)?))
                    })
                    .map_err(db_err)?
                    .collect::<Result<_, _>>()
                    .map_err(db_err)?;
                blockers.extend(dependents);
                Ok((row.task.revision, refs, blockers))
            }
            _ => invalid(format!("未知 objectKind {kind}")),
        }
    }

    pub fn preview_removal(&self, req: &PreviewRemoval) -> PortResult<Preview> {
        let object_id = check_id(&req.object_id, "objectId")?;
        let kind = req.object_kind.as_str();
        if kind != "Project" && kind != "Task" {
            return invalid(format!("未知 objectKind {kind}"));
        }
        let (revision, refs, open) = self.removal_snapshot(kind, &object_id)?;
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let result = (|| {
            let preview_id = store::next_id(&tx, "prev").map_err(db_err)?;
            let now = store::now_epoch();
            let expires = now + self.preview_ttl;
            let snapshot = serde_json::json!({
                "revision": revision,
                "references": refs,
                "openItems": open,
            });
            tx.execute(
                "INSERT INTO project_previews(preview_id, object_kind, object_id, revision,
                        snapshot, expires_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![
                    preview_id,
                    kind,
                    object_id,
                    revision,
                    serde_json::to_string(&snapshot).map_err(db_err)?,
                    expires
                ],
            )
            .map_err(db_err)?;
            Ok(Preview {
                preview_id,
                object_kind: kind.to_string(),
                object_id: object_id.clone(),
                revision,
                references: refs,
                open_items: open,
                expires_at: store::rfc3339(expires),
            })
        })();
        match result {
            Ok(preview) => {
                tx.commit().map_err(db_err)?;
                Ok(preview)
            }
            Err(failure) => Err(failure),
        }
    }

    pub fn confirm_removal(&self, actor: &str, req: &ConfirmRemoval) -> PortResult<RemovalResult> {
        let object_id = check_id(&req.object_id, "objectId")?;
        let preview_id = check_id(&req.preview_id, "previewId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        let kind = req.object_kind.as_str();
        if kind != "Project" && kind != "Task" {
            return invalid(format!("未知 objectKind {kind}"));
        }
        self.write(actor, "ConfirmRemoval", req, |tx| {
            // 预览过期与归属核对放在 requestId 去重之后：同号重放返回首次结果。
            let preview: Option<(String, String, i64, String, i64)> = tx
                .query_row(
                    "SELECT object_kind, object_id, revision, snapshot, expires_at
                     FROM project_previews WHERE preview_id = ?1",
                    [&preview_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
                .map_err(db_err)?;
            let (p_kind, p_id, p_revision, p_snapshot, p_expires) =
                preview.ok_or_else(|| Failure::Invalid("未知预览引用".to_string()))?;
            if store::now_epoch() > p_expires {
                return conflict("预览已过期，重新预览");
            }
            if p_kind != kind || p_id != object_id {
                return invalid("预览与确认对象不一致");
            }
            let (revision, refs, open) = self.removal_snapshot(kind, &object_id)?;
            if revision != req.expected_revision || revision != p_revision {
                return conflict("目标修订已变化");
            }
            let snapshot = serde_json::json!({
                "revision": revision,
                "references": refs,
                "openItems": open,
            });
            if snapshot.to_string() != p_snapshot {
                return conflict("影响已变化，重新预览");
            }
            if !open.is_empty() {
                return Err(Failure::Blocked(open.join(", ")));
            }
            let last_revision = revision + 1;
            match kind {
                "Project" => {
                    // 移除只结束组织关联，保留多项目和全局对象。
                    tx.execute(
                        "UPDATE project_projects SET removed = 1, revision = ?2 WHERE id = ?1",
                        rusqlite::params![object_id, last_revision],
                    )
                    .map_err(db_err)?;
                    tx.execute(
                        "UPDATE project_links SET linked = 0, revision = ?2
                         WHERE project_id = ?1 AND linked = 1",
                        rusqlite::params![object_id, last_revision],
                    )
                    .map_err(db_err)?;
                    Self::emit_project(tx, &object_id, last_revision, "remove")?;
                }
                "Task" => {
                    tx.execute(
                        "UPDATE project_tasks SET removed = 1, revision = ?2 WHERE id = ?1",
                        rusqlite::params![object_id, last_revision],
                    )
                    .map_err(db_err)?;
                    // 删除任务使相应关系失效，逐对给事件供投影重读。
                    let change_id = store::next_id(tx, "chg").map_err(db_err)?;
                    let at = store::rfc3339(store::now_epoch());
                    let mut stmt = tx
                        .prepare(
                            "SELECT target_kind, target_id, revision FROM project_task_links
                             WHERE task_id = ?1 AND mark IS NOT NULL",
                        )
                        .map_err(db_err)?;
                    let pairs: Vec<(String, String, i64)> = stmt
                        .query_map([&object_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                        .map_err(db_err)?
                        .collect::<Result<_, _>>()
                        .map_err(db_err)?;
                    for (target_kind, target_id, pair_revision) in pairs {
                        let next = pair_revision + 1;
                        tx.execute(
                            "UPDATE project_task_links SET mark = NULL, revision = ?4
                             WHERE task_id = ?1 AND target_kind = ?2 AND target_id = ?3",
                            rusqlite::params![object_id, target_kind, target_id, next],
                        )
                        .map_err(db_err)?;
                        Self::emit_link(
                            tx,
                            &object_id,
                            &target_kind,
                            &target_id,
                            next,
                            false,
                            None,
                            &change_id,
                            actor,
                            &at,
                        )?;
                    }
                    tx.execute(
                        "DELETE FROM project_task_dependencies WHERE task_id = ?1",
                        [&object_id],
                    )
                    .map_err(db_err)?;
                    // 指向该任务的项目关联失效，逐项目推进修订并给事件。
                    let mut stmt = self
                        .db
                        .prepare(
                            "SELECT project_id, revision FROM project_links
                             WHERE target_kind = 'Task' AND target_id = ?1 AND linked = 1",
                        )
                        .map_err(db_err)?;
                    let owners: Vec<(String, i64)> = stmt
                        .query_map([&object_id], |r| Ok((r.get(0)?, r.get(1)?)))
                        .map_err(db_err)?
                        .collect::<Result<_, _>>()
                        .map_err(db_err)?;
                    drop(stmt);
                    for (project_id, _) in owners {
                        let project = Self::live_project(tx, &project_id)?;
                        let next = project.revision + 1;
                        tx.execute(
                            "UPDATE project_links SET linked = 0, revision = ?3
                             WHERE project_id = ?1 AND target_kind = 'Task'
                               AND target_id = ?2 AND linked = 1",
                            rusqlite::params![project_id, object_id, next],
                        )
                        .map_err(db_err)?;
                        Self::bump_project(tx, &project_id, next)?;
                        Self::emit_project(tx, &project_id, next, "unlink")?;
                    }
                    Self::emit_task(tx, &object_id, last_revision, "remove")?;
                }
                _ => unreachable!(),
            }
            Ok(RemovalResult {
                object_kind: kind.to_string(),
                object_id: object_id.clone(),
                last_revision,
                invalidated: refs,
            })
        })
    }
}
