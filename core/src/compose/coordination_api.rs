use super::CoordFactsAdapter;
use super::CoordHostInputs;
use super::CoreExecutionBridge;
use super::SessionPrincipal;
use crate::coordination;
use crate::coordination::CoordinationDomain;
use crate::coordination::ReconcileReturnView;
use crate::coordination::StepReturnView;
use crate::coordination::StepRunLinkView;
use crate::dispatch::ExecutionPort;
use crate::dispatch::ReconcilePort;
use handoff::api::coordination::{ChangeBotState, SaveBot, SetParticipation};
use handoff::api::execution::ReturnToolResult;
use std::cell::RefCell;

// A delegated Bot session retains the user's id but is not the owner acting.
fn management_actor(
    session: &SessionPrincipal,
) -> coordination::CoordResult<coordination::ActorContext> {
    let actor = session.actor_context();
    if actor.actor_kind != "user" || session.actor_id() != actor.user_id {
        return Err(coordination::hidden());
    }
    Ok(actor)
}

impl<P, W> crate::Core<P, W> {
    /// Resolve a host-verified draft. Saving never provisions a runtime or grant.
    pub fn compose_save_bot(
        &self,
        session: &SessionPrincipal,
        inputs: &CoordHostInputs,
        now: &str,
        req: &SaveBot,
    ) -> coordination::CoordResult<coordination::BotSaveResult> {
        let facts = CoordFactsAdapter::for_core(self, session, inputs);
        CoordinationDomain::new(&facts).save_bot(&self.db, &management_actor(session)?, now, req)
    }

    /// Copy exactly (bot_id, config_version) from the config view, including
    /// an explicitly selected older version. The new identity belongs to the caller.
    pub fn compose_copy_bot(
        &self,
        session: &SessionPrincipal,
        inputs: &CoordHostInputs,
        now: &str,
        (bot_id, version): (&str, i64),
        request_id: &str,
        name: &str,
    ) -> coordination::CoordResult<coordination::BotSaveResult> {
        let facts = CoordFactsAdapter::for_core(self, session, inputs);
        CoordinationDomain::new(&facts).copy_bot(
            &self.db,
            &management_actor(session)?,
            now,
            (session.scope(), bot_id, version),
            request_id,
            name,
        )
    }

    pub fn compose_change_bot_state(
        &self,
        session: &SessionPrincipal,
        inputs: &CoordHostInputs,
        now: &str,
        req: &ChangeBotState,
    ) -> coordination::CoordResult<coordination::ChangeBotStateResult> {
        let facts = CoordFactsAdapter::for_core(self, session, inputs);
        CoordinationDomain::new(&facts).change_bot_state(
            &self.db,
            &management_actor(session)?,
            now,
            req,
        )
    }

    pub fn compose_set_participation(
        &self,
        session: &SessionPrincipal,
        inputs: &CoordHostInputs,
        now: &str,
        req: &SetParticipation,
    ) -> coordination::CoordResult<coordination::SetParticipationResult> {
        let facts = CoordFactsAdapter {
            db: &self.db,
            session,
            inputs,
        };
        let d = CoordinationDomain::new(&facts);
        d.set_participation(&self.db, &session.actor_context(), now, req)
    }

    pub fn compose_read_coordination(
        &self,
        session: &SessionPrincipal,
        inputs: &CoordHostInputs,
        now: &str,
        req: &handoff::api::coordination::ReadCoordination,
    ) -> coordination::CoordResult<coordination::ReadCoordinationResult> {
        let facts = CoordFactsAdapter {
            db: &self.db,
            session,
            inputs,
        };
        let d = CoordinationDomain::new(&facts);
        d.read_coordination(&self.db, &session.actor_context(), now, req)
    }

    pub fn compose_coord_link_step_run<'a>(
        &'a self,
        session: &'a SessionPrincipal,
        inputs: &'a CoordHostInputs,
        now: &str,
        proposal_id: &str,
        step_id: &str,
        child_run_id: &str,
        exec_port: Option<&'a mut dyn ExecutionPort>,
    ) -> coordination::CoordResult<StepRunLinkView> {
        let facts = CoordFactsAdapter {
            db: &self.db,
            session,
            inputs,
        };
        let d = CoordinationDomain::new(&facts);
        let actor = session.actor_context();
        let bridge = CoreExecutionBridge {
            core: self,
            session,
            now: self.rfc3339_secs(now),
            exec_port: RefCell::new(exec_port),
            reconcile_port: RefCell::new(None),
        };
        let plan = d.link_step_run_precheck(
            &self.db,
            &actor,
            now,
            proposal_id,
            step_id,
            child_run_id,
            &bridge,
        )?;
        let mut bridge = bridge;
        plan.apply_bridge(&mut bridge)?;
        d.link_step_run_commit(&self.db, &actor, now, &plan)
    }

    pub fn compose_coord_return_to_origin<'a>(
        &'a self,
        session: &'a SessionPrincipal,
        inputs: &'a CoordHostInputs,
        now: &str,
        step_id: &str,
        req: &ReturnToolResult,
        exec_port: &'a mut dyn ExecutionPort,
    ) -> coordination::CoordResult<StepReturnView> {
        let facts = CoordFactsAdapter {
            db: &self.db,
            session,
            inputs,
        };
        let d = CoordinationDomain::new(&facts);
        let actor = session.actor_context();
        let mut bridge = CoreExecutionBridge {
            core: self,
            session,
            now: self.rfc3339_secs(now),
            exec_port: RefCell::new(Some(exec_port)),
            reconcile_port: RefCell::new(None),
        };
        match d.return_to_origin_precheck(&self.db, &actor, now, step_id, req)? {
            coordination::ReturnOriginPlan::Replay(mut view) => {
                view.replayed = true;
                Ok(view)
            }
            coordination::ReturnOriginPlan::Ready(ready) => {
                let tr = ready.run_bridge(&actor, now, &mut bridge)?;
                d.return_to_origin_commit(&self.db, &actor, now, &ready, &tr)
            }
        }
    }

    pub fn compose_coord_reconcile_tool_return<'a>(
        &'a self,
        session: &'a SessionPrincipal,
        inputs: &'a CoordHostInputs,
        now: &str,
        req: &handoff::api::execution::ReconcileToolReturn,
        reconcile_port: &'a mut dyn ReconcilePort,
    ) -> coordination::CoordResult<ReconcileReturnView> {
        let facts = CoordFactsAdapter {
            db: &self.db,
            session,
            inputs,
        };
        let d = CoordinationDomain::new(&facts);
        let actor = session.actor_context();
        let mut bridge = CoreExecutionBridge {
            core: self,
            session,
            now: self.rfc3339_secs(now),
            exec_port: RefCell::new(None),
            reconcile_port: RefCell::new(Some(reconcile_port)),
        };
        match d.reconcile_tool_return_precheck(&self.db, &actor, now, req)? {
            coordination::ReconcileReturnPlan::Replay(mut view) => {
                view.replayed = true;
                Ok(view)
            }
            coordination::ReconcileReturnPlan::Query(qplan) => {
                let outcome = qplan.run_bridge(&actor, now, &mut bridge)?;
                d.reconcile_tool_return_commit(&self.db, &actor, now, &qplan, &outcome)
            }
        }
    }
}
