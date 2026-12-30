use super::{now_ms_of, CoordFactsAdapter, CoordHostInputs, ProjectAccessAdapter};
use crate::compose::SessionPrincipal;
use crate::coordination::{CoordinationDomain, CoordinationFactsPort, KIND_BOT, KIND_USER};
use crate::materials::AccessRequest;
use crate::materials::AccessVerdict;
use crate::materials::ScopeAccessPort;
use crate::materials::ScopeQuery;
use crate::materials::ScopeVerdict;
use crate::materials::{AccessPort, ProjectFactPort, ProjectVerdict};
use rusqlite::params;
use rusqlite::Connection;
use rusqlite::OptionalExtension;

pub struct MaterialsAccessAdapter<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
    pub(crate) now: i64,
}

impl<'a> MaterialsAccessAdapter<'a> {
    // 只查询当前主体在该项目下的读权修订，不代替来源或目录许可。
    fn project_read_revision(&self, project: &str) -> Option<i64> {
        let access = ProjectAccessAdapter {
            db: self.db,
            session: self.session,
        };
        access.require_project(project, false).ok()?;
        let facts = CoordFactsAdapter {
            db: self.db,
            session: self.session,
            inputs: &CoordHostInputs::default(),
        };
        let actor = self.session.actor_context();
        let kind = if actor.actor_kind == "bot" {
            KIND_BOT
        } else {
            KIND_USER
        };
        if !facts.can_read_scope(&actor, project) {
            // 项目创建者无需参与记录。范围未绑定该项目时，只有创建者能
            // 通过项目域的编辑资格判断。此处仅识别独立读权，不授予写权。
            return (self.session.scope() != project && access.project_permitted(project, true))
                .then_some(self.session.grant_revision);
        }
        let members = CoordinationDomain::new(&facts)
            .project_participation_projection(self.db, &actor, project)
            .ok()?;
        match members.iter().find(|row| {
            row.subject_kind == kind
                && row.subject_id == self.session.actor_id()
                && row.container_kind == "Project"
                && row.container_id == project
        }) {
            Some(row) => (row.present && row.revision > 0).then_some(row.revision),
            // 已核实项目读权且没有对应参与关系，读权限来自项目创建者。
            None => access
                .project_permitted(project, false)
                .then_some(self.session.grant_revision),
        }
    }

    fn project_location_current(&self, request: &AccessRequest) -> bool {
        let binding = self.db.query_row(
            "SELECT project_id,project_revision FROM files_locations
             WHERE id=?1 AND source_id=?2 AND scope_id=?3",
            params![request.object_id, request.source_id, request.scope_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        );
        let (Ok((project, revision)), Some(source)) = (binding, request.source_id.as_deref())
        else {
            return false;
        };
        let facts = ProjectFactAdapter {
            db: self.db,
            session: self.session,
        };
        facts.check_source(&request.actor, &project, source) == ProjectVerdict::Linked { revision }
    }

    /// Public constructor usable by host crates without touching `Core.db`.
    pub fn for_core<P, W>(
        core: &'a crate::Core<P, W>,
        session: &'a SessionPrincipal,
        now: i64,
    ) -> Self {
        Self {
            db: &core.db,
            session,
            now,
        }
    }
}

impl AccessPort for MaterialsAccessAdapter<'_> {
    fn authorize(&self, request: &AccessRequest) -> AccessVerdict {
        // 会话必须先有效。具体许可只能收窄其范围，不能续期或补出修订。
        if request.actor != self.session.actor_id
            || !self.session.has(&request.permission)
            || self.session.grant_revision < 1
        {
            return AccessVerdict::Denied;
        }
        if self.now >= self.session.grant_expires_at {
            return AccessVerdict::Expired;
        }
        if request.action == "ReadProjectParticipation" {
            if request.permission != "read" {
                return AccessVerdict::Denied;
            }
            return match request
                .object_id
                .as_deref()
                .and_then(|id| self.project_read_revision(id))
            {
                Some(revision) => AccessVerdict::Granted {
                    account_id: self.session.account_id.clone(),
                    revision,
                },
                None => AccessVerdict::Denied,
            };
        }
        // ReadMaterial 的本地 read 目标是已绑定项目的位置。外读目标仍是引用。
        if request.action == "ReadMaterial"
            && request.permission == "read"
            && !self.project_location_current(request)
        {
            return AccessVerdict::Denied;
        }
        // Narrow fine-grained `dispatch_grant` rows to this request's scope/target
        // context so scope A's grant cannot shadow scope B's explicit revocation
        // and an unrelated scope's revoked grant cannot globally poison the subject.
        if crate::ledger::table_exists(self.db, "dispatch_grant") {
            type GrantCtx = (i64, bool, i64, String, String, String, Option<String>);
            let rows: Vec<GrantCtx> = {
                let mut stmt = match self.db.prepare(
                    "SELECT g.revision, g.revoked, g.expires_at_ms, s.id, s.target_id, s.route_ref, s.limits_ref
                     FROM dispatch_grant g JOIN dispatch_scope s ON s.id=g.scope_id
                     WHERE g.permission=?1 AND s.account_id=?2 AND s.profile_id=?3 AND s.actor_id=?4",
                ) {
                    Ok(s) => s,
                    Err(_) => return AccessVerdict::Unknown,
                };
                let mapped = match stmt.query_map(
                    params![
                        request.permission,
                        self.session.account_id,
                        self.session.profile_id,
                        self.session.actor_id,
                    ],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, bool>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, String>(5)?,
                            r.get::<_, Option<String>>(6)?,
                        ))
                    },
                ) {
                    Ok(m) => m,
                    Err(_) => return AccessVerdict::Unknown,
                };
                match mapped.collect::<rusqlite::Result<Vec<_>>>() {
                    Ok(rows) => rows,
                    Err(_) => return AccessVerdict::Unknown,
                }
            };
            let scope_req = request.scope_id.as_deref().filter(|s| !s.trim().is_empty());
            let target_req = request
                .object_id
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    request
                        .source_id
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                });
            let matching: Vec<&GrantCtx> = rows
                .iter()
                .filter(|(_, _, _, s_id, s_target, s_route, s_limits)| {
                    let scope_ok = scope_req.is_none_or(|want| {
                        want == s_id || want == s_route || s_limits.as_deref() == Some(want)
                    });
                    let target_ok = target_req.is_none_or(|want| s_target == want);
                    scope_ok && target_ok
                })
                .collect();
            if !matching.is_empty() {
                let now_ms = now_ms_of(self.now);
                let live_revision = matching
                    .iter()
                    .filter(|(_, revoked, exp, _, _, _, _)| !*revoked && *exp > now_ms)
                    .map(|(rev, _, _, _, _, _, _)| *rev)
                    .max();
                // 有匹配记录时，失效、撤销和到期均不能退回会话许可。
                return match live_revision {
                    Some(revision) if revision > 0 => AccessVerdict::Granted {
                        account_id: self.session.account_id.clone(),
                        revision,
                    },
                    Some(_) => AccessVerdict::Denied,
                    None if matching.iter().any(|row| row.1) => AccessVerdict::Revoked,
                    None => AccessVerdict::Expired,
                };
            }
        }
        // Host session permission trust boundary: when no fine-grained grant row
        // matches the requested scope/target, fall back to the host-verified
        // session's effective permission set (revision = session grant revision).
        AccessVerdict::Granted {
            account_id: self.session.account_id.clone(),
            revision: self.session.grant_revision,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ScopeGrantFact {
    pub scope_id: String,
    pub host_id: String,
    pub root_id: String,
    pub directory_id: Option<String>,
    pub revision: i64,
}

pub struct MaterialsScopeAdapter<'a> {
    pub(crate) session: &'a SessionPrincipal,
    pub(crate) grants: &'a [ScopeGrantFact],
}

impl<'a> MaterialsScopeAdapter<'a> {
    pub fn new(session: &'a SessionPrincipal, grants: &'a [ScopeGrantFact]) -> Self {
        Self { session, grants }
    }
}

impl ScopeAccessPort for MaterialsScopeAdapter<'_> {
    fn check(&self, query: &ScopeQuery) -> ScopeVerdict {
        if query.actor != self.session.actor_id || !self.session.has("external_read") {
            return ScopeVerdict::Denied;
        }
        self.grants
            .iter()
            .find(|g| {
                g.scope_id == query.scope_id
                    && g.host_id == query.host_id
                    && g.root_id == query.root_id
                    && g.directory_id
                        .as_deref()
                        .is_none_or(|d| d == query.directory_id)
            })
            .map(|g| ScopeVerdict::Granted {
                revision: g.revision,
            })
            .unwrap_or(ScopeVerdict::Denied)
    }
}

pub struct ProjectFactAdapter<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
}

impl<'a> ProjectFactAdapter<'a> {
    pub fn for_core<P, W>(core: &'a crate::Core<P, W>, session: &'a SessionPrincipal) -> Self {
        Self {
            db: &core.db,
            session,
        }
    }
}

impl crate::materials::ProjectFactPort for ProjectFactAdapter<'_> {
    fn check_source(
        &self,
        actor: &str,
        project_id: &str,
        source_id: &str,
    ) -> crate::materials::ProjectVerdict {
        use crate::materials::ProjectVerdict;
        // 来源关联可以比参与权存续更久。核实、回放和外读返回均按当前项目读权判断。
        let access = ProjectAccessAdapter {
            db: self.db,
            session: self.session,
        };
        if actor != self.session.actor_id || access.require_project(project_id, false).is_err() {
            return ProjectVerdict::Unknown;
        }
        let proj: Option<i64> = self
            .db
            .query_row(
                "SELECT revision FROM project_projects WHERE id=?1 AND removed=0",
                [project_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        let Some(proj_rev) = proj else {
            return ProjectVerdict::Unknown;
        };
        let linked: Option<bool> = self
            .db
            .query_row(
                "SELECT linked FROM project_links WHERE project_id=?1 AND target_kind='Source' AND target_id=?2",
                params![project_id, source_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        match linked {
            Some(true) => ProjectVerdict::Linked {
                revision: proj_rev.max(1),
            },
            _ => ProjectVerdict::NotLinked,
        }
    }
}
