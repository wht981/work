use super::{
    check_id, check_nonnegative, dedup_check, dedup_put, emit_participant, fingerprint, now_millis,
    Dedup,
};
use crate::coordination::store::{bots, directors, memory, previews, proposals};
use crate::coordination::time::iso8601_millis;
use crate::coordination::{
    busy, clarify, db_err, hidden, invalid, not_permitted, stale, store, ActorContext,
    BotImpactView, ChangeBotStateResult, CoordResult, CoordinationDomain, BOT_DELETED,
    BOT_DISABLED, BOT_ENABLED, PROP_OPEN, PROP_SELECTED,
};
use handoff::api::coordination::ChangeBotState;
use rusqlite::Connection;

struct BotImpactData {
    scopes: Vec<String>,
    automations: Vec<String>,
    unhandled: Vec<String>,
    inflight: Vec<String>,
    mem_ids: Vec<String>,
    open_props: Vec<String>,
    fingerprint: String,
}

impl CoordinationDomain<'_> {
    fn bot_impact_data(
        &self,
        db: &Connection,
        bot_id: &str,
        bot_revision: i64,
    ) -> CoordResult<BotImpactData> {
        let mut scopes: Vec<String> = directors::directors_for_bot(db, bot_id)
            .map_err(db_err)?
            .into_iter()
            .map(|d| format!("{}@{}", d.dir.user_id, d.dir.scope_ref))
            .collect();
        scopes.sort();
        scopes.dedup();
        let mut automations = self.facts.bot_automations(bot_id);
        automations.sort();
        automations.dedup();
        let mut unhandled = self.facts.bot_unhandled_tasks(bot_id);
        unhandled.sort();
        unhandled.dedup();
        let mut inflight = self.facts.bot_inflight_runs(bot_id);
        inflight.sort();
        inflight.dedup();
        let mut mem_ids: Vec<String> = memory::memories_for_bot(db, bot_id)
            .map_err(db_err)?
            .into_iter()
            .filter(|m| !m.deleted)
            .map(|m| m.mem.id)
            .collect();
        mem_ids.sort();
        let mut open_props: Vec<String> = proposals::proposals_all(db)
            .map_err(db_err)?
            .into_iter()
            .filter(|p| {
                p.prop.bot_id.as_deref() == Some(bot_id)
                    && matches!(p.prop.state.as_str(), PROP_OPEN | PROP_SELECTED)
            })
            .map(|p| p.prop.id)
            .collect();
        open_props.sort();
        let fingerprint = fingerprint(&(
            bot_revision,
            &scopes,
            &automations,
            &unhandled,
            &inflight,
            &mem_ids,
            &open_props,
        ))?;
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
        self.require_actor(actor, "read")?;
        let bot_row = self.live_bot(db, bot_id)?;
        if !self.facts.can_manage_bot(actor, &bot_row.bot.owner_id) {
            return Err(hidden());
        }
        let data = self.bot_impact_data(db, bot_id, bot_row.bot.revision)?;
        let expires_at = iso8601_millis(now_ms + self.impact_ttl_ms);
        let can_delete = bot_row.bot.state == BOT_DISABLED
            && data.scopes.is_empty()
            && data.unhandled.is_empty()
            && data.automations.is_empty()
            && data.inflight.is_empty();
        let tx = self.begin_tx(db)?;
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

    pub fn change_bot_state(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &ChangeBotState,
    ) -> CoordResult<ChangeBotStateResult> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "write")?;
        check_id(&req.bot_id, "botId")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;
        if !matches!(req.state.as_str(), BOT_ENABLED | BOT_DISABLED | BOT_DELETED) {
            return Err(invalid("Bot state 只能是 enabled、disabled 或 deleted。"));
        }
        let initial = self.live_bot(db, &req.bot_id)?;
        if !self.facts.can_manage_bot(actor, &initial.bot.owner_id) {
            return Err(hidden());
        }
        let params = fingerprint(req)?;
        let tx = self.begin_tx(db)?;
        match dedup_check::<ChangeBotStateResult>(
            &tx,
            actor,
            "ChangeBotState",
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

        let current = bots::bot(&tx, &req.bot_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if !self.facts.can_manage_bot(actor, &current.bot.owner_id) {
            return Err(hidden());
        }
        if current.bot.state == BOT_DELETED {
            return Err(invalid("已删除 Bot 不可复活或再次变更状态。"));
        }
        if current.bot.revision != req.expected_revision {
            return Err(stale("Bot expectedRevision 已过期，请重读。"));
        }

        let mut bot = current.bot.clone();
        let unhandled = self.facts.bot_unhandled_tasks(&req.bot_id);
        let inflight = self.facts.bot_inflight_runs(&req.bot_id);

        if bot.state == req.state && req.state != BOT_DELETED {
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
            return Ok(result);
        }

        match req.state.as_str() {
            BOT_DISABLED => {
                bot.state = BOT_DISABLED.to_string();
                bot.revision += 1;
                super::director::invalidate_seats(&tx, &req.bot_id, now, now_ms)?;
                self.stale_bot_proposals(&tx, &req.bot_id, None, now, now_ms)?;
            }
            BOT_ENABLED => {
                if bot.state != BOT_DISABLED {
                    return Err(invalid("只有 disabled 状态的 Bot 才能重新启用。"));
                }
                if !self.facts.can_enable_bot(actor, &req.bot_id) {
                    return Err(not_permitted("重新启用重验配置或许可未通过。"));
                }
                let cfg = bots::config(&tx, &bot.id, bot.config_version)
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
                bot.state = BOT_ENABLED.to_string();
                bot.revision += 1;
                super::director::invalidate_seats(&tx, &req.bot_id, now, now_ms)?;
                self.stale_bot_proposals(&tx, &req.bot_id, None, now, now_ms)?;
            }
            BOT_DELETED => {
                if bot.state != BOT_DISABLED {
                    return Err(clarify("删除 Bot 前必须先停用。"));
                }
                let impact_ref = req
                    .impact_ref
                    .as_deref()
                    .ok_or_else(|| clarify("删除 Bot 必须提供 impactRef 删除预览引用。"))?;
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
                let data = self.bot_impact_data(db, &bot.id, bot.revision)?;
                if preview.revision != bot.revision || preview.fingerprint != data.fingerprint {
                    return Err(stale("删除影响修订或依据已变化，请重新预览。"));
                }
                if !data.scopes.is_empty() {
                    return Err(clarify("该 Bot 仍担任 Director，须先解除角色后再删除。"));
                }
                if !data.unhandled.is_empty()
                    || !data.automations.is_empty()
                    || !data.inflight.is_empty()
                {
                    return Err(busy("仍有未处理责任、自动化或在途 Run，拒绝删除 Bot。"));
                }

                bot.state = BOT_DELETED.to_string();
                bot.revision += 1;

                Self::erase_bot_memories(&tx, &bot.id, now, now_ms)?;
                super::participation::remove_bot(&tx, &bot.id, now, now_ms)?;
                self.stale_bot_proposals(&tx, &bot.id, None, now, now_ms)?;
                previews::impact_delete_for_bot(&tx, &bot.id).map_err(db_err)?;
            }
            _ => return Err(invalid("未知目标状态。")),
        }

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
