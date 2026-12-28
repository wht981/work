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
        f: impl FnOnce(&mut ComposedChat<'_, P, W>) -> T,
    ) -> T {
        let registration = super::ports::ChatRegistration {
            core: self,
            prepared: Default::default(),
            enabled: exec_port.is_some(),
        };
        let harness = ChatHarnessAdapter {
            db: &registration,
            session,
            now,
        };
        let exec = ChatExecAdapter {
            core: self,
            prepared: &registration.prepared,
            session,
            now,
            exec_port: RefCell::new(exec_port.map(|p| &mut *p as &mut dyn ExecutionPort)),
            reconcile_port: RefCell::new(reconcile_port.map(|p| &mut *p as &mut dyn ReconcilePort)),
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
                   AND s.actor_id=?4 AND s.source_id=?5 AND g.scope_revision=s.revision
                   AND EXISTS(SELECT 1 FROM harness_env e WHERE e.id=?6 AND e.source_id=s.source_id
                     AND e.account_id=s.account_id AND e.profile_id=s.profile_id AND e.generation=s.generation)",
                params![
                    grant_id,
                    session.account_id,
                    session.profile_id,
                    session.actor_id,
                    session.source_id,
                    harness_id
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
        let matched = self.db
            .execute(
                "INSERT INTO compose_grant_binding(grant_id, scope_id, harness_id, model_id, generation, source_id, account_id, profile_id)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(grant_id) DO UPDATE SET
                    scope_id=excluded.scope_id
                 WHERE scope_id=excluded.scope_id AND harness_id=excluded.harness_id
                   AND model_id=excluded.model_id AND generation=excluded.generation
                   AND source_id=excluded.source_id AND account_id=excluded.account_id
                   AND profile_id=excluded.profile_id",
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
        if matched != 1 {
            return Err(err_invalid("已绑定的执行许可不可换环境或模型。"));
        }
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

// Registration and each external boundary share these checks. The caller
// holds the Core's immediate transaction. A historical read/reconcile never
// goes through this current-selection gate.
impl<P, W> crate::Core<P, W> {
    pub(crate) fn compose_chat_send_current(&self, run_id: &str, now_ms: i64) -> bool {
        let pins = "SELECT c.id,c.revision,c.target_revision,c.target_id,c.location_id,c.source_chat_id,
                    c.cutoff_message_id,c.cutoff_revision,t.route_id,t.options_id,t.location_id
             FROM dispatch_run d JOIN compose_attempt_link l ON l.run_id=d.id
             JOIN chat_attempts a ON a.request_id=l.chat_request_id
             JOIN chat_chats c ON c.id=a.chat_id AND c.state='active'
             JOIN chat_targets t ON t.id=c.target_id AND t.chat_id=c.id AND t.route_id=a.route_id
             JOIN chat_selection x ON x.chat_id=c.id AND x.selection=a.selection
             JOIN chat_messages m ON m.id=a.message_id AND m.chat_id=c.id
             WHERE d.id=?1 AND a.writer=1 AND a.state='unknown'
               AND a.chat_id=d.chat_id AND a.message_id=d.message_id
               AND l.dispatch_request_id=d.request_id AND l.grant_id=d.grant_id AND l.scope_id=d.scope_id
               AND a.generation=d.generation AND m.source='user' AND m.author_id=d.actor_id
               AND coalesce(m.target_id,c.target_id)=t.id AND t.bot_id IS NULL
               AND a.principal=json_array(d.actor_id,d.account_id,d.profile_id)
               AND json_extract(a.frozen,'$.sourceId')=d.source_id
               AND json_extract(a.frozen,'$.accountId')=d.account_id
               AND json_extract(a.frozen,'$.profileId')=d.profile_id
               AND json_extract(a.frozen,'$.routeId')=a.route_id
               AND json_extract(a.frozen,'$.messageId')=m.id
               AND json_extract(a.frozen,'$.requestId')=a.request_id
               AND json_extract(a.frozen,'$.thread')=d.route_ref
               AND json_extract(a.frozen,'$.messageRevision')=m.revision
               AND json_extract(a.frozen,'$.text')=m.text
               AND json_extract(a.frozen,'$.referenceIds')=json(m.reference_ids)";
        let Ok((chat, target)) = self.db.query_row(pins, [run_id], |r| {
            let id: String = r.get(0)?;
            let target_id: String = r.get(3)?;
            let chat = crate::harness::ChatPin {
                id: id.clone(),
                revision: r.get(1)?,
                target_revision: r.get(2)?,
                target_id: Some(target_id.clone()),
                location_id: r.get(4)?,
                source_chat_id: r.get(5)?,
                cutoff_message_id: r.get(6)?,
                cutoff_revision: r.get(7)?,
            };
            let target = crate::harness::ChatTargetPin {
                id: target_id,
                chat_id: id,
                route_id: r.get(8)?,
                options_id: r.get(9)?,
                bot_id: None,
                bot_config_version: None,
                location_id: r.get(10)?,
            };
            Ok((chat, target))
        }) else {
            return false;
        };
        let Ok(route) = self.harness_resolve_target(&chat, &target) else {
            return false;
        };
        self.chat_scope_matches(run_id, &route.id, now_ms)
    }

    // chat.send uses immutable SessionRoute -> model/catalog and
    // Message -> revision/content. Catalog actions are a necessary bound.
    // Trusted selection must also check the host's per-model observation.
    // Legacy opaque thread aliases are only
    // meaningful on the original, unambiguous first turn.
    fn chat_scope_matches(&self, run_id: &str, route_id: &str, now_ms: i64) -> bool {
        self.db.query_row(
            "SELECT EXISTS(
             SELECT 1 FROM dispatch_run d JOIN dispatch_scope s ON s.id=d.scope_id
             JOIN compose_grant_binding b ON b.scope_id=s.id AND b.grant_id=d.grant_id
             JOIN compose_attempt_link l ON l.run_id=d.id
             JOIN chat_attempts a ON a.request_id=l.chat_request_id
             JOIN harness_route r ON r.id=?2 AND r.chat_id=d.chat_id AND r.harness_id=d.harness_id
             JOIN harness_env e ON e.id=r.harness_id AND e.generation=r.generation
             JOIN harness_caps k ON k.id=r.capabilities_id AND k.harness_id=e.id AND k.scope_id=r.scope_id
             JOIN chat_catalog c ON c.chat_id=d.chat_id AND c.selection=a.selection AND c.route_id=r.id
             WHERE d.id=?1 AND b.harness_id=e.id AND b.model_id=r.model_id
               AND b.source_id=e.source_id AND b.account_id=e.account_id AND b.profile_id=e.profile_id
               AND d.source_id=e.source_id AND d.account_id=e.account_id AND d.profile_id=e.profile_id
               AND b.generation=e.generation AND d.generation=e.generation AND c.generation=e.generation
               AND json_extract(a.frozen,'$.modelId')=r.model_id
               AND k.revision=s.capability_revision AND k.revision=c.revision
               AND julianday(k.observed_at)<=julianday(?3/1000,'unixepoch')
               AND k.expires_at_ms>?3 AND c.complete=1 AND c.expires_at*1000>?3
               AND EXISTS(SELECT 1 FROM json_each(k.model_ids) WHERE value=r.model_id)
               AND (r.mode='new' OR (r.mode='resume' AND EXISTS(
                    SELECT 1 FROM harness_session h WHERE h.id=r.session_id AND h.state='bound'
                      AND h.harness_id=e.id AND h.chat_id=r.chat_id)))
               AND ((s.action='chat.send' AND s.origin_id=d.chat_id AND s.route_ref=r.id
                 AND EXISTS(SELECT 1 FROM json_each(k.actions) WHERE value=r.mode)
                 AND EXISTS(SELECT 1 FROM json_each(k.actions) WHERE value='send')
                 AND s.target_id=d.message_id AND s.target_version=CAST(json_extract(a.frozen,'$.messageRevision') AS TEXT)
                 AND s.content_ref=s.target_id||'@'||s.target_version)
                 OR (s.action IN ('execute','execute-chat') AND s.route_ref<>r.id
                   AND a.selection=1 AND json_extract(a.frozen,'$.messageRevision')=1
                   AND (SELECT count(*) FROM harness_route WHERE harness_id=e.id)=1
                   AND (SELECT count(*) FROM chat_messages WHERE chat_id=d.chat_id AND source='user')=1))
             )",
            params![run_id, route_id, now_ms], |r| r.get(0),
        ).unwrap_or(false)
    }
}

// Test-only assembly through the public Harness entry points.
#[cfg(test)]
pub(super) mod fixture {
    use crate::compose::SessionPrincipal;
    use crate::harness::{
        ClientObservation, HarnessPort, ModelObservation, ReadGrantInput, ScopeFacts,
    };
    use handoff::api::harness::{
        Harness, PreviewSessionRoute, RefreshHarnessCapabilities, SessionRoute,
    };
    use std::path::Path;
    fn register_environment(
        core: &mut crate::Core,
        s: &SessionPrincipal,
        chat: &str,
        env: &str,
        end: &str,
    ) -> crate::harness::ScopeSnapshot {
        core.harness_register(
            &Harness {
                id: env.into(),
                revision: 1,
                display_name: env.into(),
                source_id: s.source_id().into(),
                account_id: s.account_id().into(),
                profile_id: s.profile_id().into(),
                client_version: "1".into(),
                protocol_version: "1".into(),
            },
            None,
        )
        .unwrap();
        let choice = core
            .harness_select_scope(
                chat,
                env,
                None,
                ScopeFacts {
                    online: true,
                    compatible: true,
                    bounded: true,
                    can_create_independent: true,
                    disclose_ok: true,
                    host_id: "host".into(),
                    root_id: "root".into(),
                    directory_id: "directory".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        core.harness_register_read_grant(&ReadGrantInput {
            id: format!("rg-{env}"),
            source_id: s.source_id().into(),
            account_id: s.account_id().into(),
            profile_id: s.profile_id().into(),
            expires_at: end.into(),
        })
        .unwrap();
        choice
    }

    pub(in crate::compose) fn model_route(
        core: &mut crate::Core,
        s: &SessionPrincipal,
        chat: &str,
        env: &str,
        now: &str,
        end: &str,
        port: &mut impl HarnessPort,
    ) -> SessionRoute {
        let choice = register_environment(core, s, chat, env, end);
        let caps = core
            .harness_refresh_capabilities(
                port,
                now,
                &RefreshHarnessCapabilities {
                    request_id: format!("refresh-{env}"),
                    harness_id: env.into(),
                    scope_id: choice.scope_id.clone(),
                    selection: choice.selection,
                },
            )
            .unwrap()
            .capabilities;
        let path = Path::new("/fixture/bin/client");
        let discover = |actions: &[&str]| {
            let client = ClientObservation {
                source_id: s.source_id(),
                executable: Some(path),
                account_id: Some(s.account_id()),
                profile_id: s.profile_id(),
                client_version: "1",
                protocol_version: "1",
                generation: 1,
                online: true,
                verified_at: now,
                expires_at: end,
                model: Some(ModelObservation {
                    capabilities_id: &caps.id,
                    revision: caps.revision,
                    model_id: "m7",
                    actions,
                }),
            };
            core.harness_discover(now, &choice, &[(s.source_id(), path)], &client, None)
                .unwrap()
        };
        // A catalog that mentions send does not grant it to every model.
        assert_eq!(discover(&["new"]).actions, ["new"]);
        let verified = discover(&["new", "send"]);
        assert!(verified.actions.iter().any(|a| a == "new"));
        assert!(verified.actions.iter().any(|a| a == "send"));
        let route = core
            .harness_preview_route(
                now,
                &PreviewSessionRoute {
                    chat_id: chat.into(),
                    harness_id: env.into(),
                    selection: choice.selection,
                    mode: "new".into(),
                    scope_id: choice.scope_id,
                    model_id: verified.model_id,
                    session_id: None,
                    source_session_id: None,
                    cutoff_id: None,
                    material_ids: vec![],
                },
            )
            .unwrap()
            .route
            .unwrap();
        assert_eq!(
            Some(&route.capabilities_id),
            verified.capabilities_id.as_ref()
        );
        route
    }
}
