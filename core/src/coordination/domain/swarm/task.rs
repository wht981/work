//! Admission for a single human-selected local step. Use the same durable
//! step link as the multi-worker path. A link is never a new grant.
use super::*;
use crate::dispatch::{
    DispatchCaller, ExecutionPort, GrantDecisionView, ReceiptObservation, ReconcilePort,
    ReconcileRequest, ReconcileView, ReturnProof, ReturnReconcileRequest, SubmitView,
};
use crate::project::{
    DeliveryEvidencePort, DenyAllAccess, NullTargetCatalog, ProjectDomain, PHASE_PENDING,
};
use handoff::api::project::ReadTask;
use handoff::api::{
    execution::{DecideExecutionGrant, ReadExecutionScope, ReconcileRun},
    ApiError,
};

// No database transaction may span the external read. Drop a reply if
// authority changes while the port is running, even after a quick resume.
struct TaskLookup<'a> {
    port: &'a mut dyn ReconcilePort,
    current: &'a dyn Fn() -> bool,
}

impl ReconcilePort for TaskLookup<'_> {
    fn supports_reconcile(&self, req: &ReconcileRequest) -> bool {
        self.port.supports_reconcile(req)
    }

    fn lookup(&mut self, req: &ReconcileRequest) -> Option<ReceiptObservation> {
        if !(self.current)() {
            return None;
        }
        let observation = self.port.lookup(req)?;
        (self.current)().then_some(observation)
    }

    fn supports_return(&self, _: &ReturnReconcileRequest) -> bool {
        false
    }
    fn lookup_return(&mut self, _: &ReturnReconcileRequest) -> Option<ReturnProof> {
        None
    }
}

fn current_task(
    db: &Connection,
    task: &str,
    delivery: &dyn DeliveryEvidencePort,
) -> CoordResult<crate::project::TaskView> {
    // Project reads dependencies and verifies their actual delivery facts
    // in this transaction. No endpoint editing or catalog rights needed.
    let project = ProjectDomain::new(db, &DenyAllAccess, &NullTargetCatalog, delivery);
    let view = project
        .read_task(&ReadTask {
            task_id: Some(task.to_owned()),
            goal_id: None,
            include_archived: false,
        })
        .map_err(|_| hidden())?
        .pop()
        .ok_or_else(hidden)?;
    if view.task.id != task {
        return Err(hidden());
    }
    Ok(view)
}

impl CoordinationDomain<'_> {
    /// Run under the Dispatch writer, including after each lease boundary.
    /// The scope identifies the choice, the one selected step and the exact
    /// task revision reviewed by the human. No inferred task or parent Run.
    fn check_task_step(
        &self,
        tx: &Transaction<'_>,
        actor: &ActorContext,
        now_ms: i64,
        scope: &ExecutionScope,
        delivery: &dyn DeliveryEvidencePort,
        registered: Option<&str>,
    ) -> CoordResult<CoordinationProposal> {
        self.require_current_human(actor, "write", now_ms)?;
        let row = proposals::step(tx, &scope.content_ref)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let proposal = proposals::proposal(tx, &row.step.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let p = proposal.prop;
        if actor.user_id != p.user_id || !self.proposal_readable(actor, &p) {
            return Err(hidden());
        }
        if p.origin_kind != "local"
            || p.step_ids.as_slice() != [row.step.id.as_str()]
            || !row.step.after.is_empty()
            || now_ms >= proposal.expires_ms
            || self.role_snapshot_stale(tx, &p, now_ms)
        {
            return Err(stale("须重新核实单任务提案与当前角色。"));
        }
        let confirmed = self.verified_step_versions(
            tx,
            actor,
            (&p, &row),
            &scope.origin_id,
            now_ms,
            registered.is_some(),
        )?;
        if confirmed.target != scope.target_version
            || row.step.target_ref != scope.target_id
            || row.step.limit_ref != scope.limits_ref
        {
            return Err(stale("目标、输入或限额不属于原选择。"));
        }
        let task = p.task_id.as_ref().ok_or_else(hidden)?;
        let view = current_task(tx, task, delivery)?;
        if view.task.revision != scope.revision
            || view.task.paused
            || view.task.phase != PHASE_PENDING
            || !view.waiting.is_empty()
        {
            return Err(stale("任务已暂停、换版或尚不可接手，须显式核对。"));
        }
        let linked = links::child_for_step(tx, &row.step.id).map_err(db_err)?;
        if linked.as_deref() != registered || reservation(tx, &row.step.id)?.is_some() {
            return Err(busy("该步骤已被其他尝试占用。"));
        }
        Ok(p)
    }

    // A historical link remains readable after pause. It does not restore
    // permission to submit or mark the task as complete.
    fn check_task_link(
        &self,
        db: &Connection,
        actor: &ActorContext,
        task: &str,
        run: &Run,
        scope: &ExecutionScope,
    ) -> CoordResult<()> {
        self.require_human(actor, "read")?;
        let link = links::step_run(db, &run.id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let p = proposals::proposal(db, &link.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?
            .prop;
        if p.user_id != actor.user_id
            || !self.proposal_readable(actor, &p)
            || !self.facts.object_visible(actor, "Task", task)
            || p.task_id.as_deref() != Some(task)
            || link.step_id != scope.content_ref
            || scope.origin_id != run.origin_id
            || run.target_version != scope.target_version
            || run.actor_id != actor.user_id
        {
            return Err(hidden());
        }
        Ok(())
    }
}

impl<P, W> crate::Core<P, W> {
    fn task_scope(
        &self,
        caller: &DispatchCaller,
        now: &str,
        scope_id: &str,
        (domain, actor): (&CoordinationDomain<'_>, &ActorContext),
        permission: &str,
    ) -> CoordResult<ExecutionScope> {
        domain.require_current_human(actor, permission, now_millis(now)?)?;
        if caller.manager
            || caller.actor_id != actor.user_id
            || caller.source_id != actor.source_id
            || caller.account_id != actor.account_id
            || caller.profile_id != actor.profile_id
            || !actor.has("disclose")
            || !caller.has("disclose")
            || !caller.has("write")
        {
            return Err(hidden());
        }
        let scope = self
            .execution_read_scope(
                caller,
                now,
                &ReadExecutionScope {
                    scope_id: scope_id.into(),
                },
            )?
            .scope;
        if scope.action != Self::TASK_EXECUTE {
            return Err(hidden());
        }
        Ok(scope)
    }

    /// Approve only after selection. The host freezes the selection request
    /// in origin_id, the single step in content_ref and task revision in revision.
    pub fn execution_decide_task_grant(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &DecideExecutionGrant,
        (domain, actor, delivery): (
            &CoordinationDomain<'_>,
            &ActorContext,
            &dyn DeliveryEvidencePort,
        ),
    ) -> CoordResult<GrantDecisionView> {
        let scope = self.task_scope(caller, now, &req.scope_id, (domain, actor), "approve")?;
        self.decide_grant(
            caller,
            now,
            req,
            Some(&|tx, ms, run| {
                domain
                    .check_task_step(tx, actor, ms, &scope, delivery, run)
                    .map(|p| p.chat_id)
            }),
        )
    }

    /// Grant spend, single writer, attempt and the original selected step
    /// commit together. No later check can recreate an execution.
    pub fn execution_submit_task(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &SubmitRun,
        (domain, actor, delivery): (
            &CoordinationDomain<'_>,
            &ActorContext,
            &dyn DeliveryEvidencePort,
        ),
        port: &mut dyn ExecutionPort,
    ) -> CoordResult<SubmitView> {
        let scope = self.task_scope(caller, now, &req.scope_id, (domain, actor), "execute")?;
        self.submit_checked_task(
            caller,
            now,
            req,
            &|tx, ms, run| {
                domain
                    .check_task_step(tx, actor, ms, &scope, delivery, run)
                    .map(|p| p.chat_id)
            },
            |tx, run| {
                let step = proposals::step(tx, &scope.content_ref)
                    .map_err(db_err)?
                    .ok_or_else(hidden)?
                    .step;
                links::step_run_insert(
                    tx,
                    &links::StepRunRow {
                        child_run_id: run.into(),
                        step_id: step.id,
                        proposal_id: step.proposal_id,
                        parent_run_id: None,
                    },
                    now,
                )
                .map_err(db_err)
            },
            port,
        )
    }

    /// Only an explicit request after the Project owner has resumed a
    /// paused task can reach the read-only port. Never recover by SubmitRun.
    pub fn execution_reconcile_task(
        &self,
        caller: &DispatchCaller,
        now: &str,
        req: &ReconcileRun,
        (original_request, task_id, approved_revision): (&str, &str, i64),
        (domain, actor, delivery): (
            &CoordinationDomain<'_>,
            &ActorContext,
            &dyn DeliveryEvidencePort,
        ),
        port: &mut dyn ReconcilePort,
    ) -> CoordResult<ReconcileView> {
        let (original, scope) = self.execution_read_task_run(
            caller,
            now,
            original_request,
            (task_id, approved_revision),
            domain,
            actor,
        )?;
        if original.id != req.run_id {
            return Err(hidden());
        }
        let now_ms = now_millis(now)?;
        let check = |tx: &Transaction<'_>, run: &Run| {
            domain.require_current_human(actor, "external_read", now_ms)?;
            if run.id != original.id || run.scope_id != scope.id {
                return Err(hidden());
            }
            domain.check_task_link(tx, actor, task_id, run, &scope)?;
            let task = current_task(tx, task_id, delivery)?.task;
            if task.paused {
                return Err(stale("任务已暂停，须由本人显式恢复再核对。"));
            }
            Ok(task.revision)
        };
        // The base Dispatch API has no transaction callback. Fence the
        // task port here until A7 can also call check inside both writers.
        let revision = || {
            let tx = self.db.unchecked_transaction().map_err(db_err)?;
            let current = check(&tx, &original)?;
            tx.commit().map_err(db_err)?;
            Ok::<_, ApiError>(current)
        };
        let expected = revision()?;
        let current = || revision().is_ok_and(|r| r == expected);
        self.execution_reconcile_run(
            caller,
            now,
            req,
            &mut TaskLookup {
                port,
                current: &current,
            },
        )
    }

    /// Local only. Resolve the actual request, spent grant and step link
    /// against the revision approved for dispatch, not today's task revision.
    pub fn execution_read_task_run(
        &self,
        caller: &DispatchCaller,
        now: &str,
        request: &str,
        task: (&str, i64),
        domain: &CoordinationDomain<'_>,
        actor: &ActorContext,
    ) -> Result<(handoff::api::execution::Run, ExecutionScope), ApiError> {
        domain.require_current_human(actor, "read", now_millis(now)?)?;
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let mut runs = self
            .execution_read_run(
                caller,
                &handoff::api::execution::ReadRun {
                    request_id: Some(request.into()),
                    run_id: None,
                    message_id: None,
                },
            )?
            .runs;
        let run = runs.pop().ok_or_else(hidden)?;
        let view = self.execution_read_scope(
            caller,
            now,
            &ReadExecutionScope {
                scope_id: run.scope_id.clone(),
            },
        )?;
        if caller.manager
            || caller.actor_id != actor.user_id
            || caller.source_id != actor.source_id
            || actor.account_id != caller.account_id
            || actor.profile_id != caller.profile_id
            || view.scope.action != Self::TASK_EXECUTE
            || view.scope.revision != task.1
            || run.request_id != request
            || !view
                .grants
                .iter()
                .any(|g| g.id == run.grant_id && g.spent_by.as_ref() == Some(&run.id))
        {
            return Err(hidden());
        }
        domain.check_task_link(&tx, actor, task.0, &run, &view.scope)?;
        tx.commit().map_err(db_err)?;
        Ok((run, view.scope))
    }
}
