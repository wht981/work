//! 项目本身及 Chat、Task、Source 关联。参与资格仍由协作域维护。
use super::{
    check_id, check_revision, conflict, db_err, invalid, store, Failure, LinkWrite, PortResult,
    ProjectDomain, ProjectView, LINK_ENDPOINT_KINDS, PROJECT_TARGET_KINDS,
};
use handoff::api::project::{
    ChangeProject, CreateProject, Project, ProjectLink, ReadProject, SetProjectLink,
};
use rusqlite::OptionalExtension;

impl ProjectDomain<'_> {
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
}
