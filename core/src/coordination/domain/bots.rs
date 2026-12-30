use super::{
    check_id, check_nonnegative, dedup_check, dedup_ids, dedup_put, emit_participant, fingerprint,
    now_millis, trimmed, Dedup,
};
use crate::coordination::store::bots;
use crate::coordination::time::parse_rfc3339_millis;
use crate::coordination::{
    clarify, db_err, hidden, invalid, not_permitted, stale, store, ActorContext, BotConfigDraft,
    BotSaveResult, CoordResult, CoordinationDomain, BOT_DELETED, BOT_ENABLED,
};
use handoff::api::coordination::{Bot, BotConfig, SaveBot};
use handoff::api::harness::{HarnessCapabilities, SessionRoute};
use handoff::api::{code, ApiError};
use rusqlite::{Connection, Transaction, TransactionBehavior};

// Take the writer slot before reading the revision or the request journal.
// A racing editor must see the winner's revision, not upgrade an old snapshot.
fn begin_save(db: &Connection) -> CoordResult<Transaction<'_>> {
    crate::coordination::init(db).map_err(db_err)?;
    Transaction::new_unchecked(db, TransactionBehavior::Immediate).map_err(db_err)
}

impl CoordinationDomain<'_> {
    fn config_template(&self, config_ref: &str) -> CoordResult<BotConfig> {
        let draft = self
            .facts
            .bot_config_draft(config_ref)
            .ok_or_else(|| clarify("configRef 指向无效或未核实的配置草案。"))?;
        self.checked_config(draft)
    }

    fn checked_config(&self, draft: BotConfigDraft) -> CoordResult<BotConfig> {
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
            harness_id: draft.harness_id,
            model_ref: draft.model_ref,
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
        self.require_human(actor, "write")?;
        if !self.facts.bot_management_grant_valid(actor, now_ms) {
            return Err(hidden());
        }
        let name = trimmed(&req.name, "name")?;
        check_id(&req.config_ref, "configRef")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;

        let tx = begin_save(db)?;
        let current = if let Some(bot_id) = req.bot_id.as_deref() {
            check_id(bot_id, "botId")?;
            let existing = self.live_bot(&tx, bot_id)?;
            if !self.facts.can_manage_bot(actor, &existing.bot.owner_id) {
                return Err(hidden());
            }
            Some(existing.bot)
        } else {
            if !self.facts.can_create_bot(actor) {
                return Err(hidden());
            }
            None
        };

        let params = fingerprint(req)?;
        if let Some(result) = self.saved_result(&tx, actor, &req.request_id, &params)? {
            return Ok(result);
        }
        let result = if let Some(current) = current {
            let bot_id = &current.id;
            if current.state == BOT_DELETED {
                return Err(invalid("已删除 Bot 不可修改或复活。"));
            }
            if current.revision != req.expected_revision {
                return Err(stale("Bot expectedRevision 已过期。"));
            }
            let mut cfg_template = self.config_template(&req.config_ref)?;
            let old_cfg = bots::config(&tx, bot_id, current.config_version)
                .map_err(db_err)?
                .ok_or_else(|| invalid("当前配置版本缺失。"))?;
            cfg_template.bot_id = bot_id.clone();
            cfg_template.version = current.config_version;
            let config_changed = old_cfg != cfg_template;
            let name_changed = current.name != name;
            let mut bot = current.clone();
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
            }
            if config_changed {
                self.stale_bot_proposals(&tx, bot_id, Some(bot.config_version), now, now_ms)?;
            }
            BotSaveResult {
                bot,
                config: cfg_template,
                replayed: false,
            }
        } else {
            if req.expected_revision != 0 {
                return Err(stale("创建 Bot 的 expectedRevision 必须为 0。"));
            }
            let template = self.config_template(&req.config_ref)?;
            create_bot(&tx, actor, now, now_ms, name, template)?
        };
        commit_save(tx, actor, now, &req.request_id, &params, result)
    }

    /// Copy is a SaveBot creation from a readable immutable version. Resolve
    /// the source locally, never from a caller-supplied draft or Bot snapshot.
    pub(crate) fn copy_bot(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        (scope, bot_id, version): (&str, &str, i64),
        request_id: &str,
        name: &str,
    ) -> CoordResult<BotSaveResult> {
        let now_ms = now_millis(now)?;
        self.require_human(actor, "write")?;
        if !self.facts.bot_management_grant_valid(actor, now_ms) {
            return Err(hidden());
        }
        self.require_actor(actor, "read")?;
        check_id(scope, "scopeRef")?;
        check_id(bot_id, "botId")?;
        check_nonnegative(version, "configVersion")?;
        let tx = begin_save(db)?;
        if !self.facts.can_create_bot(actor)
            || !self.facts.can_read_scope(actor, scope)
            || !self.facts.can_read_bot_config(actor, bot_id)
            || self.live_bot(&tx, bot_id)?.bot.state == BOT_DELETED
        {
            return Err(hidden());
        }
        // The tuple cannot collide with the serialized SaveBot draft object.
        let params = fingerprint(&("copy", scope, bot_id, version, name))?;
        if let Some(result) = self.saved_result(&tx, actor, request_id, &params)? {
            return Ok(result);
        }
        let name = trimmed(name, "name")?;
        let source = bots::config(&tx, bot_id, version)
            .map_err(db_err)?
            .ok_or_else(|| stale("所选 Bot 配置版本不可用，请重新选择。"))?;
        let template = self.checked_config(BotConfigDraft {
            duty: source.duty,
            skill_refs: source.skill_refs,
            tools: source.tools,
            harness_id: source.harness_id,
            model_ref: source.model_ref,
        })?;
        let result = create_bot(&tx, actor, now, now_ms, name, template)?;
        commit_save(tx, actor, now, request_id, &params, result)
    }

    fn saved_result(
        &self,
        tx: &Transaction<'_>,
        actor: &ActorContext,
        request_id: &str,
        params: &str,
    ) -> CoordResult<Option<BotSaveResult>> {
        let Dedup::Replay(mut result) =
            dedup_check::<BotSaveResult>(tx, actor, "SaveBot", request_id, params)?
        else {
            return Ok(None);
        };
        // A receipt must not reveal a deleted or newly hidden configuration.
        if !self.facts.can_read_bot_config(actor, &result.bot.id)
            || self.live_bot(tx, &result.bot.id)?.bot.state == BOT_DELETED
        {
            return Err(hidden());
        }
        result.replayed = true;
        Ok(Some(result))
    }
}

fn create_bot(
    tx: &Transaction<'_>,
    actor: &ActorContext,
    now: &str,
    now_ms: i64,
    name: String,
    mut cfg_template: BotConfig,
) -> CoordResult<BotSaveResult> {
    let bot_id = store::next_id(tx, "bot").map_err(db_err)?;
    cfg_template.bot_id = bot_id.clone();
    cfg_template.version = 1;
    bots::config_insert(tx, &cfg_template, now).map_err(db_err)?;
    let bot = Bot {
        id: bot_id,
        owner_id: actor.user_id.clone(),
        name,
        revision: 1,
        config_version: 1,
        state: BOT_ENABLED.to_string(),
    };
    let seq = store::bump_seq(tx).map_err(db_err)?;
    bots::bot_insert(
        tx,
        &bots::BotRow {
            bot: bot.clone(),
            updated_ms: now_ms,
            updated_seq: seq,
        },
        now,
    )
    .map_err(db_err)?;
    emit_participant(tx, "bot", &bot.id, bot.revision, now)?;
    Ok(BotSaveResult {
        bot,
        config: cfg_template,
        replayed: false,
    })
}

fn commit_save(
    tx: Transaction<'_>,
    actor: &ActorContext,
    now: &str,
    request_id: &str,
    params: &str,
    result: BotSaveResult,
) -> CoordResult<BotSaveResult> {
    dedup_put(&tx, actor, "SaveBot", request_id, params, &result, now)?;
    tx.commit().map_err(db_err)?;
    Ok(result)
}

/// Local view for a single choice. No part of it is a grant or a Run.
#[derive(Debug)]
pub(crate) struct BotCapabilities {
    pub(crate) config: BotConfig,
    pub(crate) capability_revision: i64,
    pub(crate) allowed: Vec<String>,
    pub(crate) outside_role: Vec<String>,
    pub(crate) unsupported: Vec<String>,
}

fn unavailable(reason: &str) -> ApiError {
    ApiError::new(
        code::CAPABILITY_MISSING,
        reason,
        None,
        &["重新核实目标模型与工具"],
    )
}

/// The host must supply A6's current, single-model projection. A catalogue
/// containing two independent lists cannot prove any model/action pair.
fn check_model(now_ms: i64, target: &SessionRoute, caps: &HarnessCapabilities) -> CoordResult<()> {
    if caps.harness_id != target.harness_id || caps.scope_id != target.scope_id {
        return Err(clarify("能力依据与所选环境或范围不符。"));
    }
    if caps.id != target.capabilities_id {
        return Err(stale("能力目录已变化，请重新选择。"));
    }
    let [model] = caps.model_ids.as_slice() else {
        return Err(unavailable("缺少单个模型的工具依据。"));
    };
    if Some(model) != target.model_id.as_ref() {
        return Err(clarify("能力依据不属于所选模型。"));
    }
    if !caps.complete || caps.evidence_id.trim().is_empty() {
        return Err(unavailable("模型能力依据缺失或不完整。"));
    }
    check_nonnegative(caps.revision, "capabilityRevision")?;
    let observed = parse_rfc3339_millis(&caps.observed_at);
    let expires = parse_rfc3339_millis(&caps.expires_at);
    if !matches!((observed, expires), (Some(start), Some(end)) if start <= now_ms && now_ms < end) {
        return Err(stale("模型能力不在有效期内。"));
    }
    Ok(())
}

impl CoordinationDomain<'_> {
    /// Preview only. The selected route is explicit even when a template
    /// specifies a default. Recheck the live proposal and permissions at use.
    /// D1 binds the local lookup to the current actor, generation and selection.
    pub(crate) fn bot_capabilities(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        expected: &Bot,
        target: &SessionRoute,
        requested: &[String],
        current_model: impl FnOnce(&SessionRoute) -> Option<HarnessCapabilities>,
    ) -> CoordResult<BotCapabilities> {
        self.require_actor(actor, "read")?;
        check_id(&expected.id, "botId")?;
        check_id(&target.scope_id, "scopeId")?;
        if !self.facts.can_read_scope(actor, &target.scope_id)
            || !self.facts.can_read_bot_config(actor, &expected.id)
        {
            return Err(hidden());
        }
        let bot = self.live_bot(db, &expected.id)?.bot;
        if bot.state == BOT_DELETED {
            return Err(hidden());
        }
        if bot.state != BOT_ENABLED {
            return Err(not_permitted("Bot 未启用，不能选择工具。"));
        }
        if bot.revision != expected.revision || bot.config_version != expected.config_version {
            return Err(stale("Bot 状态或配置已变化，请重新选择。"));
        }
        let config = bots::config(db, &bot.id, bot.config_version)
            .map_err(db_err)?
            .ok_or_else(|| invalid("当前配置版本缺失。"))?;
        let now_ms = now_millis(now)?;
        check_id(&target.harness_id, "harnessId")?;
        check_id(&target.capabilities_id, "capabilitiesId")?;
        let model = target
            .model_id
            .as_deref()
            .ok_or_else(|| clarify("须明确选择模型。"))?;
        check_id(model, "modelId")?;
        let requested = dedup_ids(requested, "requested")?;
        let caps =
            current_model(target).ok_or_else(|| unavailable("当前环境的模型能力未经核实。"))?;
        check_model(now_ms, target, &caps)?;

        let mut view = BotCapabilities {
            config,
            capability_revision: caps.revision,
            allowed: Vec::new(),
            outside_role: Vec::new(),
            unsupported: Vec::new(),
        };
        for tool in requested {
            if !view.config.tools.contains(&tool) {
                view.outside_role.push(tool);
            } else if !caps.actions.contains(&tool) {
                view.unsupported.push(tool);
            } else {
                view.allowed.push(tool);
            }
        }
        Ok(view)
    }
}

#[cfg(test)]
mod tests;
