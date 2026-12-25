use super::{paginate_items, Page, Position};
use crate::coordination::store::{bots, memory};
use crate::coordination::{
    db_err, hidden, CoordResult, CoordinationDomain, ReadCoordinationResult, BOT_DELETED,
};
use handoff::api::coordination::Bot;
use std::collections::BTreeSet;

impl CoordinationDomain<'_> {
    pub(super) fn configs(
        &self,
        page: &Page<'_>,
        out: &mut ReadCoordinationResult,
    ) -> CoordResult<Option<Position>> {
        if let Some(t) = page.req.target_ref.as_deref() {
            let exists_visible = bots::bot(page.db, t)
                .map_err(db_err)?
                .is_some_and(|b| self.facts.can_read_bot_config(page.actor, &b.bot.id));
            if !exists_visible {
                return Err(hidden());
            }
        }
        let mut bots = bots::bots_all(page.db).map_err(db_err)?;
        bots.retain(|b| {
            b.updated_seq <= page.watermark
                && self.facts.can_read_bot_config(page.actor, &b.bot.id)
                && if let Some(t) = page.req.target_ref.as_deref() {
                    b.bot.id == t
                } else {
                    true
                }
        });
        let candidates: Vec<(i64, String, bots::BotRow)> = bots
            .into_iter()
            .map(|b| {
                let id = b.bot.id.clone();
                (b.updated_ms, id, b)
            })
            .collect();
        let (page_bots, next_pos) = paginate_items(candidates, page.last, self.page_size);

        for wrapped in page_bots {
            let b = wrapped.bot;
            if b.state == BOT_DELETED {
                out.gaps.push("deleted-bot-config-redacted".to_string());
                out.bots.push(Bot {
                    id: b.id,
                    owner_id: String::new(),
                    name: String::new(),
                    revision: b.revision,
                    config_version: b.config_version,
                    state: b.state,
                });
                continue;
            }
            if page.req.target_ref.as_deref() == Some(b.id.as_str()) {
                out.configs
                    .extend(bots::config_history(page.db, &b.id).map_err(db_err)?);
            } else if let Some(c) =
                bots::config(page.db, &b.id, b.config_version).map_err(db_err)?
            {
                out.configs.push(c);
            }
            out.bots.push(b);
        }
        out.gaps.sort();
        out.gaps.dedup();

        Ok(next_pos)
    }

    pub(super) fn memories(
        &self,
        page: &Page<'_>,
        out: &mut ReadCoordinationResult,
    ) -> CoordResult<Option<Position>> {
        let mut source_set = BTreeSet::new();
        let all = memory::memories_all(page.db).map_err(db_err)?;
        let mut candidates = Vec::new();
        let mut expired_seen = false;
        for row in &all {
            if row.updated_seq > page.watermark {
                continue;
            }
            if row.mem.scope_ref != page.req.scope_ref
                && !self
                    .facts
                    .scope_contains(&page.req.scope_ref, &row.mem.scope_ref)
            {
                continue;
            }
            if let Some(t) = page.req.target_ref.as_deref() {
                if t != row.mem.bot_id && t != row.mem.id {
                    continue;
                }
            }
            if row.deleted || row.source_revoked {
                continue;
            }
            if page.now_ms >= row.expires_ms {
                expired_seen = true;
                continue;
            }
            let bot = bots::bot(page.db, &row.mem.bot_id).map_err(db_err)?;
            if bot.map_or(true, |b| b.bot.state == BOT_DELETED) {
                continue;
            }
            if !self.memory_readable(page.db, page.actor, row, &page.req.scope_ref, page.now_ms) {
                continue;
            }
            candidates.push((row.updated_ms, row.mem.id.clone(), row.mem.clone()));
        }
        if expired_seen {
            out.gaps.push("expired-memory-hidden".to_string());
        }
        let (mems, next_pos) = paginate_items(candidates, page.last, self.page_size);

        for m in &mems {
            source_set.insert(m.source_ref.clone());
        }
        out.memories = mems;
        out.sources = source_set.into_iter().collect();

        Ok(next_pos)
    }
}
