mod binding;

use super::CoordFactsAdapter;
use super::CoordHostInputs;
use super::DeliveryEvidenceAdapter;
use super::ProjectAccessAdapter;
use super::SessionPrincipal;
use super::TargetCatalogAdapter;
use crate::coordination;
use crate::coordination::CoordinationDomain;
use crate::delivery::DeliveryApi;
use crate::project::Failure;
use handoff::api::coordination::Participation;
use handoff::api::project::ChangeProject;
use handoff::api::project::ChangeTask;
use handoff::api::project::ConfirmRemoval;
use handoff::api::project::CreateProject;
use handoff::api::project::CreateTask;
use handoff::api::project::PreviewRemoval;
use handoff::api::project::ReadProject;
use handoff::api::project::ReadTask;
use handoff::api::project::ReadTaskLinks;
use handoff::api::project::SetProjectLink;
use handoff::api::project::SetTaskLink;
use handoff::api::project::TransferTaskLink;

impl<P, W> crate::Core<P, W> {
    fn project_access<'a>(&'a self, session: &'a SessionPrincipal) -> ProjectAccessAdapter<'a> {
        ProjectAccessAdapter {
            db: &self.db,
            session,
        }
    }

    // Bind a verified actor and all three ports before entering the domain.
    // No adapter or database borrow can escape this call.
    fn with_project<T>(
        &self,
        session: &SessionPrincipal,
        permission: &str,
        apply: impl FnOnce(
            &crate::project::ProjectDomain<'_>,
            &str,
        ) -> Result<T, crate::project::Failure>,
    ) -> Result<T, crate::project::Failure> {
        if !session.has(permission) {
            return Err(crate::project::Failure::Denied);
        }
        // A domain write may return a cached receipt without entering its
        // mutation closure. Validate the current grant before either path.
        let access = self.project_access(session);
        access.require_current_grant()?;
        let catalog = TargetCatalogAdapter {
            db: &self.db,
            session,
        };
        let api = DeliveryApi::new(&session.actor_id);
        let delivery = DeliveryEvidenceAdapter {
            api: &api,
            db: &self.db,
            session,
        };
        let d = crate::project::ProjectDomain::new(&self.db, &access, &catalog, &delivery);
        apply(&d, session.actor_id())
    }

    pub fn compose_read_project(
        &self,
        session: &SessionPrincipal,
        req: &ReadProject,
    ) -> Result<Vec<crate::project::ProjectView>, crate::project::Failure> {
        self.with_project(session, "read", |domain, _| {
            let access = self.project_access(session);
            let mut views = match domain.read_project(req) {
                Err(Failure::Ambiguous(mut choices)) => {
                    choices.retain(|p| access.project_permitted(&p.id, false));
                    match choices.as_slice() {
                        [] => return Ok(vec![]),
                        [only] => domain.read_project(&ReadProject {
                            project_id: Some(only.id.clone()),
                            ..req.clone()
                        })?,
                        _ => return Err(Failure::Ambiguous(choices)),
                    }
                }
                result => result?,
            };
            views.retain(|v| access.project_permitted(&v.project.id, false));
            if req.project_id.is_some() && views.is_empty() {
                return Err(Failure::Denied);
            }
            for view in &mut views {
                view.links.retain(|link| {
                    domain.project_target_visible(&link.target_kind, &link.target_id)
                });
            }
            Ok(views)
        })
    }

    pub fn compose_create_project(
        &self,
        session: &SessionPrincipal,
        req: &CreateProject,
    ) -> Result<handoff::api::project::Project, crate::project::Failure> {
        self.with_project(session, "write", |domain, actor| {
            if let Some(source) = &req.source_id {
                domain.check_source_link(source.trim())?;
            }
            domain.create_project(actor, req)
        })
    }

    pub fn compose_change_project(
        &self,
        session: &SessionPrincipal,
        req: &ChangeProject,
    ) -> Result<handoff::api::project::Project, crate::project::Failure> {
        self.with_project(session, "write", |domain, actor| {
            self.project_access(session)
                .require_project(&req.project_id, true)?;
            domain.change_project(actor, req)
        })
    }

    pub fn compose_set_project_link(
        &self,
        session: &SessionPrincipal,
        req: &SetProjectLink,
    ) -> Result<crate::project::LinkWrite, crate::project::Failure> {
        self.with_project(session, "write", |domain, actor| {
            let access = self.project_access(session);
            access.require_project(&req.project_id, true)?;
            domain.check_link_target(req)?;
            domain.set_project_link(actor, req)
        })
    }

    pub fn compose_read_task(
        &self,
        session: &SessionPrincipal,
        req: &ReadTask,
    ) -> Result<Vec<crate::project::TaskView>, crate::project::Failure> {
        self.with_project(session, "read", |domain, _| domain.read_task(req))
    }

    pub fn compose_create_task(
        &self,
        session: &SessionPrincipal,
        req: &CreateTask,
    ) -> Result<handoff::api::project::Task, crate::project::Failure> {
        self.with_project(session, "write", |domain, actor| {
            domain.create_task(actor, req)
        })
    }

    pub fn compose_change_task(
        &self,
        session: &SessionPrincipal,
        req: &ChangeTask,
    ) -> Result<handoff::api::project::Task, crate::project::Failure> {
        self.with_project(session, "write", |domain, actor| {
            domain.change_task(actor, req)
        })
    }

    pub fn compose_read_task_links(
        &self,
        session: &SessionPrincipal,
        req: &ReadTaskLinks,
    ) -> Result<crate::project::TaskLinksResult, crate::project::Failure> {
        self.with_project(session, "read", |domain, _| domain.read_task_links(req))
    }

    pub fn compose_set_task_link(
        &self,
        session: &SessionPrincipal,
        req: &SetTaskLink,
    ) -> Result<i64, crate::project::Failure> {
        self.with_project(session, "write", |domain, actor| {
            domain.set_task_link(actor, req)
        })
    }

    pub fn compose_transfer_task_link(
        &self,
        session: &SessionPrincipal,
        req: &TransferTaskLink,
    ) -> Result<(i64, i64), crate::project::Failure> {
        self.with_project(session, "write", |domain, actor| {
            domain.transfer_task_link(actor, req)
        })
    }

    pub fn compose_preview_removal(
        &self,
        session: &SessionPrincipal,
        req: &PreviewRemoval,
    ) -> Result<crate::project::Preview, crate::project::Failure> {
        self.with_project(session, "read", |domain, _| {
            if req.object_kind == "Project" {
                self.project_access(session)
                    .require_project(&req.object_id, false)?;
            }
            let mut preview = domain.preview_removal(req)?;
            if preview.object_kind == "Project" {
                preview
                    .references
                    .retain(|r| domain.project_reference_visible(r));
            }
            Ok(preview)
        })
    }

    pub fn compose_confirm_removal(
        &self,
        session: &SessionPrincipal,
        req: &ConfirmRemoval,
    ) -> Result<crate::project::RemovalResult, crate::project::Failure> {
        self.with_project(session, "write", |domain, actor| {
            if req.object_kind == "Project" {
                self.project_access(session)
                    .require_project(&req.object_id, true)?;
            }
            let mut result = domain.confirm_removal(actor, req)?;
            if result.object_kind == "Project" {
                result
                    .invalidated
                    .retain(|r| domain.project_reference_visible(r));
            }
            Ok(result)
        })
    }

    /// Project membership is projected read-only from coordination's
    /// Participation ledger (never a second member table in project).
    pub fn compose_project_members(
        &self,
        session: &SessionPrincipal,
        inputs: &CoordHostInputs,
        project_id: &str,
    ) -> coordination::CoordResult<Vec<Participation>> {
        session.require("read")?;
        self.project_access(session)
            .require_current_grant()
            .map_err(|failure| {
                failure
                    .api_error("ReadProject")
                    .unwrap_or_else(|| super::err_invalid("无法核实项目成员读取许可。"))
            })?;
        let facts = CoordFactsAdapter {
            db: &self.db,
            session,
            inputs,
        };
        let d = CoordinationDomain::new(&facts);
        d.project_participation_projection(&self.db, &session.actor_context(), project_id)
    }
}
