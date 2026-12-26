use super::{
    check_id, check_nonnegative, dedup_check, dedup_ids, dedup_put, emit_participant, fingerprint,
    now_millis, trimmed, Dedup,
};
use crate::coordination::store::bots;
use crate::coordination::{
    clarify, db_err, hidden, invalid, stale, store, ActorContext, BotConfigDraft, BotSaveResult,
    CoordResult, CoordinationDomain, BOT_DELETED, BOT_ENABLED,
};
use handoff::api::coordination::{Bot, BotConfig, SaveBot};
use rusqlite::Connection;

impl CoordinationDomain<'_> {
    fn validate_config_draft(&self, draft: &BotConfigDraft) -> CoordResult<BotConfig> {
        let duty = trimmed(&draft.duty, "duty")?;
        let skill_refs = dedup_ids(&draft.skill_refs, "skillRefs")?;
        let tools = dedup_ids(&draft.tools, "tools")?;
        if let Some(h) = &draft.harness_id {
            check_id(h, "harnessId")?;
        }
        if let Some(m) = &draft.model_ref {
            check_id(m, "modelRef")?;
            let h = draft
                .harness_id
                .as_deref()
                .ok_or_else(|| invalid("指定 modelRef 时必须能解释所选 harnessId。"))?;
            if !self.facts.model_in_harness(h, m) {
                return Err(invalid("modelRef 在指定 harnessId 下无归属或无法解释。"));
            }
        }
        Ok(BotConfig {
            bot_id: String::new(),
            version: 0,
            duty,
            skill_refs,
            tools,
            harness_id: draft.harness_id.clone(),
            model_ref: draft.model_ref.clone(),
        })
    }

    pub fn save_bot(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &SaveBot,
    ) -> CoordResult<BotSaveResult> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "write")?;
        let name = trimmed(&req.name, "name")?;
        check_id(&req.config_ref, "configRef")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;

        if let Some(bot_id) = req.bot_id.as_deref() {
            check_id(bot_id, "botId")?;
            let existing = self.live_bot(db, bot_id)?;
            if !self.facts.can_manage_bot(actor, &existing.bot.owner_id) {
                return Err(hidden());
            }
        } else if !self.facts.can_create_bot(actor) {
            return Err(hidden());
        }

        let params = fingerprint(req)?;
        let tx = self.begin_tx(db)?;
        match dedup_check::<BotSaveResult>(&tx, actor, "SaveBot", &req.request_id, &params)? {
            Dedup::Replay(mut r) => {
                r.replayed = true;
                tx.commit().map_err(db_err)?;
                return Ok(r);
            }
            Dedup::None => {}
        }

        let config_draft = self
            .facts
            .bot_config_draft(&req.config_ref)
            .ok_or_else(|| clarify("configRef 指向无效或未核实的配置草案。"))?;
        let mut cfg_template = self.validate_config_draft(&config_draft)?;

        if let Some(bot_id) = req.bot_id.as_deref() {
            let current = bots::bot(&tx, bot_id).map_err(db_err)?.ok_or_else(hidden)?;
            if !self.facts.can_manage_bot(actor, &current.bot.owner_id) {
                return Err(hidden());
            }
            if current.bot.state == BOT_DELETED {
                return Err(invalid("已删除 Bot 不可修改或复活。"));
            }
            if current.bot.revision != req.expected_revision {
                return Err(stale("Bot expectedRevision 已过期。"));
            }
            let old_cfg = bots::config(&tx, bot_id, current.bot.config_version)
                .map_err(db_err)?
                .ok_or_else(|| invalid("当前配置版本缺失。"))?;
            cfg_template.bot_id = bot_id.to_string();
            let config_changed = old_cfg.duty != cfg_template.duty
                || old_cfg.skill_refs != cfg_template.skill_refs
                || old_cfg.tools != cfg_template.tools
                || old_cfg.harness_id != cfg_template.harness_id
                || old_cfg.model_ref != cfg_template.model_ref;
            let name_changed = current.bot.name != name;
            let mut bot = current.bot.clone();
            if name_changed || config_changed {
                bot.name = name;
                bot.revision += 1;
                if config_changed {
                    bot.config_version += 1;
                    cfg_template.version = bot.config_version;
                    bots::config_insert(&tx, &cfg_template, now).map_err(db_err)?;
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
            } else {
                cfg_template.version = old_cfg.version;
            }
            if config_changed {
                self.stale_bot_proposals(&tx, bot_id, Some(bot.config_version), now, now_ms)?;
            }
            let result = BotSaveResult {
                bot,
                config: cfg_template.clone(),
                replayed: false,
            };
            dedup_put(
                &tx,
                actor,
                "SaveBot",
                &req.request_id,
                &params,
                &result,
                now,
            )?;
            tx.commit().map_err(db_err)?;
            return Ok(result);
        }

        if req.expected_revision != 0 {
            return Err(stale("创建 Bot 的 expectedRevision 必须为 0。"));
        }
        let bot_id = store::next_id(&tx, "bot").map_err(db_err)?;
        cfg_template.bot_id = bot_id.clone();
        cfg_template.version = 1;
        bots::config_insert(&tx, &cfg_template, now).map_err(db_err)?;
        let bot = Bot {
            id: bot_id,
            owner_id: actor.user_id.clone(),
            name,
            revision: 1,
            config_version: 1,
            state: BOT_ENABLED.to_string(),
        };
        let seq = store::bump_seq(&tx).map_err(db_err)?;
        bots::bot_insert(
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
        let result = BotSaveResult {
            bot,
            config: cfg_template,
            replayed: false,
        };
        dedup_put(
            &tx,
            actor,
            "SaveBot",
            &req.request_id,
            &params,
            &result,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }
}
