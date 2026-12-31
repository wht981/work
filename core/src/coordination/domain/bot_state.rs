use super::{
    check_id, check_nonnegative, dedup_check, dedup_put, emit_participant, fingerprint, now_millis,
    Dedup,
};
use crate::coordination::store::{bots, directors, members, memory, previews, proposals};
use crate::coordination::time::iso8601_millis;
use crate::coordination::{
    busy, clarify, db_err, hidden, invalid, not_permitted, stale, store, ActorContext,
    BotImpactView, ChangeBotStateResult, CoordResult, CoordinationDomain, BOT_DELETED,
    BOT_DISABLED, BOT_ENABLED, PROP_OPEN, PROP_SELECTED,
};
use handoff::api::coordination::{Bot, ChangeBotState};
use rusqlite::{Connection, Transaction, TransactionBehavior};

fn begin(db: &Connection) -> CoordResult<Transaction<'_>> {
    crate::coordination::init(db).map_err(db_err)?;
    // Acquire the writer before reading either the Bot or its impact.
    Transaction::new_unchecked(db, TransactionBehavior::Immediate).map_err(db_err)
}

fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids.dedup();
    ids
}

struct BotImpactData {
    scopes: Vec<String>,
    automations: Vec<String>,
    unhandled: Vec<String>,
    inflight: Vec<String>,
    mem_ids: Vec<String>,
    open_props: Vec<String>,
    fingerprint: String,
}

impl BotImpactData {
    fn check_clear(&self) -> CoordResult<()> {
        if !self.scopes.is_empty() {
            return Err(clarify("该 Bot 仍担任 Director，须先解除角色后再删除。"));
        }
        if !self.unhandled.is_empty() || !self.automations.is_empty() || !self.inflight.is_empty() {
            return Err(busy("仍有未处理责任、自动化或在途 Run，拒绝删除 Bot。"));
        }
        Ok(())
    }
}

impl CoordinationDomain<'_> {
    fn bot_impact_data(
        &self,
        db: &Connection,
        actor: &ActorContext,
        bot_id: &str,
        bot_revision: i64,
    ) -> CoordResult<BotImpactData> {
        let seats = directors::directors_for_bot(db, bot_id).map_err(db_err)?;
        let scopes = sorted(
            seats
                .iter()
                .map(|d| format!("{}@{}", d.dir.user_id, d.dir.scope_ref))
                .collect(),
        );
        // Read all deletion facts under the writer lock. A failed lookup
        // cannot issue or consume a confirmation, even if no IDs were read.
        let (inflight, unhandled, automations, retained_attempt_ids) = self
            .facts
            .bot_deletion_facts(bot_id)
            .ok_or_else(|| db_err("无法核实 Bot 的删除影响。"))?;
        let inflight = sorted(inflight);
        let unhandled = sorted(unhandled);
        let automations = sorted(automations);

        // Removal affects membership and memory even when the visible IDs
        // did not change. Bind their revisions, without copying any content.
        let mut memberships = members::participations_for_subject_bot(db, bot_id)
            .map_err(db_err)?
            .into_iter()
            .map(|p| {
                (
                    p.part.container_kind,
                    p.part.container_id,
                    p.part.revision,
                    p.part.present,
                )
            })
            .collect::<Vec<_>>();
        memberships.sort();
        let mut memories = memory::memories_for_bot(db, bot_id)
            .map_err(db_err)?
            .into_iter()
            .filter(|m| !m.deleted)
            .map(|m| (m.mem.id, m.mem.revision))
            .collect::<Vec<_>>();
        memories.sort();
        let mut proposals = proposals::proposals_all(db)
            .map_err(db_err)?
            .into_iter()
            .filter(|p| {
                p.prop.bot_id.as_deref() == Some(bot_id)
                    && matches!(p.prop.state.as_str(), PROP_OPEN | PROP_SELECTED)
            })
            .map(|p| (p.prop.id, p.prop.revision))
            .collect::<Vec<_>>();
        proposals.sort();
        let fingerprint = fingerprint(&(
            (
                &actor.source_id,
                &actor.account_id,
                &actor.profile_id,
                &actor.actor_kind,
                &actor.user_id,
            ),
            bot_revision,
            &scopes,
            &automations,
            &unhandled,
            &inflight,
            // Include terminal attempts even when both in-flight sets are empty.
            &retained_attempt_ids,
            &memberships,
            &memories,
            &proposals,
        ))?;
        let mem_ids = memories.into_iter().map(|(id, _)| id).collect();
        let open_props = proposals.into_iter().map(|(id, _)| id).collect();
        Ok(BotImpactData {
            scopes,
            automations,
            unhandled,
            inflight,
            mem_ids,
            open_props,
            fingerprint,
        })
    }

    pub fn preview_bot_impact(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        bot_id: &str,
    ) -> CoordResult<BotImpactView> {
        let now_ms = now_millis(now)?;
        self.require_human(actor, "read")?;
        if !self.facts.bot_management_grant_valid(actor, now_ms) {
            return Err(hidden());
        }
        check_id(bot_id, "botId")?;
        let tx = begin(db)?;
        let bot_row = self.live_bot(&tx, bot_id)?;
        if !self.facts.can_manage_bot(actor, &bot_row.bot.owner_id) {
            return Err(hidden());
        }
        let data = self.bot_impact_data(&tx, actor, bot_id, bot_row.bot.revision)?;
        let expires_at = iso8601_millis(now_ms + self.impact_ttl_ms);
        let can_delete = bot_row.bot.state == BOT_DISABLED && data.check_clear().is_ok();
        let impact_ref = store::next_id(&tx, "imp").map_err(db_err)?;
        previews::impact_insert(
            &tx,
            &previews::ImpactPreviewRow {
                impact_ref: impact_ref.clone(),
                kind: "bot".to_string(),
                bot_id: Some(bot_id.to_string()),
                container_kind: None,
                container_id: None,
                revision: bot_row.bot.revision,
                fingerprint: data.fingerprint,
                expires_at: expires_at.clone(),
                expires_ms: now_ms + self.impact_ttl_ms,
            },
            now,
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(BotImpactView {
            impact_ref,
            bot_id: bot_id.to_string(),
            bot_revision: bot_row.bot.revision,
            state: bot_row.bot.state.clone(),
            director_scopes: data.scopes,
            automations: data.automations,
            unhandled_tasks: data.unhandled,
            inflight_runs: data.inflight,
            memory_ids: data.mem_ids,
            open_proposals: data.open_props,
            can_delete,
            expires_at,
            created_at: now.to_string(),
        })
    }

    fn recheck_enable(
        &self,
        db: &Connection,
        actor: &ActorContext,
        bot: &Bot,
        now_ms: i64,
    ) -> CoordResult<()> {
        if bot.state != BOT_DISABLED {
            return Err(invalid("只有 disabled 状态的 Bot 才能重新启用。"));
        }
        if !self.facts.can_enable_bot(actor, &bot.id) {
            return Err(not_permitted("重新启用重验配置或许可未通过。"));
        }
        let cfg = bots::config(db, &bot.id, bot.config_version)
            .map_err(db_err)?
            .ok_or_else(|| invalid("Bot 当前配置版本缺失。"))?;
        if cfg.duty.trim().is_empty()
            || cfg.model_ref.as_deref().is_some_and(|m| {
                cfg.harness_id
                    .as_deref()
                    .is_none_or(|h| !self.facts.model_in_harness(h, m))
            })
        {
            return Err(invalid("重新启用时配置或模型归属校验失败。"));
        }
        for seat in directors::directors_for_bot(db, &bot.id).map_err(db_err)? {
            if seat.expires_ms.is_none_or(|end| now_ms >= end)
                || self.facts.verified_user(&seat.dir.user_id).is_none()
                || !self.facts.can_write_scope(actor, &seat.dir.scope_ref)
            {
                return Err(not_permitted(
                    "原 Director 角色已过期或权限变化，请先核对并解除角色。",
                ));
            }
        }
        Ok(())
    }

    fn confirm_delete<'db>(
        &self,
        tx: Transaction<'db>,
        actor: &ActorContext,
        bot: &Bot,
        impact_ref: Option<&str>,
        now_ms: i64,
    ) -> CoordResult<Transaction<'db>> {
        if bot.state != BOT_DISABLED {
            return Err(clarify("删除 Bot 前必须先停用。"));
        }
        let impact_ref =
            impact_ref.ok_or_else(|| clarify("删除 Bot 必须提供 impactRef 删除预览引用。"))?;
        check_id(impact_ref, "impactRef")?;
        let preview = previews::impact_get(&tx, impact_ref)
            .map_err(db_err)?
            .ok_or_else(|| clarify("impactRef 不存在或已被使用，请重新预览。"))?;
        if preview.kind != "bot" || preview.bot_id.as_deref() != Some(bot.id.as_str()) {
            return Err(clarify("impactRef 不属于该 Bot，拒绝错误目标预览。"));
        }
        if now_ms >= preview.expires_ms {
            return Err(stale("impactRef 预览已过期，请重新预览删除影响。"));
        }
        let data = self.bot_impact_data(&tx, actor, &bot.id, bot.revision)?;
        if preview.revision != bot.revision || preview.fingerprint != data.fingerprint {
            // Retire only derived previews. A late receipt can empty
            // the Run list again, but cannot revive this confirmation.
            previews::retire_snapshot(&tx, &preview).map_err(db_err)?;
            tx.commit().map_err(db_err)?;
            return Err(stale("删除影响修订或依据已变化，请重新预览。"));
        }
        data.check_clear()?;
        Ok(tx)
    }

    pub fn change_bot_state(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &ChangeBotState,
    ) -> CoordResult<ChangeBotStateResult> {
        let now_ms = now_millis(now)?;
        self.require_human(actor, "write")?;
        if !self.facts.bot_management_grant_valid(actor, now_ms) {
            return Err(hidden());
        }
        check_id(&req.bot_id, "botId")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;
        if !matches!(req.state.as_str(), BOT_ENABLED | BOT_DISABLED | BOT_DELETED) {
            return Err(invalid("Bot state 只能是 enabled、disabled 或 deleted。"));
        }
        let params = fingerprint(req)?;
        let mut tx = begin(db)?;
        let current = self.live_bot(&tx, &req.bot_id)?;
        if !self.facts.can_manage_bot(actor, &current.bot.owner_id) {
            return Err(hidden());
        }
        match dedup_check::<ChangeBotStateResult>(
            &tx,
            actor,
            "ChangeBotState",
            &req.request_id,
            &params,
        )? {
            Dedup::Replay(mut r) => {
                if current.bot.state == BOT_DELETED && r.bot.state != BOT_DELETED {
                    return Err(hidden());
                }
                r.replayed = true;
                tx.commit().map_err(db_err)?;
                return Ok(r);
            }
            Dedup::None => {}
        }

        if current.bot.state == BOT_DELETED {
            return Err(invalid("已删除 Bot 不可复活或再次变更状态。"));
        }
        if current.bot.revision != req.expected_revision {
            return Err(stale("Bot expectedRevision 已过期，请重读。"));
        }

        let mut bot = current.bot;
        let (unhandled, inflight) = if req.state == BOT_DELETED {
            tx = self.confirm_delete(tx, actor, &bot, req.impact_ref.as_deref(), now_ms)?;
            (vec![], vec![])
        } else {
            (
                sorted(self.facts.bot_unhandled_tasks(&bot.id)),
                sorted(self.facts.bot_inflight_runs(&bot.id)),
            )
        };

        if bot.state != req.state {
            match req.state.as_str() {
                BOT_ENABLED => self.recheck_enable(&tx, actor, &bot, now_ms)?,
                BOT_DISABLED => {}
                BOT_DELETED => {
                    Self::erase_bot_memories(&tx, &bot.id, now, now_ms)?;
                    super::participation::remove_bot(&tx, &bot.id, now, now_ms)?;
                    previews::impact_delete_for_bot(&tx, &bot.id).map_err(db_err)?;
                }
                _ => return Err(invalid("未知目标状态。")),
            }
            bot.state.clone_from(&req.state);
            bot.revision += 1;
            if bot.state != BOT_DELETED {
                super::director::invalidate_seats(&tx, &bot.id, now, now_ms)?;
            }
            self.stale_bot_proposals(&tx, &bot.id, None, now, now_ms)?;

            let seq = store::bump_seq(&tx).map_err(db_err)?;
            bots::bot_update(
                &tx,
                &bots::BotRow {
                    bot: bot.clone(),
                    updated_ms: now_ms,
                    updated_seq: seq,
                },
                now,
            )
            .map_err(db_err)?;
            emit_participant(&tx, "bot", &bot.id, bot.revision, now)?;
        }
        let result = ChangeBotStateResult {
            bot,
            unhandled_tasks: unhandled,
            inflight_runs: inflight,
            replayed: false,
        };
        dedup_put(
            &tx,
            actor,
            "ChangeBotState",
            &req.request_id,
            &params,
            &result,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }
}
