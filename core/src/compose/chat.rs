use super::err_invalid;
use super::ChatExecAdapter;
use super::ChatHarnessAdapter;
use super::ComposedChat;
use super::SessionPrincipal;
use crate::dispatch::ExecutionPort;
use crate::dispatch::ReconcilePort;
use handoff::api::code;
use handoff::api::ApiError;
use rusqlite::params;
use rusqlite::OptionalExtension;
use std::cell::RefCell;

impl<P, W> crate::Core<P, W> {
    /// Short-lived `Chat` scope on the shared Core connection. The returned
    /// closure runs while `chat` borrows shared `&Connection` and `&Core`; once
    /// `f` returns, all borrows are released and `Core` can be used again.
    pub fn with_chat<'c, T>(
        &'c self,
        session: &'c SessionPrincipal,
        now: i64,
        exec_port: Option<&'c mut dyn ExecutionPort>,
        reconcile_port: Option<&'c mut dyn ReconcilePort>,
        f: impl FnOnce(&mut ComposedChat<'c, P, W>) -> T,
    ) -> T {
        let harness = ChatHarnessAdapter {
            db: &self.db,
            session,
            now,
        };
        let exec = ChatExecAdapter {
            core: self,
            session,
            now,
            exec_port: RefCell::new(exec_port),
            reconcile_port: RefCell::new(reconcile_port),
        };
        let mut chat = ComposedChat {
            db: &self.db,
            harness,
            exec,
        };
        f(&mut chat)
    }

    /// Bind an already-approved `dispatch_grant` (from explicit `decide_grant`)
    /// to chat's `(harness_id, model_id, generation)` key, persisted on disk.
    /// Never approves a grant on its own.
    pub fn compose_bind_chat_grant(
        &self,
        session: &SessionPrincipal,
        grant_id: &str,
        harness_id: &str,
        model_id: Option<&str>,
        generation: i64,
    ) -> Result<(), ApiError> {
        session.require("read")?;
        let row: Option<(String, i64, bool)> = self
            .db
            .query_row(
                "SELECT s.id, s.generation, g.revoked
                 FROM dispatch_grant g JOIN dispatch_scope s ON s.id=g.scope_id
                 WHERE g.id=?1 AND g.permission='execute' AND s.account_id=?2 AND s.profile_id=?3
                   AND s.actor_id=?4",
                params![
                    grant_id,
                    session.account_id,
                    session.profile_id,
                    session.actor_id
                ],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| ApiError::new(code::TEMPORARILY_UNAVAILABLE, e.to_string(), None, &[]))?;
        let Some((scope_id, scope_gen, revoked)) = row else {
            return Err(err_invalid("待绑定许可不是该主体已登记的 execute 许可。"));
        };
        if revoked || scope_gen != generation {
            return Err(err_invalid("许可已撤回或代次不匹配，不能绑定到当前代次。"));
        }
        self.db
            .execute(
                "INSERT INTO compose_grant_binding(grant_id, scope_id, harness_id, model_id, generation, source_id, account_id, profile_id)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(grant_id) DO UPDATE SET
                    scope_id=excluded.scope_id, harness_id=excluded.harness_id, model_id=excluded.model_id,
                    generation=excluded.generation",
                params![
                    grant_id,
                    scope_id,
                    harness_id,
                    model_id.unwrap_or(""),
                    generation,
                    session.source_id,
                    session.account_id,
                    session.profile_id
                ],
            )
            .map_err(|e| ApiError::new(code::TEMPORARILY_UNAVAILABLE, e.to_string(), None, &[]))?;
        Ok(())
    }

    /// Advance harness connection generation and the dispatch route generation
    /// together; `port=None` clears local subscription handles without native
    /// unsubscribe (only valid when the native connection is already dead).
    pub fn compose_advance_harness_generation(
        &mut self,
        harness_id: &str,
        route_ref: &str,
        now: &str,
    ) -> Result<(i64, i64), ApiError> {
        let g1 = self.harness_advance_generation(harness_id, None, now)?;
        let g2 = self.execution_advance_route_generation(route_ref)?;
        Ok((g1, g2))
    }

    /// Pure read helper for target route pins using harness's `harness_resolve_target`.
    pub fn compose_resolve_chat_route(
        &self,
        chat: &handoff::api::chat::Chat,
        target: &handoff::api::chat::ChatTarget,
    ) -> Result<handoff::api::harness::SessionRoute, ApiError> {
        let pin = crate::harness::ChatPin::from(chat);
        let tpin = crate::harness::ChatTargetPin::from(target);
        self.harness_resolve_target(&pin, &tpin)
    }
}
