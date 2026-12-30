use super::{bots, memory};
use crate::coordination::{
    db_err, expired, hidden, stale, withdrawn, ActorContext, CoordResult, CoordinationDomain,
    BOT_ENABLED,
};
use handoff::api::{chat::ChatTarget, coordination::BotMemory};
use rusqlite::Connection;

impl CoordinationDomain<'_> {
    pub(super) fn checked_source(
        &self,
        db: &Connection,
        actor: &ActorContext,
        source: &str,
        scope: &str,
    ) -> CoordResult<i64> {
        if memory::is_source_revoked(db, source).map_err(db_err)? {
            return Err(withdrawn("记忆来源已撤回。"));
        }
        if !actor.has("read")
            || actor.profile_id.trim().is_empty()
            || actor.account_id.trim().is_empty()
        {
            return Err(hidden());
        }
        self.facts.memory_source_revision(db, actor, source, scope)
    }

    pub(super) fn require_memory_grant(
        &self,
        actor: &ActorContext,
        now_ms: i64,
    ) -> CoordResult<()> {
        if !self.facts.memory_grant_valid(actor, now_ms) {
            return Err(hidden());
        }
        Ok(())
    }

    pub(crate) fn memory_session_time(&self, actor: &ActorContext, now: &str) -> CoordResult<i64> {
        let now_ms = super::now_millis(now)?;
        self.require_memory_grant(actor, now_ms)?;
        Ok(now_ms.div_euclid(1000))
    }

    pub(super) fn check_memory(
        &self,
        db: &Connection,
        actor: &ActorContext,
        row: &memory::MemRow,
        scope: &str,
        now_ms: i64,
    ) -> CoordResult<i64> {
        // A denied session cannot read a reference or trigger derived index repair.
        self.require_memory_grant(actor, now_ms)?;
        let mem = &row.mem;
        if mem.scope_ref != scope || !self.facts.can_read_memory(actor, &mem.bot_id, scope) {
            return Err(hidden());
        }
        let pinned = memory::bound_source(db, &mem.id, actor)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if row.deleted || row.source_revoked {
            return Err(withdrawn("记忆已删除或来源已撤回。"));
        }
        if now_ms >= row.expires_ms {
            return Err(expired("记忆已到期。"));
        }
        let current = self.checked_source(db, actor, &mem.source_ref, scope)?;
        if current != pinned {
            return Err(stale("记忆来源版本已变化。"));
        }
        Ok(current)
    }

    pub(crate) fn discard_memory_cache(db: &Connection, id: &str) -> CoordResult<()> {
        memory::cache_clear(db, id).map_err(db_err)
    }

    /// Resolve exactly one local reference. The selected immutable version can
    /// remain older than the Bot's latest configuration.
    pub(crate) fn selected_memory(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        target: &ChatTarget,
        scope: &str,
        id: &str,
        source_revision: i64,
    ) -> CoordResult<(BotMemory, i64)> {
        self.require_human(actor, "read")?;
        let bot_id = target.bot_id.as_deref().ok_or_else(hidden)?;
        let version = target.bot_config_version.ok_or_else(hidden)?;
        let bot = self.live_bot(db, bot_id)?.bot;
        if bot.state != BOT_ENABLED
            || version <= 0
            || !self.facts.can_read_bot_config(actor, bot_id)
            || bots::config(db, bot_id, version).map_err(db_err)?.is_none()
        {
            return Err(hidden());
        }
        let row = memory::memory(db, id).map_err(db_err)?.ok_or_else(hidden)?;
        if row.mem.bot_id != bot_id {
            return Err(hidden());
        }
        let revision = self.check_memory(db, actor, &row, scope, super::now_millis(now)?)?;
        if revision != source_revision || revision <= 0 {
            return Err(stale("所选来源版本与记忆不符。"));
        }
        Ok((row.mem, bot.revision))
    }
}
