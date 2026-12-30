//! Trusted projections for a single memory. No dispatcher, approval write,
//! external I/O, or cached content in the pending choice.
use super::{
    params, ActorContext, Connection, CoordFactsAdapter, CoordHostInputs, OptionalExtension,
    SessionPrincipal,
};
use crate::chat::{ChatHarnessPort, RouteSnapshot};
use crate::compose::{ChatHarnessAdapter, MaterialsAccessAdapter};
use crate::coordination::{
    self, db_err, expired, hidden, stale, withdrawn, ChangeBotMemoryResult, CoordResult,
    CoordinationDomain, CoordinationFactsPort,
};
use crate::materials::{AccessPort, AccessRequest, AccessVerdict};
use handoff::api::{
    chat::ChatTarget,
    coordination::{BotMemory, ChangeBotMemory},
};

// The existing facts port knows if a reference is versioned. For Core's mutable
// material source IDs also resolve the exact revision on the caller's snapshot.
impl dyn CoordinationFactsPort + '_ {
    pub(crate) fn memory_source_revision(
        &self,
        db: &Connection,
        actor: &ActorContext,
        source: &str,
        scope: &str,
    ) -> CoordResult<i64> {
        let access = self.source_access(actor, source, scope);
        if access.revoked {
            return Err(withdrawn("记忆来源已撤回。"));
        }
        if !access.versioned {
            return Err(coordination::clarify("来源缺少可核实版本。"));
        }
        if !access.readable {
            return Err(hidden());
        }
        let registered: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master
             WHERE type='table' AND name='files_sources')",
                [],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        if !registered {
            // Standalone coordination stores use immutable versioned sourceRef
            // values from the port. These cannot enter Core's disclosure path.
            return Ok(0);
        }
        db.query_row(
            "SELECT revision FROM files_sources WHERE id=?1 AND owner_actor=?2
             AND owner_account=?3 AND state='available' AND revision>0",
            params![source, actor.user_id, actor.account_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?
        .ok_or_else(hidden)
    }
}

/// A move-only local preview. It cannot be reconstructed from IPC or used as
/// consent. It retains no content reference between preview and consumption.
#[derive(PartialEq)]
pub struct PendingBotMemory {
    target: ChatTarget,
    selection: i64,
    route: RouteSnapshot,
    bot_revision: i64,
    memory: BotMemory,
    source_revision: i64,
    user: String,
    archive: String,
    purpose: String,
    grant_revision: i64,
    read_revision: i64,
}

impl PendingBotMemory {
    pub fn target(&self) -> &ChatTarget {
        &self.target
    }
    pub fn route(&self) -> &RouteSnapshot {
        &self.route
    }
    pub fn selection(&self) -> i64 {
        self.selection
    }
    pub fn memory(&self) -> &BotMemory {
        &self.memory
    }
    pub fn source_revision(&self) -> i64 {
        self.source_revision
    }
    pub fn purpose(&self) -> &str {
        &self.purpose
    }
}

impl CoordFactsAdapter<'_> {
    fn current_target(
        &self,
        chat_id: &str,
        now: i64,
    ) -> CoordResult<(ChatTarget, i64, RouteSnapshot)> {
        let query = "SELECT t.id,t.route_id,t.options_id,t.bot_id,t.bot_config_version,
                            COALESCE(c.location_id,t.location_id),s.selection
                     FROM chat_chats c JOIN chat_targets t ON t.id=c.target_id AND t.chat_id=c.id
                     JOIN chat_selection s ON s.chat_id=c.id
                     JOIN harness_route r ON r.id=t.route_id AND r.chat_id=c.id
                     JOIN coordination_bot_config cfg ON cfg.bot_id=t.bot_id
                          AND cfg.version=t.bot_config_version
                     WHERE c.id=?1 AND c.state='active' AND s.selection>0 AND r.scope_id=?2
                     AND (cfg.harness_id IS NULL OR cfg.harness_id=r.harness_id)
                     AND (cfg.model_ref IS NULL OR cfg.model_ref=r.model_id)
                     AND NOT EXISTS(SELECT 1 FROM chat_tombstones WHERE id=c.id)";
        let (target, selection) = self
            .db
            .query_row(query, [chat_id, &self.session.scope], |r| {
                let target = ChatTarget {
                    id: r.get(0)?,
                    chat_id: chat_id.into(),
                    route_id: r.get(1)?,
                    options_id: r.get(2)?,
                    bot_id: r.get(3)?,
                    bot_config_version: r.get(4)?,
                    location_id: r.get(5)?,
                };
                Ok((target, r.get(6)?))
            })
            .optional()
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let session = self.session;
        let harness = ChatHarnessAdapter {
            db: self.db,
            session,
            now,
        };
        let route = harness.route(&target.route_id).ok_or_else(hidden)?;
        if route.chat_id != chat_id
            || route.source_id != session.source_id
            || route.account_id != session.account_id
            || route.profile_id != session.profile_id
        {
            return Err(hidden());
        }
        Ok((target, selection, route))
    }

    fn access_revision(
        &self,
        now: i64,
        permission: &str,
        source: &str,
        target: &ChatTarget,
    ) -> CoordResult<i64> {
        let session = self.session;
        let access = MaterialsAccessAdapter {
            db: self.db,
            session,
            now,
        };
        let request = AccessRequest {
            actor: session.actor_id.clone(),
            action: "ReadCoordination".into(),
            permission: permission.into(),
            source_id: Some(source.into()),
            scope_id: Some(session.scope.clone()),
            object_id: None,
            destination_id: Some(target.route_id.clone()),
            purpose_id: Some(session.purpose.clone()),
        };
        match access.authorize(&request) {
            AccessVerdict::Granted {
                account_id,
                revision,
            } if account_id == session.account_id && revision > 0 => Ok(revision),
            AccessVerdict::Expired => Err(expired("来源许可已过期。")),
            AccessVerdict::Revoked => Err(withdrawn("来源许可已撤回。")),
            _ => Err(hidden()),
        }
    }

    fn resolve(
        &self,
        now: &str,
        chat_id: &str,
        id: &str,
        source_revision: i64,
    ) -> CoordResult<(PendingBotMemory, String)> {
        let session = self.session;
        let domain = CoordinationDomain::new(self);
        let actor = session.actor_context();
        let secs = domain.memory_session_time(&actor, now)?;
        if session.actor_kind != "user"
            || session.purpose.trim().is_empty()
            || session.archive.trim().is_empty()
        {
            return Err(hidden());
        }
        let (target, selection, route) = self.current_target(chat_id, secs)?;
        let (mut memory, bot_revision) = domain.selected_memory(
            self.db,
            &actor,
            now,
            &target,
            &session.scope,
            id,
            source_revision,
        )?;
        let read_revision = self.access_revision(secs, "read", &memory.source_ref, &target)?;
        let content = memory.content_ref.take().ok_or_else(hidden)?;
        Ok((
            PendingBotMemory {
                target,
                selection,
                route,
                bot_revision,
                memory,
                source_revision,
                user: session.user_id.clone(),
                archive: session.archive.clone(),
                purpose: session.purpose.clone(),
                grant_revision: session.grant_revision,
                read_revision,
            },
            content,
        ))
    }
}

impl<P, W> crate::Core<P, W> {
    /// The host supplies the source revision observed for the draft. Deletion
    /// needs no live source or draft.
    pub fn compose_change_bot_memory(
        &self,
        session: &SessionPrincipal,
        inputs: &CoordHostInputs,
        now: &str,
        req: &ChangeBotMemory,
        source_revision: Option<i64>,
    ) -> CoordResult<ChangeBotMemoryResult> {
        let facts = CoordFactsAdapter::for_core(self, session, inputs);
        let domain = CoordinationDomain::new(&facts);
        if !matches!(
            (req.operation.as_str(), source_revision),
            ("delete", None) | ("save" | "correct", Some(1..))
        ) {
            return Err(coordination::invalid(
                "保存或纠正需明确来源版本，删除不传来源版本。",
            ));
        }
        domain.change_memory_at_revision(
            &self.db,
            &session.actor_context(),
            now,
            req,
            source_revision,
        )
    }

    /// Propagate an already committed materials withdrawal. Repeating cleanup
    /// does not revoke a new source or issue duplicate change events.
    pub fn compose_invalidate_bot_memory_source(
        &self,
        session: &SessionPrincipal,
        inputs: &CoordHostInputs,
        now: &str,
        source_id: &str,
    ) -> CoordResult<usize> {
        session.require("write")?;
        if session.actor_kind != "user" || session.actor_id != session.user_id {
            return Err(hidden());
        }
        let facts = CoordFactsAdapter::for_core(self, session, inputs);
        let domain = CoordinationDomain::new(&facts);
        domain.memory_session_time(&session.actor_context(), now)?;
        let revoked: bool = self
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM files_sources WHERE id=?1 AND state='revoked'
             AND owner_actor=?2 AND owner_account=?3)",
                params![source_id, session.actor_id, session.account_id],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        if !revoked {
            return Err(hidden());
        }
        domain.invalidate_source(&self.db, now, source_id)
    }

    pub fn compose_preview_bot_memory(
        &self,
        session: &SessionPrincipal,
        inputs: &CoordHostInputs,
        now: &str,
        chat_id: &str,
        memory_id: &str,
        source_revision: i64,
    ) -> CoordResult<PendingBotMemory> {
        let facts = CoordFactsAdapter::for_core(self, session, inputs);
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let (preview, _) = facts.resolve(now, chat_id, memory_id, source_revision)?;
        tx.commit().map_err(db_err)?;
        Ok(preview)
    }

    /// The confirmation port must check current explicit consent for this
    /// exact recipient and item. Resolve again after the port returns. Only
    /// supply a borrowed reference to the local context builder, never send.
    pub fn compose_with_bot_memory(
        &self,
        session: &SessionPrincipal,
        inputs: &CoordHostInputs,
        now: &str,
        pending: PendingBotMemory,
        confirmed: impl FnOnce(&PendingBotMemory) -> bool,
        consume: impl FnOnce(&str),
    ) -> CoordResult<()> {
        let facts = CoordFactsAdapter::for_core(self, session, inputs);
        session.require("disclose")?;
        if session.user_id != pending.user
            || session.actor_kind != "user"
            || session.account_id != pending.route.account_id
            || session.profile_id != pending.route.profile_id
            || session.source_id != pending.route.source_id
            || session.scope != pending.memory.scope_ref
            || session.archive != pending.archive
            || session.purpose != pending.purpose
            || !session.has("read")
        {
            return Err(hidden());
        }
        let domain = CoordinationDomain::new(&facts);
        let secs = domain.memory_session_time(&session.actor_context(), now)?;
        if pending.grant_revision != session.grant_revision {
            return Err(hidden());
        }
        CoordinationDomain::discard_memory_cache(&self.db, &pending.memory.id)?;
        if !confirmed(&pending) {
            return Err(hidden());
        }
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let (live, content) = facts.resolve(
            now,
            &pending.target.chat_id,
            &pending.memory.id,
            pending.source_revision,
        )?;
        if live != pending {
            return Err(stale("记忆、会话或发送目标已变化，需重新预览。"));
        }
        facts.access_revision(secs, "disclose", &live.memory.source_ref, &live.target)?;
        tx.commit().map_err(db_err)?;
        consume(&content);
        Ok(())
    }
}
