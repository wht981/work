use super::caller_for_session;
use super::effective_read_grant;
use super::now_ms_of;
use crate::compose::SessionPrincipal;
use crate::coordination::ActorContext;
use crate::dispatch::DispatchCaller;
use crate::dispatch::ExecutionPort;
use crate::dispatch::ReconcilePort;
use handoff::api::ApiError;
use std::cell::RefCell;

/// Execution bridge for coordination's three-phase plans. Holds shared `&Core`
/// and port handles only in short phases (between precheck and commit).
pub struct CoreExecutionBridge<'a, P, W> {
    pub(crate) core: &'a crate::Core<P, W>,
    pub(crate) session: &'a SessionPrincipal,
    pub(crate) now: i64,
    pub(crate) exec_port: RefCell<Option<&'a mut dyn ExecutionPort>>,
    pub(crate) reconcile_port: RefCell<Option<&'a mut dyn ReconcilePort>>,
}

impl<P, W> CoreExecutionBridge<'_, P, W> {
    fn caller_from_actor(
        &self,
        actor: &ActorContext,
        extra_perm: &str,
    ) -> Result<DispatchCaller, ApiError> {
        if !actor.verified
            || actor.user_id != self.session.user_id
            || !self.session.has(extra_perm)
            || !actor.has(extra_perm)
        {
            return Err(ApiError::new(
                handoff::api::code::NOT_PERMITTED,
                "桥接主体或权限与受信会话不一致。",
                None,
                &["由当前会话本人操作"],
            ));
        }
        let perms: Vec<String> = actor
            .permissions
            .iter()
            .filter(|p| self.session.has(p))
            .cloned()
            .collect();
        Ok(DispatchCaller {
            source_id: actor.source_id.clone(),
            actor_id: actor.user_id.clone(),
            account_id: actor.account_id.clone(),
            profile_id: actor.profile_id.clone(),
            permissions: perms,
            manager: false,
        })
    }
}

impl<P, W> crate::coordination::ExecutionCoordinationPort for CoreExecutionBridge<'_, P, W> {
    fn run(&self, run_id: &str) -> Option<handoff::api::execution::Run> {
        if !self.session.has("read") {
            return None;
        }
        if let Some((revoked, exp_ms, _)) = effective_read_grant(
            &self.core.db,
            None,
            &self.session.account_id,
            &self.session.profile_id,
            now_ms_of(self.now),
        ) {
            if revoked || exp_ms <= now_ms_of(self.now) {
                return None;
            }
        }
        let caller = caller_for_session(self.session, &self.session.source_id);
        let view = self
            .core
            .execution_read_run(
                &caller,
                &handoff::api::execution::ReadRun {
                    request_id: None,
                    run_id: Some(run_id.to_string()),
                    message_id: None,
                },
            )
            .ok()?;
        view.runs.into_iter().find(|r| r.id == run_id)
    }

    fn link_run_origin(&mut self, child_run_id: &str, parent_run_id: &str) -> Result<(), ApiError> {
        self.core
            .execution_link_run_origin(child_run_id, parent_run_id, None)
    }

    fn return_tool_result(
        &mut self,
        actor: &ActorContext,
        now: &str,
        req: &handoff::api::execution::ReturnToolResult,
    ) -> Result<handoff::api::execution::ToolReturn, ApiError> {
        let caller = self.caller_from_actor(actor, "disclose")?;
        let mut r = req.clone();
        r.request_id = format!("{}:return", req.request_id);
        let mut guard = self.exec_port.borrow_mut();
        let port = guard.as_deref_mut().ok_or_else(|| {
            ApiError::new(
                handoff::api::code::CAPABILITY_MISSING,
                "交还执行端口未接入。",
                None,
                &["保留报告"],
            )
        })?;
        self.core
            .execution_return_tool_result(&caller, now, &r, port)
            .map(|v| v.tool_return)
    }

    fn reconcile_tool_return(
        &mut self,
        actor: &ActorContext,
        now: &str,
        req: &handoff::api::execution::ReconcileToolReturn,
    ) -> Result<crate::coordination::ReturnReconcileOutcome, ApiError> {
        let caller = self.caller_from_actor(actor, "external_read")?;
        let mut r = req.clone();
        r.request_id = format!("{}:reconcile-return", req.request_id);
        let mut guard = self.reconcile_port.borrow_mut();
        let port = guard.as_deref_mut().ok_or_else(|| {
            ApiError::new(
                handoff::api::code::CAPABILITY_MISSING,
                "交还核对端口未接入。",
                None,
                &["保持未知"],
            )
        })?;
        self.core
            .execution_reconcile_tool_return(&caller, now, &r, port)
            .map(|v| crate::coordination::ReturnReconcileOutcome {
                tool_return: v.tool_return,
                queried: v.queried,
            })
    }
}
