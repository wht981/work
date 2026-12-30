//! 集中处理许可裁决、账户归属、范围与仓库的来源状态。
use super::catalog::fetch_source;
use super::{check_revision, db_err};
use crate::materials::{
    AccessRequest, AccessVerdict, Failure, MaterialsDomain, PortResult, ProjectFactPort,
    ProjectVerdict, ScopeAccessPort, ScopeQuery, ScopeVerdict, STATE_REVOKED, STATE_UNAVAILABLE,
};
use handoff::api::files::{InspectLocation, Source, WorkLocation};
use rusqlite::{Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

pub(super) fn project_binding(
    actor: &str,
    req: &InspectLocation,
    source: &Source,
    project_port: Option<&dyn ProjectFactPort>,
) -> PortResult<(Option<String>, Option<i64>)> {
    Ok(match &req.project_id {
        Some(pid) => {
            let port =
                project_port.ok_or_else(|| Failure::Unavailable("缺少项目事实端口".into()))?;
            match port.check_source(actor, pid, &source.id) {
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
    })
}

// 项目修订未必随参与关系变化。此证据独立于来源、目录和会话的许可，
// 仅随本地回执保存，不改变请求身份或外调未完成时的 Unknown。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct ProjectRead {
    id: String,
    revision: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum Cached<T> {
    Project {
        grant: ProjectRead,
        value: T,
    },
    Candidates {
        grant: ProjectRead,
        candidates: Vec<crate::materials::Candidate>,
    },
    Plain(T),
}

impl ProjectRead {
    pub(super) fn cache<'a, T>(
        grant: Option<&Self>,
        result: &'a PortResult<T>,
    ) -> PortResult<Cached<&'a T>> {
        match (grant, result) {
            (Some(grant), Ok(value)) => Ok(Cached::Project {
                grant: grant.clone(),
                value,
            }),
            (Some(grant), Err(Failure::Clarify(candidates))) => Ok(Cached::Candidates {
                grant: grant.clone(),
                candidates: candidates.clone(),
            }),
            (None, Ok(value)) => Ok(Cached::Plain(value)),
            (_, Err(error)) => Err(error.clone()),
        }
    }

    pub(super) fn replay<T: DeserializeOwned>(grant: Option<&Self>, json: &str) -> PortResult<T> {
        use super::requests::decode_result;
        match (grant, decode_result::<Cached<T>>(json)) {
            (Some(now), Ok(Cached::Project { grant, value })) if now == &grant => Ok(value),
            (Some(now), Ok(Cached::Candidates { grant, candidates })) if now == &grant => {
                Err(Failure::Clarify(candidates))
            }
            (None, Ok(Cached::Plain(value))) => Ok(value),
            // 旧版项目回执缺少参与版本，不能证明授权连续。
            (Some(_), Err(Failure::Clarify(_))) => Err(Failure::Denied),
            (_, Err(error)) => Err(error),
            _ => Err(Failure::Denied),
        }
    }
}

#[derive(Default)]
pub(super) struct AccessTarget<'a> {
    pub(super) source_id: Option<&'a str>,
    pub(super) scope_id: Option<&'a str>,
    pub(super) object_id: Option<&'a str>,
    pub(super) destination_id: Option<&'a str>,
    pub(super) purpose_id: Option<&'a str>,
}

impl MaterialsDomain<'_> {
    pub(super) fn project_read(
        &self,
        account: &str,
        project: Option<&str>,
    ) -> PortResult<Option<ProjectRead>> {
        let Some(id) = project else { return Ok(None) };
        let (current, revision) = self.authorize_revision(
            "ReadProjectParticipation",
            "read",
            AccessTarget {
                object_id: Some(id),
                ..Default::default()
            },
        )?;
        if current != account || revision <= 0 {
            return Err(Failure::Denied);
        }
        Ok(Some(ProjectRead {
            id: id.to_owned(),
            revision,
        }))
    }

    pub(super) fn authorize(
        &self,
        action: &str,
        permission: &str,
        target: AccessTarget<'_>,
    ) -> PortResult<String> {
        self.authorize_revision(action, permission, target)
            .map(|(account, _)| account)
    }

    pub(super) fn authorize_revision(
        &self,
        action: &str,
        permission: &str,
        target: AccessTarget<'_>,
    ) -> PortResult<(String, i64)> {
        let AccessTarget {
            source_id,
            scope_id,
            object_id,
            destination_id,
            purpose_id,
        } = target;
        let actor = &self.actor;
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
        match self.access.authorize(&request) {
            AccessVerdict::Granted {
                account_id,
                revision,
            } => {
                check_revision(revision, "accessRevision")?;
                let account_id = account_id.trim().to_string();
                if account_id.is_empty() {
                    return Err(Failure::Denied);
                }
                Ok((account_id, revision))
            }
            AccessVerdict::Denied | AccessVerdict::Unknown => Err(Failure::Denied),
            AccessVerdict::Expired => Err(Failure::Expired),
            AccessVerdict::Revoked => Err(Failure::Revoked),
        }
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

pub(super) fn require_source_owner(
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

pub(super) fn require_repository_owner(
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
pub(super) fn require_repository_active(db: &Connection, repo_id: &str) -> PortResult<()> {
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

pub(super) fn scope_verdict(port: &dyn ScopeAccessPort, query: &ScopeQuery) -> PortResult<i64> {
    match port.check(query) {
        ScopeVerdict::Granted { revision } => {
            check_revision(revision, "scopeRevision")?;
            Ok(revision)
        }
        ScopeVerdict::Denied | ScopeVerdict::Unknown => Err(Failure::Denied),
        ScopeVerdict::Expired => Err(Failure::Expired),
        ScopeVerdict::Revoked => Err(Failure::Revoked),
    }
}

pub(super) fn location_scope_query(location: &WorkLocation, actor: &str) -> ScopeQuery {
    ScopeQuery {
        actor: actor.to_string(),
        scope_id: location.scope_id.clone(),
        host_id: location.host_id.clone(),
        root_id: location.root_id.clone(),
        directory_id: location.directory_id.clone(),
    }
}
