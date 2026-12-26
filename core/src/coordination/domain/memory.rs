use super::{
    check_id, check_nonnegative, dedup_check, dedup_put, emit_participant, fingerprint, now_millis,
    Dedup,
};
use crate::coordination::store::{bots, memory};
use crate::coordination::time::parse_rfc3339_millis;
use crate::coordination::{
    clarify, db_err, expired, hidden, invalid, stale, store, withdrawn, ActorContext,
    ChangeBotMemoryResult, CoordResult, CoordinationDomain, MemoryDraft, BOT_DELETED,
};
use handoff::api::coordination::{BotMemory, ChangeBotMemory};
use rusqlite::{Connection, Transaction};

impl CoordinationDomain<'_> {
    fn validate_memory_draft(
        &self,
        db: &Connection,
        actor: &ActorContext,
        draft_ref: &str,
        expected_bot_id: &str,
        now_ms: i64,
    ) -> CoordResult<(MemoryDraft, i64)> {
        check_id(draft_ref, "draftRef")?;
        let draft = self
            .facts
            .memory_draft(draft_ref)
            .ok_or_else(|| clarify("记忆 draftRef 不存在或不可解析。"))?;
        if draft.bot_id.trim().is_empty() || draft.bot_id != expected_bot_id {
            return Err(clarify(
                "记忆 draftRef 未绑定目标 Bot 或属于其他 Bot，拒绝跨 botId 使用。",
            ));
        }
        check_id(&draft.source_ref, "sourceRef")?;
        check_id(&draft.scope_ref, "scopeRef")?;
        if draft
            .content_ref
            .as_deref()
            .is_none_or(|c| c.trim().is_empty())
        {
            return Err(invalid("保存或纠正记忆必须提供可撤回的 contentRef。"));
        }
        let expires_ms = parse_rfc3339_millis(&draft.expires_at)
            .ok_or_else(|| invalid("记忆 expiresAt 必须是合法 RFC3339 时间戳。"))?;
        if now_ms >= expires_ms {
            return Err(expired("记忆保留期限已到期，拒绝保存。"));
        }
        if memory::is_source_revoked(db, &draft.source_ref).map_err(db_err)? {
            return Err(withdrawn("来源已被本地撤源登记，禁止派生或新增使用。"));
        }
        let source = self
            .facts
            .source_access(actor, &draft.source_ref, &draft.scope_ref);
        if source.revoked {
            return Err(withdrawn("记忆来源已撤回，禁止派生或新增使用。"));
        }
        if !source.versioned {
            return Err(clarify("sourceRef 未绑定可核实的版本，拒绝写入记忆。"));
        }
        if !source.readable {
            return Err(hidden());
        }
        Ok((draft, expires_ms))
    }

    pub fn change_bot_memory(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &ChangeBotMemory,
    ) -> CoordResult<ChangeBotMemoryResult> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "write")?;
        check_id(&req.bot_id, "botId")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;
        let bot = self.live_bot(db, &req.bot_id)?;
        if !self
            .facts
            .can_write_memory(actor, &req.bot_id, &bot.bot.owner_id)
        {
            return Err(hidden());
        }
        match req.operation.as_str() {
            "save" => {
                if req.memory_id.is_some() {
                    return Err(invalid("新建记忆 save 必须省略 memoryId。"));
                }
                if req.draft_ref.is_none() {
                    return Err(invalid("新建记忆 save 必须提供 draftRef。"));
                }
            }
            "correct" => {
                check_id(req.memory_id.as_deref().unwrap_or(""), "memoryId")?;
                if req.draft_ref.is_none() {
                    return Err(invalid("纠正记忆 correct 必须提供 draftRef。"));
                }
            }
            "delete" => {
                check_id(req.memory_id.as_deref().unwrap_or(""), "memoryId")?;
                if req.draft_ref.is_some() {
                    return Err(invalid("删除记忆 delete 不得传 draftRef 或正文。"));
                }
            }
            _ => return Err(invalid("记忆 operation 只能是 save、correct 或 delete。")),
        }
        if let Some(mid) = req.memory_id.as_deref() {
            let m = memory::memory(db, mid)
                .map_err(db_err)?
                .ok_or_else(hidden)?;
            if m.mem.bot_id != req.bot_id {
                return Err(hidden());
            }
        }

        let params = fingerprint(req)?;
        let tx = self.begin_tx(db)?;
        match dedup_check::<ChangeBotMemoryResult>(
            &tx,
            actor,
            "ChangeBotMemory",
            &req.request_id,
            &params,
        )? {
            Dedup::Replay(mut r) => {
                r.replayed = true;
                tx.commit().map_err(db_err)?;
                return Ok(r);
            }
            Dedup::None => {}
        }

        let bot_now = bots::bot(&tx, &req.bot_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if bot_now.bot.state == BOT_DELETED {
            return Err(invalid("已删除 Bot 不可新增或修改记忆。"));
        }
        if !self
            .facts
            .can_write_memory(actor, &req.bot_id, &bot_now.bot.owner_id)
        {
            return Err(hidden());
        }

        if req.operation == "save" {
            if req.expected_revision != 0 {
                return Err(stale("新建记忆 expectedRevision 必须为 0。"));
            }
            let (draft, expires_ms) = self.validate_memory_draft(
                &tx,
                actor,
                req.draft_ref
                    .as_deref()
                    .ok_or_else(|| invalid("draftRef 必填"))?,
                &req.bot_id,
                now_ms,
            )?;
            if !self
                .facts
                .can_read_memory(actor, &req.bot_id, &draft.scope_ref)
            {
                return Err(hidden());
            }
            let mem = BotMemory {
                id: store::next_id(&tx, "mem").map_err(db_err)?,
                bot_id: req.bot_id.clone(),
                source_ref: draft.source_ref,
                scope_ref: draft.scope_ref,
                content_ref: draft.content_ref,
                expires_at: draft.expires_at,
                revision: 1,
            };
            let seq = store::bump_seq(&tx).map_err(db_err)?;
            memory::memory_insert(
                &tx,
                &memory::MemRow {
                    mem: mem.clone(),
                    expires_ms,
                    deleted: false,
                    source_revoked: false,
                    updated_ms: now_ms,
                    updated_seq: seq,
                },
                now,
            )
            .map_err(db_err)?;
            emit_participant(&tx, "memory", &mem.id, mem.revision, now)?;
            let result = ChangeBotMemoryResult {
                memory: mem,
                replayed: false,
            };
            dedup_put(
                &tx,
                actor,
                "ChangeBotMemory",
                &req.request_id,
                &params,
                &result,
                now,
            )?;
            tx.commit().map_err(db_err)?;
            return Ok(result);
        }

        let mid = req
            .memory_id
            .as_deref()
            .ok_or_else(|| invalid("memoryId 必填"))?;
        let mut row = memory::memory(&tx, mid)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if row.mem.bot_id != req.bot_id {
            return Err(hidden());
        }
        if row.mem.revision != req.expected_revision {
            return Err(stale("记忆 expectedRevision 已过期。"));
        }
        if req.operation == "delete" {
            if !row.deleted {
                row.deleted = true;
                row.mem.content_ref = None;
                row.mem.revision += 1;
                let seq = store::bump_seq(&tx).map_err(db_err)?;
                row.updated_ms = now_ms;
                row.updated_seq = seq;
                memory::memory_update(&tx, &row, now).map_err(db_err)?;
                emit_participant(&tx, "memory", &row.mem.id, row.mem.revision, now)?;
            }
            memory::cache_clear(&tx, mid).map_err(db_err)?;
            let result = ChangeBotMemoryResult {
                memory: row.mem.clone(),
                replayed: false,
            };
            dedup_put(
                &tx,
                actor,
                "ChangeBotMemory",
                &req.request_id,
                &params,
                &result,
                now,
            )?;
            tx.commit().map_err(db_err)?;
            return Ok(result);
        }

        if row.deleted || row.source_revoked {
            return Err(withdrawn("已删除或来源已撤回的 memory 不可直接纠正。"));
        }
        if now_ms >= row.expires_ms {
            return Err(expired("原记忆已到期，拒绝纠正并复用旧范围。"));
        }
        let (draft, expires_ms) = self.validate_memory_draft(
            &tx,
            actor,
            req.draft_ref
                .as_deref()
                .ok_or_else(|| invalid("draftRef 必填"))?,
            &req.bot_id,
            now_ms,
        )?;
        if !self
            .facts
            .can_read_memory(actor, &req.bot_id, &draft.scope_ref)
        {
            return Err(hidden());
        }
        row.mem.source_ref = draft.source_ref;
        row.mem.scope_ref = draft.scope_ref;
        row.mem.content_ref = draft.content_ref;
        row.mem.expires_at = draft.expires_at;
        row.expires_ms = expires_ms;
        row.mem.revision += 1;
        let seq = store::bump_seq(&tx).map_err(db_err)?;
        row.updated_ms = now_ms;
        row.updated_seq = seq;
        memory::memory_update(&tx, &row, now).map_err(db_err)?;
        memory::cache_clear(&tx, mid).map_err(db_err)?;
        emit_participant(&tx, "memory", &row.mem.id, row.mem.revision, now)?;
        let result = ChangeBotMemoryResult {
            memory: row.mem,
            replayed: false,
        };
        dedup_put(
            &tx,
            actor,
            "ChangeBotMemory",
            &req.request_id,
            &params,
            &result,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }

    pub(super) fn memory_readable(
        &self,
        db: &Connection,
        actor: &ActorContext,
        row: &memory::MemRow,
        req_scope: &str,
        now_ms: i64,
    ) -> bool {
        if row.deleted || row.source_revoked || now_ms >= row.expires_ms {
            return false;
        }
        if memory::is_source_revoked(db, &row.mem.source_ref).unwrap_or(true) {
            return false;
        }
        if !(row.mem.scope_ref == req_scope
            || self.facts.scope_contains(req_scope, &row.mem.scope_ref))
        {
            return false;
        }
        if !self
            .facts
            .can_read_memory(actor, &row.mem.bot_id, &row.mem.scope_ref)
        {
            return false;
        }
        let src = self
            .facts
            .source_access(actor, &row.mem.source_ref, &row.mem.scope_ref);
        src.readable && src.versioned && !src.revoked
    }

    /// Trusted internal seam for source withdrawal (wired by #74 from 06
    /// source revocation). Clears content and derived cache immediately.
    pub fn invalidate_source(
        &self,
        db: &Connection,
        now: &str,
        source_ref: &str,
    ) -> CoordResult<usize> {
        let now_ms = now_millis(now)?;
        check_id(source_ref, "sourceRef")?;
        let tx = self.begin_tx(db)?;
        memory::mark_source_revoked(&tx, source_ref).map_err(db_err)?;
        let mut count = 0usize;
        for mut row in memory::memories_all(&tx).map_err(db_err)? {
            if row.mem.source_ref != source_ref || row.source_revoked || row.deleted {
                continue;
            }
            row.source_revoked = true;
            row.mem.content_ref = None;
            row.mem.revision += 1;
            let seq = store::bump_seq(&tx).map_err(db_err)?;
            row.updated_ms = now_ms;
            row.updated_seq = seq;
            memory::memory_update(&tx, &row, now).map_err(db_err)?;
            memory::cache_clear(&tx, &row.mem.id).map_err(db_err)?;
            emit_participant(&tx, "memory", &row.mem.id, row.mem.revision, now)?;
            count += 1;
        }
        tx.commit().map_err(db_err)?;
        Ok(count)
    }

    pub fn populate_memory_cache(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        bot_id: &str,
    ) -> CoordResult<usize> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "read")?;
        let bot = self.live_bot(db, bot_id)?;
        if !self.facts.can_manage_bot(actor, &bot.bot.owner_id) {
            return Err(hidden());
        }
        let rows = memory::memories_for_bot(db, bot_id).map_err(db_err)?;
        let tx = self.begin_tx(db)?;
        let mut count = 0usize;
        for row in &rows {
            if self.memory_readable(db, actor, row, &row.mem.scope_ref, now_ms) {
                if let Some(content) = &row.mem.content_ref {
                    memory::cache_put(&tx, &row.mem.id, content, now).map_err(db_err)?;
                    count += 1;
                }
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(count)
    }

    pub fn cached_memory_count(&self, db: &Connection, bot_id: Option<&str>) -> CoordResult<i64> {
        memory::cache_count(db, bot_id).map_err(db_err)
    }

    pub(super) fn erase_bot_memories(
        tx: &Transaction<'_>,
        bot_id: &str,
        now: &str,
        now_ms: i64,
    ) -> CoordResult<()> {
        for mut m in memory::memories_for_bot(tx, bot_id).map_err(db_err)? {
            if m.deleted {
                continue;
            }
            m.deleted = true;
            m.mem.content_ref = None;
            m.mem.revision += 1;
            let seq = store::bump_seq(tx).map_err(db_err)?;
            m.updated_ms = now_ms;
            m.updated_seq = seq;
            memory::memory_update(tx, &m, now).map_err(db_err)?;
            emit_participant(tx, "memory", &m.mem.id, m.mem.revision, now)?;
        }
        memory::cache_clear_for_bot(tx, bot_id).map_err(db_err)?;

        Ok(())
    }
}
