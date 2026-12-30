use super::MaterialsAccessAdapter;
use super::MaterialsScopeAdapter;
use super::ProjectFactAdapter;
use super::ScopeGrantFact;
use super::SessionPrincipal;

impl<P, W> crate::Core<P, W> {
    fn with_materials<T>(
        &self,
        session: &SessionPrincipal,
        now: i64,
        apply: impl FnOnce(&crate::materials::MaterialsDomain<'_>) -> crate::materials::PortResult<T>,
    ) -> crate::materials::PortResult<T> {
        let access = MaterialsAccessAdapter::for_core(self, session, now);
        let domain =
            crate::materials::MaterialsDomain::with_access(&self.db, session.actor_id(), &access);
        apply(&domain)
    }

    pub fn compose_materials_browse_materials(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::BrowseMaterials,
    ) -> crate::materials::PortResult<crate::materials::BrowseView> {
        self.with_materials(session, now, |domain| domain.browse_materials(req))
    }

    pub fn compose_materials_register_material(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::RegisterMaterial,
        selections: &dyn crate::materials::SelectionPort,
    ) -> crate::materials::PortResult<crate::materials::RegisterOutcome> {
        self.with_materials(session, now, |domain| {
            domain.register_material(req, selections)
        })
    }

    pub fn compose_materials_select_reference(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::SelectReference,
    ) -> crate::materials::PortResult<crate::materials::ReferenceView> {
        self.with_materials(session, now, |domain| domain.select_reference(req))
    }

    pub fn compose_materials_remove_reference(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::RemoveReference,
    ) -> crate::materials::PortResult<crate::materials::ReferenceView> {
        self.with_materials(session, now, |domain| domain.remove_reference(req))
    }

    pub fn compose_materials_preview_reference(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::PreviewReference,
    ) -> crate::materials::PortResult<crate::materials::PreviewOutcome> {
        self.with_materials(session, now, |domain| domain.preview_reference(req))
    }

    pub fn compose_materials_revoke_source(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::RevokeSource,
    ) -> crate::materials::PortResult<crate::materials::RevokeOutcome> {
        // Replaying the same authorized request returns the committed withdrawal.
        // Retry only the idempotent projection cleanup, even after a restart.
        let mut outcome = self.with_materials(session, now, |domain| domain.revoke_source(req))?;
        if self
            .compose_invalidate_bot_memory_source(
                session,
                &super::CoordHostInputs::default(),
                &crate::chat::iso8601(now),
                &outcome.source.id,
            )
            .is_err()
        {
            // Do not hide a committed withdrawal or claim that cleanup succeeded.
            outcome.pending_cleanup.push("bot-memory".into());
        }
        Ok(outcome)
    }

    pub fn compose_materials_read_git(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::ReadGit,
    ) -> crate::materials::PortResult<crate::materials::GitView> {
        self.with_materials(session, now, |domain| domain.read_git(req))
    }

    pub fn compose_materials_preview_git(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::PreviewGit,
    ) -> crate::materials::PortResult<handoff::api::files::GitPlan> {
        self.with_materials(session, now, |domain| domain.preview_git(req))
    }

    pub fn compose_materials_submit_git(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::SubmitGit,
        run: &dyn crate::materials::GitRunPort,
    ) -> crate::materials::PortResult<crate::materials::SubmitOutcome> {
        self.with_materials(session, now, |domain| domain.submit_git(req, run))
    }

    pub fn compose_materials_disclose_reference(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::DiscloseReference,
        port: &dyn crate::materials::DisclosePort,
    ) -> crate::materials::PortResult<crate::materials::DiscloseOutcome> {
        self.with_materials(session, now, |domain| domain.disclose_reference(req, port))
    }

    /// 项目交接方在确认并复核后传入稳定的项目、Bot 和版本等标识。
    /// 绑定串仅用于本地去重，不含正文或凭据，也不代替披露授权。
    pub fn compose_materials_disclose_reference_bound(
        &self,
        session: &SessionPrincipal,
        now: i64,
        req: &handoff::api::files::DiscloseReference,
        binding: &str,
        port: &dyn crate::materials::DisclosePort,
    ) -> crate::materials::PortResult<crate::materials::DiscloseOutcome> {
        self.with_materials(session, now, |domain| {
            domain.disclose_reference_with_binding(req, Some(binding), port)
        })
    }

    pub fn compose_materials_inspect_location(
        &self,
        session: &SessionPrincipal,
        now: i64,
        request_key: &str,
        req: &handoff::api::files::InspectLocation,
        scope_grants: &[ScopeGrantFact],
        source_port: Option<&dyn crate::materials::SourceReadPort>,
    ) -> crate::materials::PortResult<crate::materials::LocationOutcome> {
        let scope = MaterialsScopeAdapter::new(session, scope_grants);
        let project_facts = ProjectFactAdapter {
            db: &self.db,
            session,
        };
        self.with_materials(session, now, |domain| {
            domain.inspect_location(request_key, req, &scope, source_port, Some(&project_facts))
        })
    }

    pub fn compose_materials_read_material(
        &self,
        session: &SessionPrincipal,
        now: i64,
        request_key: &str,
        req: &handoff::api::files::ReadMaterial,
        scope_grants: &[ScopeGrantFact],
        source_port: Option<&dyn crate::materials::SourceReadPort>,
    ) -> crate::materials::PortResult<crate::materials::ReadOutcome> {
        let scope = MaterialsScopeAdapter::new(session, scope_grants);
        self.with_materials(session, now, |domain| {
            domain.read_material(request_key, req, &scope, source_port)
        })
    }

    pub fn compose_materials_inspect_git(
        &self,
        session: &SessionPrincipal,
        now: i64,
        request_key: &str,
        req: &handoff::api::files::InspectGit,
        scope_grants: &[ScopeGrantFact],
        git: Option<&dyn crate::materials::GitReadPort>,
        run: Option<&dyn crate::materials::GitRunPort>,
    ) -> crate::materials::PortResult<crate::materials::InspectOutcome> {
        let scope = MaterialsScopeAdapter::new(session, scope_grants);
        self.with_materials(session, now, |domain| {
            domain.inspect_git(request_key, req, &scope, git, run)
        })
    }
}
