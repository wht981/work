//! Local selection for one task. Only Project owns links, Chat owns its
//! selection and Harness owns the route. No execution or disclosure ports.
use crate::chat::iso8601;
use crate::compose::{ScopeGrantFact, SessionPrincipal};
use crate::harness::{ClientObservation, ModelSelection, ScopeFacts};
use crate::materials::LocationOutcome;
use crate::project::Failure;
use crate::Core;
use handoff::api::chat::ChatTarget;
use handoff::api::files::{InspectLocation, WorkLocation};
use handoff::api::harness::SessionRoute;
use handoff::api::project::TaskLink;
use std::path::Path;

type LocationInput<'a> = (&'a str, &'a InspectLocation, &'a ScopeGrantFact);

/// Ephemeral identity only. Never serialize this as an approval or attach
/// excerpts, native handles, grants, Bot memory or a previous attempt.
#[derive(PartialEq)]
pub struct TaskBinding {
    task_revision: i64,
    scope: String,
    graph_revision: i64,
    chat_link: TaskLink,
    bot_link: Option<TaskLink>,
    target: ChatTarget,
    selection: i64,
    bot_revision: Option<i64>,
    location: WorkLocation,
    location_grant_revision: i64,
    route: SessionRoute,
    generation: i64,
    reader: crate::events::Reader,
    grant_revision: i64,
}

impl TaskBinding {
    pub fn task(&self) -> (&str, i64) {
        (&self.chat_link.task_id, self.task_revision)
    }
    pub fn readiness(&self) -> (&str, i64) {
        (&self.scope, self.graph_revision)
    }
    pub fn target(&self) -> &ChatTarget {
        &self.target
    }
    pub fn selection(&self) -> i64 {
        self.selection
    }
    pub fn route(&self) -> &SessionRoute {
        &self.route
    }
    pub fn generation(&self) -> i64 {
        self.generation
    }
    pub fn location(&self) -> &WorkLocation {
        &self.location
    }
    pub fn chat_link(&self) -> &TaskLink {
        &self.chat_link
    }
    pub fn bot_link(&self) -> Option<&TaskLink> {
        self.bot_link.as_ref()
    }
}

/// Bind a fresh host session, clock and observations on every read.
pub struct TaskChoice<'a, P, W> {
    core: &'a Core<P, W>,
    who: &'a SessionPrincipal,
    now: i64,
    model: &'a ModelSelection,
    allowed: &'a [(&'a str, &'a Path)],
    client: &'a ClientObservation<'a>,
}

impl<P, W> Core<P, W> {
    /// Scope comes from the selected task step, independently of Harness scope.
    pub fn compose_task_readiness(
        &self,
        session: &SessionPrincipal,
        task_id: &str,
        scope: &str,
    ) -> Result<(i64, bool), Failure> {
        self.with_project(session, "read", |domain, _| {
            let result = domain.ready_tasks(&[task_id.into()], scope)?;
            Ok((
                result.graph_revision,
                result.ready.iter().any(|id| id == task_id),
            ))
        })
    }

    pub fn compose_task_choice<'a>(
        &'a self,
        who: &'a SessionPrincipal,
        now: i64,
        model: &'a ModelSelection,
        allowed: &'a [(&'a str, &'a Path)],
        client: &'a ClientObservation<'a>,
    ) -> TaskChoice<'a, P, W> {
        TaskChoice {
            core: self,
            who,
            now,
            model,
            allowed,
            client,
        }
    }
}

fn stale() -> Failure {
    Failure::Conflict("任务关联或工作环境已变化，请重新选择".into())
}

impl<P, W> TaskChoice<'_, P, W> {
    /// Supply the exact InspectLocation key and request, plus the current
    /// host grant. A missing receipt cannot initiate a fresh inspection.
    pub fn bind(
        self,
        task: (&str, i64),
        readiness: (&str, i64),
        input: LocationInput<'_>,
    ) -> Result<TaskBinding, Failure> {
        let route = self.model.route();
        let env = &self.model.basis().harness;
        if !self.who.online
            || self.who.actor_kind != "user"
            || self.who.actor_id != self.who.user_id
            || self.who.scope != route.scope_id
            || self.who.source_id != env.source_id
            || self.who.account_id != env.account_id
            || self.who.profile_id != env.profile_id
            || self.who.grant_expires_at <= self.now
        {
            return Err(Failure::Denied);
        }
        // A fork carries a history prefix. Neither history transfer nor
        // material disclosure follows from assignment.
        if !route.material_ids.is_empty() || route.source_session_id.is_some() {
            return Err(Failure::Denied);
        }
        let version = self.data_version()?;
        let location = self.location(input)?;
        let project = location.project_id.as_deref().ok_or(Failure::Denied)?;
        let project_revision = location.project_revision.ok_or(Failure::Denied)?;
        let target = self
            .core
            .with_chat(self.who, self.now, None, None, |chat| {
                chat.selected_target(&self.who.chat_auth(), &route.chat_id)
            })
            .map_err(|_| Failure::Denied)?
            .ok_or_else(stale)?;
        if target.route_id != route.id {
            return Err(stale());
        }
        let (chat_link, bot_link) = self.core.with_project(self.who, "read", |domain, _| {
            domain.binding_links(
                (project, project_revision),
                task,
                &route.chat_id,
                target.bot_id.as_deref(),
            )
        })?;
        let (selection, bot_revision) = self.selection(&target, &location)?;
        self.check_environment(&target)?;
        let (revision, ready) = self
            .core
            .compose_task_readiness(self.who, task.0, readiness.0)?;
        if revision != readiness.1 || self.data_version()? != version {
            return Err(stale());
        }
        if !ready {
            return Err(Failure::Blocked("任务当前无法接手".into()));
        }
        Ok(TaskBinding {
            task_revision: task.1,
            scope: readiness.0.into(),
            graph_revision: revision,
            chat_link,
            bot_link,
            target,
            selection,
            bot_revision,
            location,
            location_grant_revision: input.2.revision,
            route: route.clone(),
            generation: self.model.basis().scope.generation,
            reader: self.who.reader(),
            grant_revision: self.who.grant_revision,
        })
    }

    /// Re-read the *current* choice before separately checking permission.
    /// Success neither reserves a writer nor authorizes a dispatch.
    pub fn verify(
        self,
        prior: &TaskBinding,
        task: (&str, i64),
        readiness: (&str, i64),
        input: LocationInput<'_>,
    ) -> Result<(), Failure> {
        if self.bind(task, readiness, input)? != *prior {
            return Err(stale());
        }
        Ok(())
    }

    // Harness and readiness each take their own read transaction. Reject
    // interleaved commits from other connections rather than mix snapshots.
    fn data_version(&self) -> Result<i64, Failure> {
        self.core
            .db
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .map_err(|_| Failure::Unknown)
    }

    fn location(&self, (key, req, grant): LocationInput<'_>) -> Result<WorkLocation, Failure> {
        let route = self.model.route();
        if req
            .harness_id
            .as_ref()
            .is_some_and(|id| id != &route.harness_id)
        {
            return Err(stale());
        }
        let result = self
            .core
            .compose_materials_inspect_location(
                self.who,
                self.now,
                key,
                req,
                std::slice::from_ref(grant),
                None,
            )
            .map_err(|_| Failure::Denied)?;
        let LocationOutcome::Verified(location) = result else {
            return Err(stale());
        };
        if self.model.basis().scope.location_id.as_ref() != Some(&location.id) {
            return Err(stale());
        }
        Ok(location)
    }

    // Project has no copy of the Chat selection counter, lifecycle
    // revision or the resolved directory of the selected Harness scope.
    fn selection(
        &self,
        target: &ChatTarget,
        location: &WorkLocation,
    ) -> Result<(i64, Option<i64>), Failure> {
        let (selection, selected_location, facts, bot_revision): (
            i64,
            Option<String>,
            String,
            Option<i64>,
        ) = self
            .core
            .db
            .query_row(
                "SELECT s.selection,c.location_id,h.facts,b.revision
                 FROM chat_chats c JOIN chat_selection s ON s.chat_id=c.id
                 JOIN harness_scope h ON h.chat_id=c.id AND h.id=?3
                 LEFT JOIN coordination_bot b ON b.id=?4
                 WHERE c.id=?1 AND c.target_id=?2 AND c.state='active' AND s.selection>0",
                (
                    &target.chat_id,
                    &target.id,
                    self.who.scope(),
                    &target.bot_id,
                ),
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .map_err(|_| Failure::Denied)?;
        let scope: ScopeFacts = serde_json::from_str(&facts).map_err(|_| Failure::Unknown)?;
        if selected_location.as_ref().or(target.location_id.as_ref()) != Some(&location.id)
            || scope.host_id != location.host_id
            || scope.root_id != location.root_id
            || scope.directory_id != location.directory_id
            || bot_revision.is_some() != target.bot_id.is_some()
        {
            return Err(stale());
        }
        Ok((selection, bot_revision))
    }

    fn check_environment(&self, target: &ChatTarget) -> Result<(), Failure> {
        let now = iso8601(self.now);
        match (target.bot_id.as_deref(), target.bot_config_version) {
            (Some(id), Some(version)) => {
                self.core
                    .compose_bot_environment(
                        self.who,
                        &now,
                        (id, version),
                        self.model,
                        self.allowed,
                        self.client,
                    )
                    .map_err(|_| stale())?;
            }
            (None, None) => {
                self.core
                    .harness_check_model(&now, self.model, self.allowed, self.client, None)
                    .map_err(|_| stale())?;
            }
            _ => return Err(stale()),
        }
        Ok(())
    }
}
