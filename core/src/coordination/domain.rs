use std::collections::{BTreeSet, HashMap, HashSet};

use handoff::api::coordination::{
    Bot, BotConfig, BotMemory, ChangeBotMemory, ChangeBotState, CoordinationChanged,
    CoordinationProposal, CoordinationStep, Director, DirectorChanged, DirectorInvitation,
    InvitationChanged, ParticipantChanged, Participation, ProposeCoordination, ReadCoordination,
    SaveBot, SaveTeam, SelectCoordination, SetDirector, SetInvitation, SetParticipation, Team,
};
use handoff::api::execution::{ReconcileToolReturn, ReturnToolResult};
use rusqlite::{Connection, Transaction};
use serde::{de::DeserializeOwned, Serialize};

use super::port::{ProposalDraft, StepDraft};
use super::store::{self, ImpactPreviewRow};
use super::time::{iso8601_millis, parse_rfc3339_millis};
use super::*;

const MAX_SAFE_INT: i64 = 9_007_199_254_740_991;

fn now_millis(now: &str) -> CoordResult<i64> {
    parse_rfc3339_millis(now).ok_or_else(|| invalid("核心时钟 now 必须是合法 RFC3339 时间戳。"))
}

fn check_id(value: &str, field: &str) -> CoordResult<()> {
    if value.is_empty() || value.trim() != value || value.len() > 1024 {
        return Err(invalid(format!("{field} 必须是非空且无首尾空白的引用。")));
    }
    Ok(())
}

fn check_nonnegative(value: i64, field: &str) -> CoordResult<()> {
    if !(0..=MAX_SAFE_INT).contains(&value) {
        return Err(invalid(format!("{field} 必须是非负安全整数。")));
    }
    Ok(())
}

fn trimmed(value: &str, field: &str) -> CoordResult<String> {
    let t = value.trim();
    if t.is_empty() {
        return Err(invalid(format!("{field} 去除首尾空白后不能为空。")));
    }
    Ok(t.to_string())
}

fn dedup_ids(items: &[String], field: &str) -> CoordResult<Vec<String>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for item in items {
        check_id(item, field)?;
        if seen.insert(item.clone()) {
            out.push(item.clone());
        }
    }
    Ok(out)
}

pub(crate) fn principal_key(actor: &ActorContext) -> String {
    format!(
        "{}|{}|{}|{}|{}",
        actor.source_id, actor.account_id, actor.profile_id, actor.actor_kind, actor.user_id
    )
}

enum Dedup<T> {
    None,
    Replay(T),
}

fn dedup_check<T: DeserializeOwned>(
    db: &Connection,
    actor: &ActorContext,
    action: &str,
    request_id: &str,
    params: &str,
) -> CoordResult<Dedup<T>> {
    check_id(request_id, "requestId")?;
    match store::request(db, request_id).map_err(db_err)? {
        None => Ok(Dedup::None),
        Some(row) => {
            if row.action != action
                || row.principal_key != principal_key(actor)
                || row.params != params
            {
                return Err(conflict(
                    "同一 requestId 已绑定其他主体、动作或参数，不返回旧结果。",
                ));
            }
            let value: T = serde_json::from_str(&row.result_json).map_err(db_err)?;
            Ok(Dedup::Replay(value))
        }
    }
}

fn dedup_put<T: Serialize>(
    tx: &Transaction<'_>,
    actor: &ActorContext,
    action: &str,
    request_id: &str,
    params: &str,
    result: &T,
    now: &str,
) -> CoordResult<()> {
    let result_json = serde_json::to_string(result).map_err(db_err)?;
    store::request_insert(
        tx,
        request_id,
        &store::RequestRow {
            action: action.to_string(),
            principal_key: principal_key(actor),
            params: params.to_string(),
            result_json,
        },
        now,
    )
    .map_err(db_err)
}

fn fingerprint<T: Serialize>(value: &T) -> CoordResult<String> {
    serde_json::to_string(value).map_err(db_err)
}

fn emit_participant(
    tx: &Transaction<'_>,
    kind: &str,
    target_ref: &str,
    revision: i64,
    at: &str,
) -> CoordResult<()> {
    let event_id = store::next_id(tx, "ev").map_err(db_err)?;
    let ev = ParticipantChanged {
        event_id: event_id.clone(),
        kind: kind.to_string(),
        target_ref: target_ref.to_string(),
        revision,
        at: at.to_string(),
    };
    let payload = serde_json::to_string(&ev).map_err(db_err)?;
    store::event_insert(tx, &event_id, "ParticipantChanged", &payload, at).map_err(db_err)
}

fn emit_director(
    tx: &Transaction<'_>,
    user_id: &str,
    scope_ref: &str,
    revision: i64,
    at: &str,
) -> CoordResult<()> {
    let event_id = store::next_id(tx, "ev").map_err(db_err)?;
    let ev = DirectorChanged {
        event_id: event_id.clone(),
        user_id: user_id.to_string(),
        scope_ref: scope_ref.to_string(),
        revision,
        at: at.to_string(),
    };
    let payload = serde_json::to_string(&ev).map_err(db_err)?;
    store::event_insert(tx, &event_id, "DirectorChanged", &payload, at).map_err(db_err)
}

fn emit_proposal(
    tx: &Transaction<'_>,
    proposal_id: &str,
    revision: i64,
    state: &str,
    at: &str,
) -> CoordResult<()> {
    let event_id = store::next_id(tx, "ev").map_err(db_err)?;
    let ev = CoordinationChanged {
        event_id: event_id.clone(),
        proposal_id: proposal_id.to_string(),
        revision,
        state: state.to_string(),
        at: at.to_string(),
    };
    let payload = serde_json::to_string(&ev).map_err(db_err)?;
    store::event_insert(tx, &event_id, "CoordinationChanged", &payload, at).map_err(db_err)
}

fn emit_invitation(
    tx: &Transaction<'_>,
    proposal_id: &str,
    user_id: &str,
    revision: i64,
    at: &str,
) -> CoordResult<()> {
    let event_id = store::next_id(tx, "ev").map_err(db_err)?;
    let ev = InvitationChanged {
        event_id: event_id.clone(),
        proposal_id: proposal_id.to_string(),
        user_id: user_id.to_string(),
        revision,
        at: at.to_string(),
    };
    let payload = serde_json::to_string(&ev).map_err(db_err)?;
    store::event_insert(tx, &event_id, "InvitationChanged", &payload, at).map_err(db_err)
}

fn part_key_ref(sk: &str, sid: &str, ck: &str, cid: &str) -> String {
    format!("{sk}:{sid}|{ck}:{cid}")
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

struct ValidatedStep {
    draft: StepDraft,
    input_refs: Vec<String>,
    expires_ms: i64,
}

struct ValidatedProposal {
    as_of_ms: i64,
    expires_ms: i64,
    steps: Vec<ValidatedStep>,
}

impl<'f> CoordinationDomain<'f> {
    fn begin_tx<'d>(&self, db: &'d Connection) -> CoordResult<Transaction<'d>> {
        init(db).map_err(db_err)?;
        db.unchecked_transaction().map_err(db_err)
    }

    fn require_actor(&self, actor: &ActorContext, permission: &str) -> CoordResult<()> {
        if !actor.verified || actor.user_id.trim().is_empty() || actor.source_id.trim().is_empty() {
            return Err(sender_err());
        }
        if !actor.has(permission) {
            return Err(hidden());
        }
        if actor.actor_kind == "user" && self.facts.verified_user(&actor.user_id).is_none() {
            return Err(sender_err());
        }
        Ok(())
    }

    fn require_human(&self, actor: &ActorContext, permission: &str) -> CoordResult<()> {
        self.require_actor(actor, permission)?;
        if actor.actor_kind != "user" || self.facts.verified_user(&actor.user_id).is_none() {
            return Err(hidden());
        }
        Ok(())
    }

    fn live_bot(&self, db: &Connection, bot_id: &str) -> CoordResult<store::BotRow> {
        store::bot(db, bot_id).map_err(db_err)?.ok_or_else(hidden)
    }

    fn validate_config_draft(&self, draft: &super::port::BotConfigDraft) -> CoordResult<BotConfig> {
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
            let current = store::bot(&tx, bot_id)
                .map_err(db_err)?
                .ok_or_else(hidden)?;
            if !self.facts.can_manage_bot(actor, &current.bot.owner_id) {
                return Err(hidden());
            }
            if current.bot.state == BOT_DELETED {
                return Err(invalid("已删除 Bot 不可修改或复活。"));
            }
            if current.bot.revision != req.expected_revision {
                return Err(stale("Bot expectedRevision 已过期。"));
            }
            let old_cfg = store::config(&tx, bot_id, current.bot.config_version)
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
                    store::config_insert(&tx, &cfg_template, now).map_err(db_err)?;
                }
                let seq = store::bump_seq(&tx).map_err(db_err)?;
                store::bot_update(
                    &tx,
                    &store::BotRow {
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
        store::config_insert(&tx, &cfg_template, now).map_err(db_err)?;
        let bot = Bot {
            id: bot_id,
            owner_id: actor.user_id.clone(),
            name,
            revision: 1,
            config_version: 1,
            state: BOT_ENABLED.to_string(),
        };
        let seq = store::bump_seq(&tx).map_err(db_err)?;
        store::bot_insert(
            &tx,
            &store::BotRow {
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

    pub fn save_team(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &SaveTeam,
    ) -> CoordResult<SaveTeamResult> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "write")?;
        let name = trimmed(&req.name, "name")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;
        if let Some(team_id) = req.team_id.as_deref() {
            check_id(team_id, "teamId")?;
            let existing = store::team(db, team_id)
                .map_err(db_err)?
                .ok_or_else(hidden)?;
            if !self.facts.can_manage_team(actor, &existing.team.owner_id) {
                return Err(hidden());
            }
        }

        let params = fingerprint(req)?;
        let tx = self.begin_tx(db)?;
        match dedup_check::<SaveTeamResult>(&tx, actor, "SaveTeam", &req.request_id, &params)? {
            Dedup::Replay(mut r) => {
                r.replayed = true;
                tx.commit().map_err(db_err)?;
                return Ok(r);
            }
            Dedup::None => {}
        }

        if let Some(team_id) = req.team_id.as_deref() {
            let current = store::team(&tx, team_id)
                .map_err(db_err)?
                .ok_or_else(hidden)?;
            if !self.facts.can_manage_team(actor, &current.team.owner_id) {
                return Err(hidden());
            }
            if current.team.revision != req.expected_revision {
                return Err(stale("Team expectedRevision 已过期。"));
            }
            let mut team = current.team.clone();
            if team.name != name {
                team.name = name;
                team.revision += 1;
                let seq = store::bump_seq(&tx).map_err(db_err)?;
                store::team_update(
                    &tx,
                    &store::TeamRow {
                        team: team.clone(),
                        updated_ms: now_ms,
                        updated_seq: seq,
                    },
                    now,
                )
                .map_err(db_err)?;
                emit_participant(&tx, "team", &team.id, team.revision, now)?;
            }
            let result = SaveTeamResult {
                team,
                replayed: false,
            };
            dedup_put(
                &tx,
                actor,
                "SaveTeam",
                &req.request_id,
                &params,
                &result,
                now,
            )?;
            tx.commit().map_err(db_err)?;
            return Ok(result);
        }

        if req.expected_revision != 0 {
            return Err(stale("创建 Team 的 expectedRevision 必须为 0。"));
        }
        let team = Team {
            id: store::next_id(&tx, "team").map_err(db_err)?,
            name,
            owner_id: actor.user_id.clone(),
            revision: 1,
        };
        let seq = store::bump_seq(&tx).map_err(db_err)?;
        store::team_insert(
            &tx,
            &store::TeamRow {
                team: team.clone(),
                updated_ms: now_ms,
                updated_seq: seq,
            },
            now,
        )
        .map_err(db_err)?;
        emit_participant(&tx, "team", &team.id, team.revision, now)?;
        let result = SaveTeamResult {
            team,
            replayed: false,
        };
        dedup_put(
            &tx,
            actor,
            "SaveTeam",
            &req.request_id,
            &params,
            &result,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }

    fn stale_bot_proposals(
        &self,
        tx: &Transaction<'_>,
        bot_id: &str,
        new_config_version: Option<i64>,
        now: &str,
        now_ms: i64,
    ) -> CoordResult<Vec<String>> {
        let mut affected = Vec::new();
        for row in store::proposals_all(tx).map_err(db_err)? {
            if !matches!(row.prop.state.as_str(), PROP_OPEN | PROP_SELECTED) {
                continue;
            }
            if row.prop.bot_id.as_deref() != Some(bot_id) {
                continue;
            }
            if let Some(cv) = new_config_version {
                if row.prop.config_version == Some(cv) {
                    continue;
                }
            }
            let new_rev = row.prop.revision + 1;
            let seq = store::bump_seq(tx).map_err(db_err)?;
            store::proposal_update_state(tx, &row.prop.id, PROP_STALE, new_rev, now_ms, seq, now)
                .map_err(db_err)?;
            emit_proposal(tx, &row.prop.id, new_rev, PROP_STALE, now)?;
            affected.push(row.prop.id);
        }
        Ok(affected)
    }

    fn role_snapshot_stale(&self, tx: &Connection, p: &CoordinationProposal, now_ms: i64) -> bool {
        if p.director_revision.is_some() || p.origin_kind == "director" {
            let ok = match store::director(tx, &p.user_id, &p.scope_ref).map_err(db_err) {
                Ok(Some(d)) => {
                    d.dir.bot_id.is_some()
                        && d.dir.bot_id == p.bot_id
                        && Some(d.dir.revision) == p.director_revision
                        && d.expires_ms.is_some_and(|exp| now_ms < exp)
                }
                _ => false,
            };
            if !ok {
                return true;
            }
        }
        if let Some(bot_id) = &p.bot_id {
            let ok = match store::bot(tx, bot_id).map_err(db_err) {
                Ok(Some(b)) => {
                    b.bot.state == BOT_ENABLED
                        && p.config_version.is_none_or(|cv| b.bot.config_version == cv)
                }
                _ => false,
            };
            if !ok {
                return true;
            }
        }
        false
    }

    fn bot_impact_data(
        &self,
        db: &Connection,
        bot_id: &str,
        bot_revision: i64,
    ) -> CoordResult<BotImpactData> {
        let mut scopes: Vec<String> = store::directors_for_bot(db, bot_id)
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
        let mut mem_ids: Vec<String> = store::memories_for_bot(db, bot_id)
            .map_err(db_err)?
            .into_iter()
            .filter(|m| !m.deleted)
            .map(|m| m.mem.id)
            .collect();
        mem_ids.sort();
        let mut open_props: Vec<String> = store::proposals_all(db)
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
        store::impact_insert(
            &tx,
            &ImpactPreviewRow {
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

    pub fn preview_container_cleanup(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        container_kind: &str,
        container_id: &str,
    ) -> CoordResult<ContainerImpactView> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "read")?;
        check_id(container_kind, "containerKind")?;
        check_id(container_id, "containerId")?;
        let parts = store::participations_for_container(db, container_kind, container_id)
            .map_err(db_err)?;
        for p in &parts {
            if !self.facts.can_manage_participation(
                actor,
                &p.part.subject_kind,
                &p.part.subject_id,
                container_kind,
                container_id,
            ) {
                return Err(hidden());
            }
        }
        let mut active: Vec<String> = parts
            .into_iter()
            .filter(|p| p.part.present)
            .map(|p| {
                part_key_ref(
                    &p.part.subject_kind,
                    &p.part.subject_id,
                    &p.part.container_kind,
                    &p.part.container_id,
                )
            })
            .collect();
        active.sort();
        let fp = fingerprint(&(container_kind, container_id, &active))?;
        let expires_at = iso8601_millis(now_ms + self.impact_ttl_ms);
        let tx = self.begin_tx(db)?;
        let impact_ref = store::next_id(&tx, "imp").map_err(db_err)?;
        store::impact_insert(
            &tx,
            &ImpactPreviewRow {
                impact_ref: impact_ref.clone(),
                kind: "container".to_string(),
                bot_id: None,
                container_kind: Some(container_kind.to_string()),
                container_id: Some(container_id.to_string()),
                revision: 0,
                fingerprint: fp,
                expires_at: expires_at.clone(),
                expires_ms: now_ms + self.impact_ttl_ms,
            },
            now,
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(ContainerImpactView {
            impact_ref,
            container_kind: container_kind.to_string(),
            container_id: container_id.to_string(),
            active_participations: active,
            expires_at,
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

        let current = store::bot(&tx, &req.bot_id)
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
                let seats = store::directors_for_bot(&tx, &req.bot_id).map_err(db_err)?;
                for seat in seats {
                    let seq = store::bump_seq(&tx).map_err(db_err)?;
                    let next_rev = seat.dir.revision + 1;
                    store::director_upsert(
                        &tx,
                        &store::DirRow {
                            dir: Director {
                                revision: next_rev,
                                ..seat.dir.clone()
                            },
                            expires_ms: seat.expires_ms,
                            updated_ms: now_ms,
                            updated_seq: seq,
                        },
                        now,
                    )
                    .map_err(db_err)?;
                    emit_director(&tx, &seat.dir.user_id, &seat.dir.scope_ref, next_rev, now)?;
                }
                self.stale_bot_proposals(&tx, &req.bot_id, None, now, now_ms)?;
            }
            BOT_ENABLED => {
                if bot.state != BOT_DISABLED {
                    return Err(invalid("只有 disabled 状态的 Bot 才能重新启用。"));
                }
                if !self.facts.can_enable_bot(actor, &req.bot_id) {
                    return Err(not_permitted("重新启用重验配置或许可未通过。"));
                }
                let cfg = store::config(&tx, &bot.id, bot.config_version)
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
                let seats = store::directors_for_bot(&tx, &req.bot_id).map_err(db_err)?;
                for seat in seats {
                    let seq = store::bump_seq(&tx).map_err(db_err)?;
                    let next_rev = seat.dir.revision + 1;
                    store::director_upsert(
                        &tx,
                        &store::DirRow {
                            dir: Director {
                                revision: next_rev,
                                ..seat.dir.clone()
                            },
                            expires_ms: seat.expires_ms,
                            updated_ms: now_ms,
                            updated_seq: seq,
                        },
                        now,
                    )
                    .map_err(db_err)?;
                    emit_director(&tx, &seat.dir.user_id, &seat.dir.scope_ref, next_rev, now)?;
                }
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
                let preview = store::impact_get(&tx, impact_ref)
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
                for mut m in store::memories_for_bot(&tx, &bot.id).map_err(db_err)? {
                    if m.deleted {
                        continue;
                    }
                    m.deleted = true;
                    m.mem.content_ref = None;
                    m.mem.revision += 1;
                    let seq = store::bump_seq(&tx).map_err(db_err)?;
                    m.updated_ms = now_ms;
                    m.updated_seq = seq;
                    store::memory_update(&tx, &m, now).map_err(db_err)?;
                    emit_participant(&tx, "memory", &m.mem.id, m.mem.revision, now)?;
                }
                store::cache_clear_for_bot(&tx, &bot.id).map_err(db_err)?;
                for p in store::participations_for_subject_bot(&tx, &bot.id).map_err(db_err)? {
                    if !p.part.present {
                        continue;
                    }
                    let mut part = p.part;
                    part.present = false;
                    part.revision += 1;
                    let seq = store::bump_seq(&tx).map_err(db_err)?;
                    store::participation_upsert(
                        &tx,
                        &store::PartRow {
                            part: part.clone(),
                            updated_ms: now_ms,
                            updated_seq: seq,
                        },
                        now,
                    )
                    .map_err(db_err)?;
                    emit_participant(
                        &tx,
                        "participation",
                        &part_key_ref(
                            &part.subject_kind,
                            &part.subject_id,
                            &part.container_kind,
                            &part.container_id,
                        ),
                        part.revision,
                        now,
                    )?;
                }
                self.stale_bot_proposals(&tx, &bot.id, None, now, now_ms)?;
                store::impact_delete_for_bot(&tx, &bot.id).map_err(db_err)?;
            }
            _ => return Err(invalid("未知目标状态。")),
        }

        if req.state != BOT_DELETED || bot.state == BOT_DELETED {
            let seq = store::bump_seq(&tx).map_err(db_err)?;
            store::bot_update(
                &tx,
                &store::BotRow {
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

    pub fn set_participation(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &SetParticipation,
    ) -> CoordResult<SetParticipationResult> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "write")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;
        check_nonnegative(req.container_revision, "containerRevision")?;
        if !matches!(req.subject_kind.as_str(), "User" | "Bot")
            || !matches!(req.container_kind.as_str(), "Team" | "Chat" | "Project")
        {
            return Err(invalid(
                "SetParticipation 仅接受 subjectKind(User/Bot) × containerKind(Team/Chat/Project) 六种组合。",
            ));
        }
        check_id(&req.subject_id, "subjectId")?;
        check_id(&req.container_id, "containerId")?;

        let current_container_rev = self.check_participation_access(db, actor, req)?;
        let params = fingerprint(req)?;
        let tx = self.begin_tx(db)?;
        match dedup_check::<SetParticipationResult>(
            &tx,
            actor,
            "SetParticipation",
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
        self.check_participation_access(db, actor, req)?;
        if req.container_revision != current_container_rev {
            return Err(stale("容器 containerRevision 与当前修订不一致。"));
        }
        let existing = store::participation(
            &tx,
            &req.subject_kind,
            &req.subject_id,
            &req.container_kind,
            &req.container_id,
        )
        .map_err(db_err)?;
        let old_rev = existing.as_ref().map_or(0, |e| e.part.revision);
        if old_rev != req.expected_revision {
            return Err(stale(
                "参与关系 expectedRevision 已过期（旧窗口不得重入）。",
            ));
        }
        let old_present = existing.as_ref().is_some_and(|e| e.part.present);
        let mut part = Participation {
            subject_kind: req.subject_kind.clone(),
            subject_id: req.subject_id.clone(),
            container_kind: req.container_kind.clone(),
            container_id: req.container_id.clone(),
            present: req.present,
            revision: old_rev,
        };
        if existing.is_none() || old_present != req.present {
            part.revision = old_rev + 1;
            let seq = store::bump_seq(&tx).map_err(db_err)?;
            store::participation_upsert(
                &tx,
                &store::PartRow {
                    part: part.clone(),
                    updated_ms: now_ms,
                    updated_seq: seq,
                },
                now,
            )
            .map_err(db_err)?;
            emit_participant(
                &tx,
                "participation",
                &part_key_ref(
                    &part.subject_kind,
                    &part.subject_id,
                    &part.container_kind,
                    &part.container_id,
                ),
                part.revision,
                now,
            )?;
        }
        let result = SetParticipationResult {
            participation: part,
            replayed: false,
        };
        dedup_put(
            &tx,
            actor,
            "SetParticipation",
            &req.request_id,
            &params,
            &result,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }

    fn check_participation_access(
        &self,
        db: &Connection,
        actor: &ActorContext,
        req: &SetParticipation,
    ) -> CoordResult<i64> {
        let subject_ok = match req.subject_kind.as_str() {
            "User" => self.facts.verified_user(&req.subject_id).is_some(),
            "Bot" => store::bot(db, &req.subject_id)
                .map_err(db_err)?
                .is_some_and(|b| b.bot.state != BOT_DELETED),
            _ => false,
        };
        if !subject_ok {
            return Err(hidden());
        }
        let container_rev = match req.container_kind.as_str() {
            "Team" => store::team(db, &req.container_id)
                .map_err(db_err)?
                .map(|t| t.team.revision)
                .ok_or_else(hidden)?,
            "Chat" | "Project" => {
                let f = self
                    .facts
                    .container_fact(&req.container_kind, &req.container_id)
                    .filter(|f| !f.deleted && f.revision >= 1)
                    .ok_or_else(hidden)?;
                f.revision
            }
            _ => return Err(hidden()),
        };
        if !self.facts.can_manage_participation(
            actor,
            &req.subject_kind,
            &req.subject_id,
            &req.container_kind,
            &req.container_id,
        ) {
            return Err(hidden());
        }
        Ok(container_rev)
    }

    pub fn project_participation_projection(
        &self,
        db: &Connection,
        actor: &ActorContext,
        project_id: &str,
    ) -> CoordResult<Vec<Participation>> {
        self.require_actor(actor, "read")?;
        check_id(project_id, "projectId")?;
        let f = self
            .facts
            .container_fact("Project", project_id)
            .filter(|f| !f.deleted)
            .ok_or_else(hidden)?;
        let _ = f;
        init(db).map_err(db_err)?;
        if !self.facts.can_read_scope(actor, project_id) {
            return Err(hidden());
        }
        Ok(
            store::participations_for_container(db, "Project", project_id)
                .map_err(db_err)?
                .into_iter()
                .filter(|p| p.part.present)
                .map(|p| p.part)
                .collect(),
        )
    }

    pub fn cleanup_deleted_container(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        container_kind: &str,
        container_id: &str,
        impact_ref: &str,
    ) -> CoordResult<usize> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "write")?;
        check_id(impact_ref, "impactRef")?;
        let container_gone = match container_kind {
            "Team" => store::team(db, container_id).map_err(db_err)?.is_none(),
            "Chat" | "Project" => self
                .facts
                .container_fact(container_kind, container_id)
                .map_or(true, |f| f.deleted),
            _ => false,
        };
        if !container_gone {
            return Err(clarify("容器尚未删除，不能执行删除清理。"));
        }
        let tx = self.begin_tx(db)?;
        let preview = store::impact_get(&tx, impact_ref)
            .map_err(db_err)?
            .filter(|p| {
                p.kind == "container"
                    && p.container_kind.as_deref() == Some(container_kind)
                    && p.container_id.as_deref() == Some(container_id)
            })
            .ok_or_else(|| clarify("容器清理 impactRef 不匹配。"))?;
        if now_ms >= preview.expires_ms {
            return Err(stale("容器清理预览已过期，请重新预览。"));
        }
        let rows = store::participations_for_container(&tx, container_kind, container_id)
            .map_err(db_err)?;
        let mut current_active: Vec<String> = rows
            .iter()
            .filter(|p| p.part.present)
            .map(|p| {
                part_key_ref(
                    &p.part.subject_kind,
                    &p.part.subject_id,
                    &p.part.container_kind,
                    &p.part.container_id,
                )
            })
            .collect();
        current_active.sort();
        if fingerprint(&(container_kind, container_id, &current_active))? != preview.fingerprint {
            return Err(stale("参与关系在预览后已变化，请重新预览。"));
        }
        let mut cleaned = 0usize;
        for row in rows {
            if !row.part.present {
                continue;
            }
            if !self.facts.can_manage_participation(
                actor,
                &row.part.subject_kind,
                &row.part.subject_id,
                container_kind,
                container_id,
            ) {
                return Err(hidden());
            }
            let mut part = row.part;
            part.present = false;
            part.revision += 1;
            let seq = store::bump_seq(&tx).map_err(db_err)?;
            store::participation_upsert(
                &tx,
                &store::PartRow {
                    part: part.clone(),
                    updated_ms: now_ms,
                    updated_seq: seq,
                },
                now,
            )
            .map_err(db_err)?;
            emit_participant(
                &tx,
                "participation",
                &part_key_ref(
                    &part.subject_kind,
                    &part.subject_id,
                    &part.container_kind,
                    &part.container_id,
                ),
                part.revision,
                now,
            )?;
            cleaned += 1;
        }
        tx.commit().map_err(db_err)?;
        Ok(cleaned)
    }

    fn validate_memory_draft(
        &self,
        db: &Connection,
        actor: &ActorContext,
        draft_ref: &str,
        expected_bot_id: &str,
        now_ms: i64,
    ) -> CoordResult<(super::port::MemoryDraft, i64)> {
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
        if store::is_source_revoked(db, &draft.source_ref).map_err(db_err)? {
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
            let m = store::memory(db, mid).map_err(db_err)?.ok_or_else(hidden)?;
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

        let bot_now = store::bot(&tx, &req.bot_id)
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
            store::memory_insert(
                &tx,
                &store::MemRow {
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
        let mut row = store::memory(&tx, mid)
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
                store::memory_update(&tx, &row, now).map_err(db_err)?;
                emit_participant(&tx, "memory", &row.mem.id, row.mem.revision, now)?;
            }
            store::cache_clear(&tx, mid).map_err(db_err)?;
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
        store::memory_update(&tx, &row, now).map_err(db_err)?;
        store::cache_clear(&tx, mid).map_err(db_err)?;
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

    fn memory_readable(
        &self,
        db: &Connection,
        actor: &ActorContext,
        row: &store::MemRow,
        req_scope: &str,
        now_ms: i64,
    ) -> bool {
        if row.deleted || row.source_revoked || now_ms >= row.expires_ms {
            return false;
        }
        if store::is_source_revoked(db, &row.mem.source_ref).unwrap_or(true) {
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
        store::mark_source_revoked(&tx, source_ref).map_err(db_err)?;
        let mut count = 0usize;
        for mut row in store::memories_all(&tx).map_err(db_err)? {
            if row.mem.source_ref != source_ref || row.source_revoked || row.deleted {
                continue;
            }
            row.source_revoked = true;
            row.mem.content_ref = None;
            row.mem.revision += 1;
            let seq = store::bump_seq(&tx).map_err(db_err)?;
            row.updated_ms = now_ms;
            row.updated_seq = seq;
            store::memory_update(&tx, &row, now).map_err(db_err)?;
            store::cache_clear(&tx, &row.mem.id).map_err(db_err)?;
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
        let rows = store::memories_for_bot(db, bot_id).map_err(db_err)?;
        let tx = self.begin_tx(db)?;
        let mut count = 0usize;
        for row in &rows {
            if self.memory_readable(db, actor, row, &row.mem.scope_ref, now_ms) {
                if let Some(content) = &row.mem.content_ref {
                    store::cache_put(&tx, &row.mem.id, content, now).map_err(db_err)?;
                    count += 1;
                }
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(count)
    }

    pub fn set_director(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &SetDirector,
    ) -> CoordResult<SetDirectorResult> {
        let now_ms = now_millis(now)?;
        self.require_human(actor, "write")?;
        if req.user_id != actor.user_id {
            return Err(hidden());
        }
        check_id(&req.user_id, "userId")?;
        check_id(&req.scope_ref, "scopeRef")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;
        if self.facts.verified_user(&req.user_id).is_none()
            || !self.facts.can_write_scope(actor, &req.scope_ref)
        {
            return Err(hidden());
        }
        if req.bot_id.is_none() && req.expires_at.is_some() {
            return Err(invalid("退出 Director 必须同时清空 botId 与 expiresAt。"));
        }
        if req.bot_id.is_some() && req.expires_at.is_none() {
            return Err(invalid("任命 Director 必须提供有效截止时间 expiresAt。"));
        }
        if let Some(bid) = req.bot_id.as_deref() {
            check_id(bid, "botId")?;
        }

        let params = fingerprint(req)?;
        let tx = self.begin_tx(db)?;
        match dedup_check::<SetDirectorResult>(&tx, actor, "SetDirector", &req.request_id, &params)?
        {
            Dedup::Replay(mut r) => {
                r.replayed = true;
                tx.commit().map_err(db_err)?;
                return Ok(r);
            }
            Dedup::None => {}
        }

        let current = store::director(&tx, &req.user_id, &req.scope_ref).map_err(db_err)?;
        let old_rev = current.as_ref().map_or(0, |d| d.dir.revision);
        if old_rev != req.expected_revision {
            return Err(stale("Director expectedRevision 已过期。"));
        }
        if current.is_none() && req.bot_id.is_none() {
            let dir = Director {
                user_id: req.user_id.clone(),
                scope_ref: req.scope_ref.clone(),
                bot_id: None,
                revision: 0,
                expires_at: None,
            };
            let result = SetDirectorResult {
                director: dir,
                affected_proposals: vec![],
                replayed: false,
            };
            dedup_put(
                &tx,
                actor,
                "SetDirector",
                &req.request_id,
                &params,
                &result,
                now,
            )?;
            tx.commit().map_err(db_err)?;
            return Ok(result);
        }
        let expires_ms = match req.expires_at.as_deref() {
            Some(exp) => {
                let ms = parse_rfc3339_millis(exp)
                    .ok_or_else(|| invalid("Director expiresAt 必须是合法 RFC3339 时间戳。"))?;
                if now_ms >= ms {
                    return Err(expired("Director 任命截止时间必须晚于当前时间。"));
                }
                Some(ms)
            }
            None => None,
        };
        if let Some(bid) = req.bot_id.as_deref() {
            let bot = store::bot(&tx, bid)
                .map_err(db_err)?
                .ok_or_else(|| not_permitted("Director 任命的 Bot 不存在或未启用。"))?;
            if bot.bot.state != BOT_ENABLED {
                return Err(not_permitted("只能任命已启用状态的 Bot 担任 Director。"));
            }
        }

        let same = current
            .as_ref()
            .is_some_and(|d| d.dir.bot_id == req.bot_id && d.dir.expires_at == req.expires_at);
        let mut affected = Vec::new();
        let dir = if same {
            current.as_ref().map(|d| d.dir.clone()).ok_or_else(hidden)?
        } else {
            let next_rev = old_rev + 1;
            let dir = Director {
                user_id: req.user_id.clone(),
                scope_ref: req.scope_ref.clone(),
                bot_id: req.bot_id.clone(),
                revision: next_rev,
                expires_at: req.expires_at.clone(),
            };
            let seq = store::bump_seq(&tx).map_err(db_err)?;
            store::director_upsert(
                &tx,
                &store::DirRow {
                    dir: dir.clone(),
                    expires_ms,
                    updated_ms: now_ms,
                    updated_seq: seq,
                },
                now,
            )
            .map_err(db_err)?;
            emit_director(&tx, &dir.user_id, &dir.scope_ref, dir.revision, now)?;

            for row in store::proposals_all(&tx).map_err(db_err)? {
                if !matches!(row.prop.state.as_str(), PROP_OPEN | PROP_SELECTED) {
                    continue;
                }
                if row.prop.user_id != req.user_id || row.prop.scope_ref != req.scope_ref {
                    continue;
                }
                let depends_on_role =
                    row.prop.director_revision.is_some() || row.prop.origin_kind == "director";
                if depends_on_role {
                    let next_p_rev = row.prop.revision + 1;
                    let seq2 = store::bump_seq(&tx).map_err(db_err)?;
                    store::proposal_update_state(
                        &tx,
                        &row.prop.id,
                        PROP_STALE,
                        next_p_rev,
                        now_ms,
                        seq2,
                        now,
                    )
                    .map_err(db_err)?;
                    emit_proposal(&tx, &row.prop.id, next_p_rev, PROP_STALE, now)?;
                    affected.push(row.prop.id);
                }
            }
            dir
        };

        let result = SetDirectorResult {
            director: dir,
            affected_proposals: affected,
            replayed: false,
        };
        dedup_put(
            &tx,
            actor,
            "SetDirector",
            &req.request_id,
            &params,
            &result,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }
}

fn paginate_items<T>(
    mut rows: Vec<(i64, String, T)>,
    last: Option<&(i64, String)>,
    page_size: usize,
) -> (Vec<T>, Option<(i64, String)>) {
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let filtered: Vec<(i64, String, T)> = rows
        .into_iter()
        .filter(|(ms, key, _)| {
            last.is_none_or(|(lms, lkey)| (ms, key.as_str()) > (lms, lkey.as_str()))
        })
        .collect();
    let more = filtered.len() > page_size;
    let taken: Vec<(i64, String, T)> = filtered.into_iter().take(page_size).collect();
    let next_pos = if more {
        taken.last().map(|(ms, key, _)| (*ms, key.clone()))
    } else {
        None
    };
    (taken.into_iter().map(|(_, _, t)| t).collect(), next_pos)
}

impl<'f> CoordinationDomain<'f> {
    fn proposal_readable(&self, actor: &ActorContext, p: &CoordinationProposal) -> bool {
        self.facts.can_read_scope(actor, &p.scope_ref)
            && self
                .facts
                .object_visible(actor, "CoordinationProposal", &p.id)
    }

    fn validate_proposal_draft(
        &self,
        db: &Connection,
        actor: &ActorContext,
        draft: &ProposalDraft,
        now_ms: i64,
    ) -> CoordResult<ValidatedProposal> {
        check_id(&draft.user_id, "userId")?;
        check_id(&draft.scope_ref, "scopeRef")?;
        check_id(&draft.origin_ref, "originRef")?;
        if !matches!(
            draft.origin_kind.as_str(),
            "tool" | "director" | "flow" | "local"
        ) {
            return Err(invalid("originKind 只能是 tool、director、flow 或 local。"));
        }
        if self.facts.verified_user(&draft.user_id).is_none() {
            return Err(hidden());
        }
        let _ = trimmed(&draft.reason, "reason")?;
        let _ = trimmed(&draft.impact, "impact")?;
        if let Some(u) = &draft.uncertainty {
            trimmed(u, "uncertainty")?;
        }
        let as_of_ms = parse_rfc3339_millis(&draft.as_of)
            .ok_or_else(|| invalid("asOf 必须是合法 RFC3339 时间戳。"))?;
        let expires_ms = parse_rfc3339_millis(&draft.expires_at)
            .ok_or_else(|| invalid("expiresAt 必须是合法 RFC3339 时间戳。"))?;
        if now_ms >= expires_ms {
            return Err(expired("提议期限已到，不能保存过期提议。"));
        }
        if as_of_ms > expires_ms {
            return Err(invalid("asOf 不得晚于提议 expiresAt。"));
        }
        let evidence_refs = dedup_ids(&draft.evidence_refs, "evidenceRefs")?;
        for e in &evidence_refs {
            if !self.facts.evidence_readable(actor, e) {
                return Err(hidden());
            }
        }

        if draft.bot_id.is_some() != draft.config_version.is_some() {
            return Err(invalid(
                "按 Bot 提议时 botId 与 configVersion 必须成对出现。",
            ));
        }
        if let Some(bot_id) = draft.bot_id.as_deref() {
            check_id(bot_id, "botId")?;
            let cv = draft.config_version.unwrap_or(0);
            if cv < 1 || cv > MAX_SAFE_INT {
                return Err(invalid("configVersion 必须从 1 开始的安全整数。"));
            }
            let bot = store::bot(db, bot_id)
                .map_err(db_err)?
                .ok_or_else(|| not_permitted("提议引用的 Bot 不存在或未启用。"))?;
            if bot.bot.state != BOT_ENABLED {
                return Err(not_permitted("已停用或删除的 Bot 不能发起新协调提议。"));
            }
            if bot.bot.config_version != cv {
                return Err(stale("提议绑定的 configVersion 不是该 Bot 当前配置版本。"));
            }
        }

        if draft.origin_kind == "director" && draft.director_revision.is_none() {
            return Err(invalid("依赖 Director 的提议必须提供 directorRevision。"));
        }
        if let Some(dr) = draft.director_revision {
            check_nonnegative(dr, "directorRevision")?;
            if draft.bot_id.is_none() {
                return Err(invalid("携带 directorRevision 的提议必须同时指定 botId。"));
            }
            let seat = store::director(db, &draft.user_id, &draft.scope_ref)
                .map_err(db_err)?
                .ok_or_else(|| clarify("指定服务对象与范围下不存在 Director 角色记录。"))?;
            if seat.dir.bot_id != draft.bot_id {
                return Err(clarify(
                    "directorRevision 对应的 Bot 与提议 botId 或服务对象不匹配。",
                ));
            }
            if seat.dir.revision != dr {
                return Err(stale("directorRevision 已失效，旧角色修订不可继续协调。"));
            }
            if !seat.expires_ms.is_some_and(|exp| now_ms < exp) {
                return Err(expired("Director 角色已超过截止时间。"));
            }
        }

        if !self.facts.verify_origin(
            actor,
            &draft.origin_kind,
            &draft.origin_ref,
            draft.bot_id.as_deref(),
        ) {
            return Err(not_permitted(
                "提议 originRef 未经可信来源核实（文本或自报编号不能充当发起方）。",
            ));
        }

        if let Some(cid) = draft.chat_id.as_deref() {
            check_id(cid, "chatId")?;
            if !self.facts.object_visible(actor, "Chat", cid) {
                return Err(hidden());
            }
        }
        if let Some(tid) = draft.task_id.as_deref() {
            check_id(tid, "taskId")?;
            if !self.facts.object_visible(actor, "Task", tid) {
                return Err(hidden());
            }
        }

        let mut keys = HashMap::new();
        for (i, s) in draft.steps.iter().enumerate() {
            check_id(&s.key, "step.key")?;
            if keys.insert(s.key.as_str(), i).is_some() {
                return Err(invalid(format!("步骤草稿键重复：{}", s.key)));
            }
        }

        let mut validated_steps = Vec::with_capacity(draft.steps.len());
        let mut indegree = vec![0usize; draft.steps.len()];
        let mut edges: Vec<Vec<usize>> = vec![Vec::new(); draft.steps.len()];
        for (i, s) in draft.steps.iter().enumerate() {
            let _ = trimmed(&s.purpose, "step.purpose")?;
            check_id(&s.target_ref, "step.targetRef")?;
            check_id(&s.return_scope_ref, "step.returnScopeRef")?;
            check_id(&s.limit_ref, "step.limitRef")?;
            if !self.facts.return_scope_valid(&s.return_scope_ref) {
                return Err(clarify(
                    "returnScopeRef 未指向有效的交还对象、渠道与范围约束。",
                ));
            }
            let limit = self
                .facts
                .limit_fact(&s.limit_ref)
                .filter(|l| l.valid)
                .ok_or_else(|| clarify("limitRef 未指向有效的逐步与全链限额。"))?;
            let _ = limit;
            let target = self
                .facts
                .target_fact(actor, &s.target_ref)
                .filter(|t| t.valid)
                .ok_or_else(|| clarify("targetRef 未指向有效目标或路线。"))?;
            let _ = target;
            let input_refs = dedup_ids(&s.input_refs, "step.inputRefs")?;
            for ir in &input_refs {
                match self.facts.input_ref_version(actor, ir) {
                    Some(f) if f.readable && !f.revoked && !f.version.trim().is_empty() => {}
                    _ => return Err(clarify("inputRefs 只允许列入当前获准可读的版本化引用。")),
                }
            }
            let step_exp = parse_rfc3339_millis(&s.expires_at)
                .ok_or_else(|| invalid("步骤 expiresAt 必须是合法 RFC3339 时间戳。"))?;
            if now_ms >= step_exp {
                return Err(expired("步骤期限已到期。"));
            }
            if step_exp > expires_ms {
                return Err(invalid("步骤期限不得超过所属提议的期限。"));
            }

            let after_keys = dedup_ids(&s.after, "step.after")?;
            let mut after_seen = HashSet::new();
            for dep_key in &after_keys {
                if dep_key == &s.key {
                    return Err(invalid(format!("步骤 {} 的 after 不能自指。", s.key)));
                }
                let &parent_idx = keys.get(dep_key.as_str()).ok_or_else(|| {
                    invalid(format!("after 引用了本提议外或缺失的步骤键 {dep_key}。"))
                })?;
                if after_seen.insert(parent_idx) {
                    indegree[i] += 1;
                    edges[parent_idx].push(i);
                }
            }

            validated_steps.push(ValidatedStep {
                draft: s.clone(),
                input_refs,
                expires_ms: step_exp,
            });
        }

        let mut queue: Vec<usize> = (0..indegree.len()).filter(|&i| indegree[i] == 0).collect();
        let mut processed = 0usize;
        while let Some(n) = queue.pop() {
            processed += 1;
            for &next in &edges[n] {
                indegree[next] -= 1;
                if indegree[next] == 0 {
                    queue.push(next);
                }
            }
        }
        if processed != draft.steps.len() {
            return Err(invalid("步骤 after 依赖存在环，拒绝保存提议。"));
        }

        Ok(ValidatedProposal {
            as_of_ms,
            expires_ms,
            steps: validated_steps,
        })
    }

    fn insert_new_proposal_tx(
        &self,
        tx: &Transaction<'_>,
        req: &ProposeCoordination,
        draft: &ProposalDraft,
        validated: &ValidatedProposal,
        now: &str,
        now_ms: i64,
    ) -> CoordResult<ProposeCoordinationResult> {
        if let Some(old_id) = req.supersedes_id.as_deref() {
            check_id(old_id, "supersedesId")?;
            let old = store::proposal(tx, old_id)
                .map_err(db_err)?
                .ok_or_else(hidden)?;
            if old.prop.revision != req.expected_revision {
                return Err(stale("被取代提议的 expectedRevision 已过期。"));
            }
            if old.prop.state != PROP_OPEN {
                return Err(stale("只能以新提议取代仍处于 open 状态的建议。"));
            }
            if old.prop.user_id != draft.user_id || old.prop.scope_ref != draft.scope_ref {
                return Err(clarify("取代提议必须保持同一服务对象与范围。"));
            }
            let new_old_rev = old.prop.revision + 1;
            let seq = store::bump_seq(tx).map_err(db_err)?;
            store::proposal_update_state(
                tx,
                &old.prop.id,
                PROP_STALE,
                new_old_rev,
                now_ms,
                seq,
                now,
            )
            .map_err(db_err)?;
            emit_proposal(tx, &old.prop.id, new_old_rev, PROP_STALE, now)?;
        } else if req.expected_revision != 0 {
            return Err(stale("新建提议 expectedRevision 必须为 0。"));
        }

        let prop_id = store::next_id(tx, "prop").map_err(db_err)?;
        let mut id_by_key = HashMap::new();
        let mut step_ids = Vec::with_capacity(validated.steps.len());
        for vs in &validated.steps {
            let sid = store::next_id(tx, "step").map_err(db_err)?;
            id_by_key.insert(vs.draft.key.clone(), sid.clone());
            step_ids.push(sid);
        }

        let mut steps = Vec::with_capacity(validated.steps.len());
        for (pos, vs) in validated.steps.iter().enumerate() {
            let mut after_ids = Vec::new();
            let after_dedup = dedup_ids(&vs.draft.after, "step.after")?;
            for dep_key in after_dedup {
                if let Some(mapped) = id_by_key.get(&dep_key) {
                    after_ids.push(mapped.clone());
                }
            }
            let step = CoordinationStep {
                id: step_ids[pos].clone(),
                proposal_id: prop_id.clone(),
                purpose: trimmed(&vs.draft.purpose, "step.purpose")?,
                target_ref: vs.draft.target_ref.clone(),
                input_refs: vs.input_refs.clone(),
                after: after_ids,
                return_scope_ref: vs.draft.return_scope_ref.clone(),
                limit_ref: vs.draft.limit_ref.clone(),
                expires_at: vs.draft.expires_at.clone(),
            };
            store::step_insert(
                tx,
                &store::StepRow {
                    step: step.clone(),
                    expires_ms: vs.expires_ms,
                    pos: pos as i64,
                },
            )
            .map_err(db_err)?;
            steps.push(step);
        }

        let evidence_refs = dedup_ids(&draft.evidence_refs, "evidenceRefs")?;
        let prop = CoordinationProposal {
            id: prop_id,
            revision: 1,
            user_id: draft.user_id.clone(),
            scope_ref: draft.scope_ref.clone(),
            origin_ref: draft.origin_ref.clone(),
            origin_kind: draft.origin_kind.clone(),
            bot_id: draft.bot_id.clone(),
            config_version: draft.config_version,
            director_revision: draft.director_revision,
            chat_id: draft.chat_id.clone(),
            task_id: draft.task_id.clone(),
            reason: trimmed(&draft.reason, "reason")?,
            impact: trimmed(&draft.impact, "impact")?,
            uncertainty: draft
                .uncertainty
                .as_deref()
                .map(|u| u.trim().to_string())
                .filter(|u| !u.is_empty()),
            evidence_refs,
            step_ids,
            as_of: draft.as_of.clone(),
            expires_at: draft.expires_at.clone(),
            state: PROP_OPEN.to_string(),
        };
        let seq = store::bump_seq(tx).map_err(db_err)?;
        store::proposal_insert(
            tx,
            &store::PropRow {
                prop: prop.clone(),
                as_of_ms: validated.as_of_ms,
                expires_ms: validated.expires_ms,
                updated_ms: now_ms,
                updated_seq: seq,
            },
            now,
        )
        .map_err(db_err)?;
        emit_proposal(tx, &prop.id, prop.revision, &prop.state, now)?;

        Ok(ProposeCoordinationResult {
            proposal: prop,
            steps,
            replayed: false,
        })
    }

    pub fn propose_coordination(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &ProposeCoordination,
    ) -> CoordResult<ProposeCoordinationResult> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "write")?;
        check_id(&req.draft_ref, "draftRef")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;
        let draft = self
            .facts
            .proposal_draft(&req.draft_ref)
            .ok_or_else(|| clarify("draftRef 不存在或不可解析。"))?;
        if !self.facts.can_write_scope(actor, &draft.scope_ref) {
            return Err(hidden());
        }
        if draft.user_id != actor.user_id
            && !self
                .facts
                .can_propose_for(actor, &draft.user_id, &draft.scope_ref)
        {
            return Err(hidden());
        }
        if let Some(old_id) = req.supersedes_id.as_deref() {
            let old = store::proposal(db, old_id)
                .map_err(db_err)?
                .ok_or_else(hidden)?;
            if !self.proposal_readable(actor, &old.prop) {
                return Err(hidden());
            }
        }
        let params = fingerprint(&(req, &draft))?;
        let tx = self.begin_tx(db)?;
        match dedup_check::<ProposeCoordinationResult>(
            &tx,
            actor,
            "ProposeCoordination",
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
        let validated = self.validate_proposal_draft(&tx, actor, &draft, now_ms)?;
        let result = self.insert_new_proposal_tx(&tx, req, &draft, &validated, now, now_ms)?;
        dedup_put(
            &tx,
            actor,
            "ProposeCoordination",
            &req.request_id,
            &params,
            &result,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }

    fn steps_ready_for_select(
        &self,
        actor: &ActorContext,
        p: &CoordinationProposal,
        steps: &[store::StepRow],
        now_ms: i64,
    ) -> CoordResult<()> {
        if p.uncertainty.is_some() {
            return Err(clarify(
                "提议仍含 uncertainty，须先澄清并重新提议，停在澄清。",
            ));
        }
        for row in steps {
            if now_ms >= row.expires_ms {
                return Err(clarify("步骤期限已到期，需重新预览。"));
            }
            let target = self
                .facts
                .target_fact(actor, &row.step.target_ref)
                .filter(|t| t.valid)
                .ok_or_else(|| clarify("步骤目标已不可核实，禁发。"))?;
            if target
                .version
                .as_deref()
                .is_none_or(|v| v.trim().is_empty())
            {
                return Err(clarify(
                    "步骤尚无具体产物/目标版本，不能凭受理回执填产物，禁发。",
                ));
            }
            for ir in &row.step.input_refs {
                match self.facts.input_ref_version(actor, ir) {
                    Some(f) if f.readable && !f.revoked && !f.version.trim().is_empty() => {}
                    _ => return Err(clarify("步骤输入引用已撤回、不可读或缺版本，禁发。")),
                }
            }
            let limit = self
                .facts
                .limit_fact(&row.step.limit_ref)
                .filter(|l| l.valid && l.remaining_attempts > 0 && l.chain_remaining_attempts > 0)
                .ok_or_else(|| clarify("步骤或全链额度不足/限额无效，禁发。"))?;
            let _ = limit;
            if !self.facts.return_scope_valid(&row.step.return_scope_ref) {
                return Err(clarify("交还范围已失效，禁发。"));
            }
        }
        Ok(())
    }

    pub fn select_coordination(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &SelectCoordination,
    ) -> CoordResult<SelectCoordinationResult> {
        let now_ms = now_millis(now)?;
        self.require_human(actor, "write")?;
        check_id(&req.proposal_id, "proposalId")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;
        let initial = store::proposal(db, &req.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if initial.prop.user_id != actor.user_id
            || !self.facts.can_read_scope(actor, &initial.prop.scope_ref)
        {
            return Err(hidden());
        }

        let params = fingerprint(req)?;
        let tx = self.begin_tx(db)?;
        match dedup_check::<SelectCoordinationResult>(
            &tx,
            actor,
            "SelectCoordination",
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

        let row = store::proposal(&tx, &req.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if row.prop.user_id != actor.user_id
            || !self.facts.can_read_scope(actor, &row.prop.scope_ref)
        {
            return Err(hidden());
        }
        if row.prop.revision != req.expected_revision {
            return Err(stale("建议 expectedRevision 已过期。"));
        }
        if !matches!(req.choice.as_str(), "select" | "withdraw") {
            return Err(invalid("choice 只能是 select 或 withdraw。"));
        }
        if matches!(row.prop.state.as_str(), PROP_STALE | PROP_WITHDRAWN) {
            return Err(invalid(
                "终态或已失效建议不可再变更；重新提议须使用新提议标识。",
            ));
        }

        if now_ms >= row.expires_ms || self.role_snapshot_stale(&tx, &row.prop, now_ms) {
            let next_rev = row.prop.revision + 1;
            let seq = store::bump_seq(&tx).map_err(db_err)?;
            store::proposal_update_state(&tx, &row.prop.id, PROP_STALE, next_rev, now_ms, seq, now)
                .map_err(db_err)?;
            emit_proposal(&tx, &row.prop.id, next_rev, PROP_STALE, now)?;
            tx.commit().map_err(db_err)?;
            return Err(stale(
                "建议已过期或角色/配置快照失效，已原子转为 stale，请重新预览。",
            ));
        }

        let steps = store::steps_for_proposal(&tx, &row.prop.id).map_err(db_err)?;
        let next_state = match req.choice.as_str() {
            "select" => {
                if row.prop.state != PROP_OPEN {
                    return Err(invalid("只有 open 建议可转为 selected。"));
                }
                self.steps_ready_for_select(actor, &row.prop, &steps, now_ms)?;
                PROP_SELECTED
            }
            "withdraw" => PROP_WITHDRAWN,
            _ => unreachable!(),
        };

        let next_rev = row.prop.revision + 1;
        let seq = store::bump_seq(&tx).map_err(db_err)?;
        store::proposal_update_state(&tx, &row.prop.id, next_state, next_rev, now_ms, seq, now)
            .map_err(db_err)?;
        emit_proposal(&tx, &row.prop.id, next_rev, next_state, now)?;
        let updated = store::proposal(&tx, &row.prop.id)
            .map_err(db_err)?
            .ok_or_else(hidden)?
            .prop;
        let result = SelectCoordinationResult {
            proposal: updated,
            dispatched: false,
            replayed: false,
        };
        dedup_put(
            &tx,
            actor,
            "SelectCoordination",
            &req.request_id,
            &params,
            &result,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }

    fn compute_notice(
        &self,
        db: &Connection,
        actor: &ActorContext,
        row: &store::InvRow,
        now_ms: i64,
    ) -> CoordResult<InvitationNotice> {
        let proposal = store::proposal(db, &row.inv.proposal_id).map_err(db_err)?;
        let prop_rev = proposal.as_ref().map_or(0, |p| p.prop.revision);
        let (should, reason) = match &proposal {
            None => (false, "proposal-hidden".to_string()),
            Some(p) if !self.proposal_readable(actor, &p.prop) => {
                (false, "proposal-hidden".to_string())
            }
            Some(p) => {
                if row.inv.muted {
                    (false, "muted".to_string())
                } else if p.prop.state != PROP_OPEN {
                    (false, format!("proposal-{}", p.prop.state.as_str()))
                } else if now_ms >= p.expires_ms {
                    (false, "proposal-expired".to_string())
                } else if now_ms < row.not_before_ms {
                    (false, "before-not-before".to_string())
                } else if let Some(blocked) =
                    self.facts.proposal_reminder_blocked(actor, &p.prop.id)
                {
                    (false, blocked)
                } else if row.last_prompt_prop_rev == p.prop.revision {
                    (false, "already-prompted".to_string())
                } else {
                    (true, "due".to_string())
                }
            }
        };
        Ok(InvitationNotice {
            proposal_id: row.inv.proposal_id.clone(),
            invitation_revision: row.inv.revision,
            proposal_revision: prop_rev,
            should_notify: should,
            reason,
        })
    }

    pub fn set_invitation(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &SetInvitation,
    ) -> CoordResult<SetInvitationResult> {
        let now_ms = now_millis(now)?;
        self.require_human(actor, "write")?;
        check_id(&req.proposal_id, "proposalId")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;
        let not_before_ms = parse_rfc3339_millis(&req.not_before)
            .ok_or_else(|| invalid("notBefore 必须是合法 RFC3339 时间戳。"))?;
        let proposal = store::proposal(db, &req.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if proposal.prop.user_id != actor.user_id
            || !self.facts.can_read_scope(actor, &proposal.prop.scope_ref)
        {
            return Err(hidden());
        }

        let params = fingerprint(req)?;
        let tx = self.begin_tx(db)?;
        match dedup_check::<SetInvitationResult>(
            &tx,
            actor,
            "SetInvitation",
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

        let existing = store::invitation(&tx, &req.proposal_id, &actor.user_id).map_err(db_err)?;
        let old_rev = existing.as_ref().map_or(0, |i| i.inv.revision);
        if old_rev != req.expected_revision {
            return Err(stale("DirectorInvitation expectedRevision 已过期。"));
        }
        let last_prompt = existing.as_ref().map_or(0, |i| i.last_prompt_prop_rev);
        let unchanged = existing
            .as_ref()
            .is_some_and(|e| e.inv.not_before == req.not_before && e.inv.muted == req.muted);
        let inv = if unchanged {
            existing
                .as_ref()
                .map(|i| i.inv.clone())
                .ok_or_else(hidden)?
        } else {
            let inv = DirectorInvitation {
                proposal_id: req.proposal_id.clone(),
                user_id: actor.user_id.clone(),
                revision: old_rev + 1,
                not_before: req.not_before.clone(),
                muted: req.muted,
            };
            let seq = store::bump_seq(&tx).map_err(db_err)?;
            store::invitation_upsert(
                &tx,
                &store::InvRow {
                    inv: inv.clone(),
                    not_before_ms,
                    last_prompt_prop_rev: last_prompt,
                    updated_ms: now_ms,
                    updated_seq: seq,
                },
                now,
                last_prompt,
            )
            .map_err(db_err)?;
            emit_invitation(&tx, &inv.proposal_id, &inv.user_id, inv.revision, now)?;
            inv
        };
        let inv_row = store::invitation(&tx, &req.proposal_id, &actor.user_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let notice = self.compute_notice(db, actor, &inv_row, now_ms)?;
        let result = SetInvitationResult {
            invitation: inv,
            should_notify_now: notice.should_notify,
            notice_reason: notice.reason,
            replayed: false,
        };
        dedup_put(
            &tx,
            actor,
            "SetInvitation",
            &req.request_id,
            &params,
            &result,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }

    pub fn record_invitation_prompt(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        proposal_id: &str,
    ) -> CoordResult<DirectorInvitation> {
        let now_ms = now_millis(now)?;
        self.require_human(actor, "read")?;
        let tx = self.begin_tx(db)?;
        let proposal = store::proposal(&tx, proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if proposal.prop.user_id != actor.user_id
            || !self.facts.can_read_scope(actor, &proposal.prop.scope_ref)
        {
            return Err(hidden());
        }
        let row = store::invitation(&tx, proposal_id, &actor.user_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let mut updated = row.clone();
        updated.updated_ms = now_ms;
        updated.updated_seq = store::bump_seq(&tx).map_err(db_err)?;
        store::invitation_upsert(&tx, &updated, now, proposal.prop.revision).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(updated.inv)
    }

    pub fn read_coordination(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &ReadCoordination,
    ) -> CoordResult<ReadCoordinationResult> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "read")?;
        check_id(&req.scope_ref, "scopeRef")?;
        if !self.facts.can_read_scope(actor, &req.scope_ref) {
            return Err(hidden());
        }
        if let Some(t) = req.target_ref.as_deref() {
            check_id(t, "targetRef")?;
        }
        const VIEWS: [&str; 7] = [
            "participants",
            "config",
            "memory",
            "impact",
            "director",
            "proposals",
            "invitations",
        ];
        if !VIEWS.contains(&req.view.as_str()) {
            return Err(invalid(format!("未知 ReadCoordination view {}", req.view)));
        }

        init(db).map_err(db_err)?;
        let cursor = match req.page_ref.as_deref() {
            Some(token) => {
                let c = store::cursor_get(db, token)
                    .map_err(db_err)?
                    .ok_or_else(|| stale("分页游标不存在或已被替换，请从头重读。"))?;
                if c.view != req.view
                    || c.scope_ref != req.scope_ref
                    || c.target_ref != req.target_ref
                {
                    return Err(stale("分页游标与当前视图条件不匹配，请从头重读。"));
                }
                if now_ms >= c.expires_ms {
                    return Err(stale("分页游标已过期，请从头重读。"));
                }
                Some(c)
            }
            None => None,
        };

        let snapshot_seq = store::current_seq(db).map_err(db_err)?;
        let watermark = cursor.as_ref().map_or(snapshot_seq, |c| c.watermark_seq);
        let last_pos = cursor.as_ref().map(|c| (c.last_ms, c.last_key.clone()));
        let mut out = ReadCoordinationResult {
            view: req.view.clone(),
            scope_ref: req.scope_ref.clone(),
            as_of: now.to_string(),
            snapshot_seq,
            users: vec![],
            teams: vec![],
            participations: vec![],
            bots: vec![],
            configs: vec![],
            memories: vec![],
            directors: vec![],
            proposals: vec![],
            steps: vec![],
            invitations: vec![],
            impact: None,
            notices: vec![],
            sources: vec![],
            gaps: vec![],
            allowed: vec!["ReadCoordination".to_string()],
            next_page_ref: None,
        };
        let mut next_key_pos: Option<(i64, String)> = None;
        let mut source_set = BTreeSet::new();

        match req.view.as_str() {
            "participants" => {
                let all = store::participations_all(db).map_err(db_err)?;
                let mut candidates = Vec::new();
                let mut all_teams = store::teams_all(db).map_err(db_err)?;
                all_teams.sort_by(|a, b| a.team.id.cmp(&b.team.id));
                for row in all {
                    if !row.part.present || row.updated_seq > watermark {
                        continue;
                    }
                    if row.part.container_kind == "Team" {
                        let team = store::team(db, &row.part.container_id).map_err(db_err)?;
                        if team.is_none() {
                            out.gaps.push("container-deleted".to_string());
                            continue;
                        }
                    } else {
                        match self
                            .facts
                            .container_fact(&row.part.container_kind, &row.part.container_id)
                        {
                            Some(f) if !f.deleted => {}
                            _ => {
                                out.gaps.push("container-deleted".to_string());
                                continue;
                            }
                        }
                    }
                    if !self.facts.in_scope(
                        &row.part.container_kind,
                        &row.part.container_id,
                        &req.scope_ref,
                    ) && row.part.container_id != req.scope_ref
                    {
                        continue;
                    }
                    if let Some(t) = req.target_ref.as_deref() {
                        if t != row.part.container_id
                            && t != row.part.subject_id
                            && t != part_key_ref(
                                &row.part.subject_kind,
                                &row.part.subject_id,
                                &row.part.container_kind,
                                &row.part.container_id,
                            )
                        {
                            continue;
                        }
                    }
                    if !self.facts.can_manage_participation(
                        actor,
                        &row.part.subject_kind,
                        &row.part.subject_id,
                        &row.part.container_kind,
                        &row.part.container_id,
                    ) && !self.facts.object_visible(
                        actor,
                        &row.part.subject_kind,
                        &row.part.subject_id,
                    ) {
                        continue;
                    }
                    match row.part.subject_kind.as_str() {
                        "Bot" => match store::bot(db, &row.part.subject_id).map_err(db_err)? {
                            Some(b) if b.bot.state != BOT_DELETED => {}
                            _ => continue,
                        },
                        "User" => {
                            if self.facts.verified_user(&row.part.subject_id).is_none() {
                                continue;
                            }
                        }
                        _ => continue,
                    }
                    let key = format!(
                        "{}|{}|{}|{}",
                        row.part.subject_kind,
                        row.part.subject_id,
                        row.part.container_kind,
                        row.part.container_id
                    );
                    candidates.push((row.updated_ms, key, row.part));
                }
                out.gaps.sort();
                out.gaps.dedup();
                let (parts, next_pos) =
                    paginate_items(candidates, last_pos.as_ref(), self.page_size);
                next_key_pos = next_pos;
                let mut user_ids = BTreeSet::new();
                let mut team_ids = BTreeSet::new();
                let mut bot_ids = BTreeSet::new();
                for p in &parts {
                    match p.subject_kind.as_str() {
                        "User" => {
                            user_ids.insert(p.subject_id.clone());
                        }
                        "Bot" => {
                            bot_ids.insert(p.subject_id.clone());
                        }
                        _ => {}
                    }
                    if p.container_kind == "Team" {
                        team_ids.insert(p.container_id.clone());
                    }
                }
                out.users = user_ids
                    .into_iter()
                    .filter_map(|id| self.facts.verified_user(&id))
                    .collect();
                out.teams = all_teams
                    .into_iter()
                    .filter(|t| team_ids.contains(&t.team.id))
                    .map(|t| t.team)
                    .collect();
                for bid in bot_ids {
                    if let Some(b) = store::bot(db, &bid).map_err(db_err)? {
                        if b.bot.state != BOT_DELETED {
                            out.bots.push(b.bot);
                        }
                    }
                }
                out.participations = parts;
            }
            "config" => {
                if let Some(t) = req.target_ref.as_deref() {
                    let exists_visible = store::bot(db, t)
                        .map_err(db_err)?
                        .is_some_and(|b| self.facts.can_read_bot_config(actor, &b.bot.id));
                    if !exists_visible {
                        return Err(hidden());
                    }
                }
                let mut bots = store::bots_all(db).map_err(db_err)?;
                bots.retain(|b| {
                    b.updated_seq <= watermark
                        && self.facts.can_read_bot_config(actor, &b.bot.id)
                        && if let Some(t) = req.target_ref.as_deref() {
                            b.bot.id == t
                        } else {
                            true
                        }
                });
                let candidates: Vec<(i64, String, BotRowWrap)> = bots
                    .into_iter()
                    .map(|b| {
                        let id = b.bot.id.clone();
                        (b.updated_ms, id, BotRowWrap(b))
                    })
                    .collect();
                let (page_bots, next_pos) =
                    paginate_items(candidates, last_pos.as_ref(), self.page_size);
                next_key_pos = next_pos;
                for wrapped in page_bots {
                    let b = wrapped.0.bot;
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
                    if req.target_ref.as_deref() == Some(b.id.as_str()) {
                        out.configs
                            .extend(store::config_history(db, &b.id).map_err(db_err)?);
                    } else if let Some(c) =
                        store::config(db, &b.id, b.config_version).map_err(db_err)?
                    {
                        out.configs.push(c);
                    }
                    out.bots.push(b);
                }
                out.gaps.sort();
                out.gaps.dedup();
            }
            "memory" => {
                let all = store::memories_all(db).map_err(db_err)?;
                let mut candidates = Vec::new();
                let mut expired_seen = false;
                for row in &all {
                    if row.updated_seq > watermark {
                        continue;
                    }
                    if row.mem.scope_ref != req.scope_ref
                        && !self
                            .facts
                            .scope_contains(&req.scope_ref, &row.mem.scope_ref)
                    {
                        continue;
                    }
                    if let Some(t) = req.target_ref.as_deref() {
                        if t != row.mem.bot_id && t != row.mem.id {
                            continue;
                        }
                    }
                    if row.deleted || row.source_revoked {
                        continue;
                    }
                    if now_ms >= row.expires_ms {
                        expired_seen = true;
                        continue;
                    }
                    let bot = store::bot(db, &row.mem.bot_id).map_err(db_err)?;
                    if bot.map_or(true, |b| b.bot.state == BOT_DELETED) {
                        continue;
                    }
                    if !self.memory_readable(db, actor, row, &req.scope_ref, now_ms) {
                        continue;
                    }
                    candidates.push((row.updated_ms, row.mem.id.clone(), row.mem.clone()));
                }
                if expired_seen {
                    out.gaps.push("expired-memory-hidden".to_string());
                }
                let (mems, next_pos) =
                    paginate_items(candidates, last_pos.as_ref(), self.page_size);
                next_key_pos = next_pos;
                for m in &mems {
                    source_set.insert(m.source_ref.clone());
                }
                out.memories = mems;
            }
            "impact" => {
                let target = req
                    .target_ref
                    .as_deref()
                    .ok_or_else(|| target_missing("impact 视图需要 targetRef 指定 Bot 或容器。"))?;
                if store::bot(db, target).map_err(db_err)?.is_some() {
                    let view = self.preview_bot_impact(db, actor, now, target)?;
                    if view.bot_revision < 0 || view.bot_id.is_empty() {
                        return Err(invalid("影响预览异常。"));
                    }
                    out.impact = Some(ImpactView::Bot(view));
                } else if let Some((ck, cid)) = target.split_once(':') {
                    let view = self.preview_container_cleanup(db, actor, now, ck, cid)?;
                    out.impact = Some(ImpactView::Container(view));
                } else {
                    return Err(hidden());
                }
            }
            "director" => {
                let all = store::directors_all(db).map_err(db_err)?;
                let mut candidates = Vec::new();
                for row in all {
                    if row.updated_seq > watermark || row.dir.scope_ref != req.scope_ref {
                        continue;
                    }
                    if let Some(t) = req.target_ref.as_deref() {
                        if t != row.dir.user_id && row.dir.bot_id.as_deref() != Some(t) {
                            continue;
                        }
                    }
                    let key = format!("{}@{}", row.dir.user_id, row.dir.scope_ref);
                    candidates.push((row.updated_ms, key, row));
                }
                let (dirs, next_pos) =
                    paginate_items(candidates, last_pos.as_ref(), self.page_size);
                next_key_pos = next_pos;
                out.directors = dirs.into_iter().map(|d| d.dir).collect();
            }
            "proposals" => {
                let all = store::proposals_all(db).map_err(db_err)?;
                let mut candidates = Vec::new();
                for row in all {
                    if row.updated_seq > watermark || row.prop.scope_ref != req.scope_ref {
                        continue;
                    }
                    if !self.proposal_readable(actor, &row.prop) {
                        continue;
                    }
                    if let Some(t) = req.target_ref.as_deref() {
                        if t != row.prop.id
                            && row.prop.chat_id.as_deref() != Some(t)
                            && row.prop.task_id.as_deref() != Some(t)
                        {
                            continue;
                        }
                    }
                    candidates.push((row.updated_ms, row.prop.id.clone(), row));
                }
                let (page_rows, next_pos) =
                    paginate_items(candidates, last_pos.as_ref(), self.page_size);
                next_key_pos = next_pos;
                let mut trimmed_any = false;
                let mut trimmed_inputs = false;
                for mut row in page_rows {
                    let before = row.prop.evidence_refs.len();
                    row.prop
                        .evidence_refs
                        .retain(|e| self.facts.evidence_readable(actor, e));
                    if row.prop.evidence_refs.len() != before {
                        trimmed_any = true;
                    }
                    for e in &row.prop.evidence_refs {
                        source_set.insert(e.clone());
                    }
                    let steps = store::steps_for_proposal(db, &row.prop.id).map_err(db_err)?;
                    for mut srow in steps {
                        let before_in = srow.step.input_refs.len();
                        srow.step.input_refs.retain(|ir| {
                            self.facts.input_ref_version(actor, ir).is_some_and(|f| {
                                f.readable && !f.revoked && !f.version.trim().is_empty()
                            })
                        });
                        if srow.step.input_refs.len() != before_in {
                            trimmed_inputs = true;
                        }
                        out.steps.push(srow.step);
                    }
                    out.proposals.push(row.prop);
                }
                if trimmed_any {
                    out.gaps.push("evidence-trimmed".to_string());
                }
                if trimmed_inputs {
                    out.gaps.push("input-refs-trimmed".to_string());
                }
            }
            "invitations" => {
                let all_inv = store::invitations_all(db).map_err(db_err)?;
                let mut candidates = Vec::new();
                for row in all_inv {
                    if row.updated_seq > watermark || row.inv.user_id != actor.user_id {
                        continue;
                    }
                    let Some(prop) = store::proposal(db, &row.inv.proposal_id).map_err(db_err)?
                    else {
                        continue;
                    };
                    if prop.prop.scope_ref != req.scope_ref
                        || !self.proposal_readable(actor, &prop.prop)
                    {
                        continue;
                    }
                    if let Some(t) = req.target_ref.as_deref() {
                        if t != row.inv.proposal_id {
                            continue;
                        }
                    }
                    candidates.push((row.updated_ms, row.inv.proposal_id.clone(), row));
                }
                let (invs, next_pos) =
                    paginate_items(candidates, last_pos.as_ref(), self.page_size);
                next_key_pos = next_pos;
                for row in &invs {
                    out.notices
                        .push(self.compute_notice(db, actor, row, now_ms)?);
                    out.invitations.push(row.inv.clone());
                }
            }
            _ => unreachable!(),
        }

        out.sources = source_set.into_iter().collect();
        if let Some((last_ms, last_key)) = next_key_pos {
            let tx = self.begin_tx(db)?;
            store::cursor_prune_expired(&tx, now_ms).map_err(db_err)?;
            let token = store::cursor_insert(
                &tx,
                &store::CursorRow {
                    view: req.view.clone(),
                    scope_ref: req.scope_ref.clone(),
                    target_ref: req.target_ref.clone(),
                    watermark_seq: watermark,
                    last_ms,
                    last_key,
                    expires_ms: now_ms + self.page_ttl_ms,
                },
            )
            .map_err(db_err)?;
            tx.commit().map_err(db_err)?;
            out.next_page_ref = Some(token);
        }
        out.allowed = self.compute_allowed(db, actor, req, &out.bots)?;
        Ok(out)
    }

    fn compute_allowed(
        &self,
        db: &Connection,
        actor: &ActorContext,
        req: &ReadCoordination,
        visible_bots: &[Bot],
    ) -> CoordResult<Vec<String>> {
        let mut allowed = vec!["ReadCoordination".to_string()];
        if !actor.has("write") {
            return Ok(allowed);
        }
        let write_scope = self.facts.can_write_scope(actor, &req.scope_ref);
        let human =
            actor.actor_kind == "user" && self.facts.verified_user(&actor.user_id).is_some();
        let push = |list: &mut Vec<String>, item: &str| {
            if !list.iter().any(|x| x == item) {
                list.push(item.to_string());
            }
        };
        match req.view.as_str() {
            "config" => {
                if self.facts.can_create_bot(actor) {
                    push(&mut allowed, "SaveBot");
                }
                let any_manageable = if let Some(t) = req.target_ref.as_deref() {
                    store::bot(db, t)
                        .map_err(db_err)?
                        .is_some_and(|b| self.facts.can_manage_bot(actor, &b.bot.owner_id))
                } else {
                    visible_bots
                        .iter()
                        .any(|b| self.facts.can_manage_bot(actor, &b.owner_id))
                };
                if any_manageable {
                    push(&mut allowed, "ChangeBotState");
                }
            }
            "participants" => {
                push(&mut allowed, "SaveTeam");
                if write_scope {
                    push(&mut allowed, "SetParticipation");
                }
            }
            "memory" => {
                let can_write_any = if let Some(t) = req.target_ref.as_deref() {
                    store::bot(db, t).map_err(db_err)?.is_some_and(|b| {
                        self.facts
                            .can_write_memory(actor, &b.bot.id, &b.bot.owner_id)
                    })
                } else {
                    store::bots_all(db).map_err(db_err)?.into_iter().any(|b| {
                        b.bot.state != BOT_DELETED
                            && self
                                .facts
                                .can_write_memory(actor, &b.bot.id, &b.bot.owner_id)
                    })
                };
                if can_write_any {
                    push(&mut allowed, "ChangeBotMemory");
                }
            }
            "director" => {
                if human && write_scope {
                    push(&mut allowed, "SetDirector");
                }
            }
            "proposals" => {
                if write_scope {
                    push(&mut allowed, "ProposeCoordination");
                }
                if human {
                    push(&mut allowed, "SelectCoordination");
                    push(&mut allowed, "SetInvitation");
                }
            }
            "impact" => {
                if let Some(t) = req.target_ref.as_deref() {
                    if store::bot(db, t)
                        .map_err(db_err)?
                        .is_some_and(|b| self.facts.can_manage_bot(actor, &b.bot.owner_id))
                    {
                        push(&mut allowed, "ChangeBotState");
                    }
                }
            }
            "invitations" => {
                if human {
                    push(&mut allowed, "SetInvitation");
                }
            }
            _ => {}
        }
        Ok(allowed)
    }
}

struct BotRowWrap(store::BotRow);

fn tool_return_matches_req(tr: &ToolReturn, req: &ReturnToolResult) -> bool {
    tr.run_id == req.run_id
        && tr.call_id == req.call_id
        && tr.review_run_id == req.review_run_id
        && tr.delivery_id == req.delivery_id
        && tr.version == req.version
}

fn check_plan_actor(
    actor: &ActorContext,
    expected_principal: &str,
    permission: &str,
) -> CoordResult<()> {
    if !actor.verified || principal_key(actor) != expected_principal || !actor.has(permission) {
        return Err(not_permitted(
            "当前主体或有效权限与三段式预检冻结主体不一致。",
        ));
    }
    Ok(())
}

impl LinkStepRunPlan {
    /// Execute the #70 bridge on this owned plan (no `Connection` reference).
    /// Uses only frozen fields validated during precheck; already-linked plans
    /// short-circuit without touching the bridge.
    pub fn apply_bridge(&self, exec: &mut dyn ExecutionCoordinationPort) -> CoordResult<()> {
        if self.already_linked {
            return Ok(());
        }
        if let Some(parent) = self.parent_run_id.as_deref() {
            exec.link_run_origin(&self.child_run_id, parent)?;
        }
        Ok(())
    }
}

impl ReturnOriginReady {
    pub fn run_bridge(
        &self,
        actor: &ActorContext,
        now: &str,
        exec: &mut dyn ExecutionCoordinationPort,
    ) -> CoordResult<ToolReturn> {
        check_plan_actor(actor, &self.principal_key, "read")?;
        let tool_return = exec.return_tool_result(actor, now, &self.req)?;
        if !tool_return_matches_req(&tool_return, &self.req) {
            return Err(clarify(
                "交还端口返回的五元组与预检冻结请求不一致，不登记本地关联。",
            ));
        }
        Ok(tool_return)
    }
}

impl ReconcileReturnQueryPlan {
    pub fn run_bridge(
        &self,
        actor: &ActorContext,
        now: &str,
        exec: &mut dyn ExecutionCoordinationPort,
    ) -> CoordResult<ReturnReconcileOutcome> {
        check_plan_actor(actor, &self.principal_key, "read")?;
        let outcome = exec.reconcile_tool_return(actor, now, &self.req)?;
        if outcome.tool_return.id != self.req.return_id
            || outcome.tool_return.run_id != self.run_id
            || outcome.tool_return.call_id != self.call_id
        {
            return Err(clarify("核对端口返回的交还目标与计划冻结目标不符。"));
        }
        Ok(outcome)
    }
}

fn merge_mirror_tool_return(db: &Connection, view: &mut StepReturnView) -> CoordResult<()> {
    if let Some(mirror) = store::return_by_id(db, &view.tool_return.id).map_err(db_err)? {
        if mirror.revision >= view.tool_return.revision
            && mirror.run_id == view.tool_return.run_id
            && mirror.call_id == view.tool_return.call_id
            && mirror.review_run_id == view.tool_return.review_run_id
            && mirror.delivery_id == view.tool_return.delivery_id
            && mirror.version == view.tool_return.version
        {
            view.tool_return.state = mirror.state;
            view.tool_return.revision = mirror.revision;
        }
    }
    Ok(())
}

fn merge_mirror_reconcile(db: &Connection, view: &mut ReconcileReturnView) -> CoordResult<()> {
    let mut sv = StepReturnView {
        proposal_id: String::new(),
        step_id: String::new(),
        tool_return: view.tool_return.clone(),
        replayed: true,
    };
    merge_mirror_tool_return(db, &mut sv)?;
    view.tool_return = sv.tool_return;
    Ok(())
}

impl<'f> CoordinationDomain<'f> {
    pub fn link_step_run_precheck(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        proposal_id: &str,
        step_id: &str,
        child_run_id: &str,
        exec: &dyn ExecutionCoordinationPort,
    ) -> CoordResult<LinkStepRunPlan> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "write")?;
        init(db).map_err(db_err)?;
        check_id(proposal_id, "proposalId")?;
        check_id(step_id, "stepId")?;
        check_id(child_run_id, "childRunId")?;
        let prop_row = store::proposal(db, proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if !self.proposal_readable(actor, &prop_row.prop) {
            return Err(hidden());
        }
        let step_row = store::step(db, step_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if step_row.step.proposal_id != proposal_id {
            return Err(clarify("步骤不属于该提议，拒绝跨提议关联 Run。"));
        }

        if let Some(existing) = store::step_run(db, child_run_id).map_err(db_err)? {
            if existing.proposal_id == proposal_id && existing.step_id == step_id {
                return Ok(LinkStepRunPlan {
                    proposal_id: proposal_id.to_string(),
                    step_id: step_id.to_string(),
                    child_run_id: child_run_id.to_string(),
                    parent_run_id: existing.parent_run_id,
                    already_linked: true,
                    principal_key: principal_key(actor),
                });
            }
            return Err(conflict(
                "该 childRunId 已关联其他提议或步骤，不能重复认领。",
            ));
        }

        if prop_row.prop.state != PROP_SELECTED {
            return Err(clarify("只有 selected 状态的提议步骤才能进入原尝试关联。"));
        }
        if now_ms >= prop_row.expires_ms || now_ms >= step_row.expires_ms {
            return Err(stale("提议或步骤已到期，禁止登记关联。"));
        }
        self.steps_ready_for_select(actor, &prop_row.prop, &[step_row.clone()], now_ms)?;

        for dep_step_id in &step_row.step.after {
            match self.facts.step_delivery(dep_step_id) {
                Some(d) if d.verified && !d.version.trim().is_empty() => {}
                _ => {
                    return Err(clarify(
                        "前置步骤尚无已核实交付版本（受理回执不等于产物），等待或重新预览。",
                    ));
                }
            }
        }

        let parent_run_id = match prop_row.prop.origin_kind.as_str() {
            "tool" => Some(
                self.facts
                    .origin_run_id(&prop_row.prop.origin_ref)
                    .ok_or_else(|| clarify("tool 提议缺可信发起 Run。"))?,
            ),
            "director" => {
                if self.role_snapshot_stale(db, &prop_row.prop, now_ms) {
                    return Err(stale("Director 角色或配置快照已失效，不能继续关联新 Run。"));
                }
                Some(
                    self.facts
                        .origin_run_id(&prop_row.prop.origin_ref)
                        .ok_or_else(|| clarify("director 提议缺可信 C0 发起 Run。"))?,
                )
            }
            "flow" | "local" => None,
            _ => return Err(invalid("未知 originKind。")),
        };

        if exec.run(child_run_id).is_none() {
            return Err(clarify(
                "子尝试 Run 尚未由 #70 登记，协调域不直接创建执行尝试。",
            ));
        }
        if let Some(parent) = parent_run_id.as_deref() {
            if parent == child_run_id {
                return Err(clarify("发起 Run 不能指向子尝试自身。"));
            }
            let mut visited = HashSet::new();
            let mut cursor = Some(parent.to_string());
            let mut hops = 0usize;
            while let Some(cur_id) = cursor {
                if cur_id == child_run_id {
                    return Err(clarify("直接发起关系将形成环，拒绝绑定。"));
                }
                if !visited.insert(cur_id.clone()) || hops >= 256 {
                    return Err(clarify("既有发起链存在环或超出可核实深度。"));
                }
                hops += 1;
                let run = exec
                    .run(&cur_id)
                    .ok_or_else(|| clarify("发起链上的父 Run 不存在、无权读取或不可核实。"))?;
                cursor = run.parent_run_id;
            }
        }

        Ok(LinkStepRunPlan {
            proposal_id: proposal_id.to_string(),
            step_id: step_id.to_string(),
            child_run_id: child_run_id.to_string(),
            parent_run_id,
            already_linked: false,
            principal_key: principal_key(actor),
        })
    }

    pub fn link_step_run_commit(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        plan: &LinkStepRunPlan,
    ) -> CoordResult<StepRunLinkView> {
        now_millis(now)?;
        self.require_actor(actor, "write")?;
        if principal_key(actor) != plan.principal_key {
            return Err(not_permitted("提交主体与关联预检冻结主体不一致。"));
        }
        let tx = self.begin_tx(db)?;
        let step = store::step(&tx, &plan.step_id)
            .map_err(db_err)?
            .ok_or_else(|| clarify("commit 步骤不存在，拒绝写入步骤-Run 关联。"))?;
        if step.step.proposal_id != plan.proposal_id
            || store::proposal(&tx, &plan.proposal_id)
                .map_err(db_err)?
                .is_none()
        {
            return Err(clarify(
                "步骤与计划 proposal_id 不匹配或提议不存在，整笔回滚。",
            ));
        }
        if let Some(existing) = store::step_run(&tx, &plan.child_run_id).map_err(db_err)? {
            if existing.proposal_id != plan.proposal_id
                || existing.step_id != plan.step_id
                || existing.parent_run_id != plan.parent_run_id
            {
                return Err(conflict("并发写入了不同的步骤-Run 关联，整笔回滚。"));
            }
            tx.commit().map_err(db_err)?;
            return Ok(StepRunLinkView {
                proposal_id: existing.proposal_id,
                step_id: existing.step_id,
                child_run_id: existing.child_run_id,
                parent_run_id: existing.parent_run_id,
                replayed: true,
            });
        }
        store::step_run_insert(
            &tx,
            &store::StepRunRow {
                child_run_id: plan.child_run_id.clone(),
                proposal_id: plan.proposal_id.clone(),
                step_id: plan.step_id.clone(),
                parent_run_id: plan.parent_run_id.clone(),
            },
            now,
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(StepRunLinkView {
            proposal_id: plan.proposal_id.clone(),
            step_id: plan.step_id.clone(),
            child_run_id: plan.child_run_id.clone(),
            parent_run_id: plan.parent_run_id.clone(),
            replayed: plan.already_linked,
        })
    }

    pub fn link_step_run(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        proposal_id: &str,
        step_id: &str,
        child_run_id: &str,
        exec: &mut dyn ExecutionCoordinationPort,
    ) -> CoordResult<StepRunLinkView> {
        let plan =
            self.link_step_run_precheck(db, actor, now, proposal_id, step_id, child_run_id, exec)?;
        plan.apply_bridge(exec)?;
        self.link_step_run_commit(db, actor, now, &plan)
    }

    pub fn return_to_origin_precheck(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        step_id: &str,
        req: &ReturnToolResult,
    ) -> CoordResult<ReturnOriginPlan> {
        let _ = now_millis(now)?;
        self.require_actor(actor, "read")?;
        init(db).map_err(db_err)?;
        check_id(step_id, "stepId")?;
        for (label, v) in [
            ("requestId", &req.request_id),
            ("runId", &req.run_id),
            ("callId", &req.call_id),
            ("reviewRunId", &req.review_run_id),
            ("deliveryId", &req.delivery_id),
            ("version", &req.version),
        ] {
            check_id(v, label)?;
        }
        check_nonnegative(req.expected_revision, "expectedRevision")?;

        let step_row = store::step(db, step_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let prop = store::proposal(db, &step_row.step.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if prop.prop.user_id != actor.user_id
            || !self.facts.can_read_scope(actor, &prop.prop.scope_ref)
        {
            return Err(hidden());
        }

        let action_name = "CoordinationStepReturn";
        let params = fingerprint(&(step_id, req))?;
        if let Some(saved) = store::request(db, &req.request_id).map_err(db_err)? {
            if saved.action != action_name
                || saved.principal_key != principal_key(actor)
                || saved.params != params
            {
                return Err(conflict("同一 requestId 已绑定其他交还参数或主体。"));
            }
            let mut view: StepReturnView =
                serde_json::from_str(&saved.result_json).map_err(db_err)?;
            view.replayed = true;
            merge_mirror_tool_return(db, &mut view)?;
            return Ok(ReturnOriginPlan::Replay(view));
        }

        // F2: 原通道交还仅允许 tool/director 提议，且必须存在可核实原 Run、
        // 步骤已通过 link_step_run 绑定到 req.reviewRunId。
        if !matches!(prop.prop.origin_kind.as_str(), "tool" | "director") {
            return Err(clarify(
                "local/flow 提议无原工具等待通道，不走 ReturnToolResult 原通道交还。",
            ));
        }
        if self.facts.origin_run_id(&prop.prop.origin_ref).as_deref() != Some(req.run_id.as_str()) {
            return Err(clarify(
                "交还 runId 与该提议链可核实原等待 Run 不符（或 origin Run 映射缺失），未调用桥接。",
            ));
        }
        let linked = store::step_run(db, &req.review_run_id).map_err(db_err)?;
        match linked {
            Some(l) if l.step_id == step_row.step.id && l.proposal_id == prop.prop.id => {}
            _ => {
                return Err(clarify(
                    "reviewRunId 未经 link_step_run 绑定到该步骤，禁止交还错误复核 Run。",
                ));
            }
        }
        if !self
            .facts
            .return_scope_allows(&step_row.step.return_scope_ref, req)
        {
            return Err(clarify(
                "交还对象、原调用、渠道或版本超出步骤 returnScopeRef 范围，未发起交还。",
            ));
        }
        if self.facts.delivery_version(&req.delivery_id).as_deref() != Some(req.version.as_str()) {
            return Err(clarify("交还 version 与交付记录版本不一致。"));
        }
        if store::return_by_step(db, step_id)
            .map_err(db_err)?
            .is_some()
            || store::return_by_call(db, &req.run_id, &req.call_id)
                .map_err(db_err)?
                .is_some()
        {
            return Err(conflict("该原工具调用或步骤已有交还记录，拒绝重复交还。"));
        }

        Ok(ReturnOriginPlan::Ready(ReturnOriginReady {
            step_id: step_id.to_string(),
            proposal_id: prop.prop.id,
            params,
            req: req.clone(),
            principal_key: principal_key(actor),
        }))
    }

    pub fn return_to_origin_commit(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        ready: &ReturnOriginReady,
        tool_return: &ToolReturn,
    ) -> CoordResult<StepReturnView> {
        now_millis(now)?;
        check_plan_actor(actor, &ready.principal_key, "read")?;
        if !tool_return_matches_req(tool_return, &ready.req) {
            return Err(clarify(
                "交还结果五元组与预检冻结请求不一致，拒绝写入本地台账。",
            ));
        }
        if fingerprint(&(ready.step_id.as_str(), &ready.req))? != ready.params {
            return Err(conflict("交还计划内部参数指纹与预检不一致。"));
        }
        let action_name = "CoordinationStepReturn";
        let tx = self.begin_tx(db)?;
        if let Some(saved) = store::request(&tx, &ready.req.request_id).map_err(db_err)? {
            if saved.action != action_name
                || saved.principal_key != ready.principal_key
                || saved.params != ready.params
            {
                return Err(conflict("并发写入了不同的交还去重记录，整笔回滚。"));
            }
            let mut view: StepReturnView =
                serde_json::from_str(&saved.result_json).map_err(db_err)?;
            view.replayed = true;
            merge_mirror_tool_return(&tx, &mut view)?;
            tx.commit().map_err(db_err)?;
            return Ok(view);
        }
        if let Some(existing) =
            store::return_by_call(&tx, &ready.req.run_id, &ready.req.call_id).map_err(db_err)?
        {
            if existing.step_id != ready.step_id || existing.return_id != tool_return.id {
                return Err(conflict("本地交还位置已被其他记录占用，整笔回滚。"));
            }
            if tool_return.revision >= existing.revision {
                store::return_update_state(
                    &tx,
                    &tool_return.id,
                    &tool_return.state,
                    tool_return.revision,
                )
                .map_err(db_err)?;
            }
        } else {
            store::return_insert(
                &tx,
                &store::ReturnRow {
                    step_id: ready.step_id.clone(),
                    return_id: tool_return.id.clone(),
                    proposal_id: ready.proposal_id.clone(),
                    run_id: ready.req.run_id.clone(),
                    call_id: ready.req.call_id.clone(),
                    review_run_id: ready.req.review_run_id.clone(),
                    delivery_id: ready.req.delivery_id.clone(),
                    version: ready.req.version.clone(),
                    state: tool_return.state.clone(),
                    revision: tool_return.revision,
                },
            )
            .map_err(db_err)?;
        }
        let result = StepReturnView {
            proposal_id: ready.proposal_id.clone(),
            step_id: ready.step_id.clone(),
            tool_return: tool_return.clone(),
            replayed: false,
        };
        dedup_put(
            &tx,
            actor,
            action_name,
            &ready.req.request_id,
            &ready.params,
            &result,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }

    pub fn return_to_origin(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        step_id: &str,
        req: &ReturnToolResult,
        exec: &mut dyn ExecutionCoordinationPort,
    ) -> CoordResult<StepReturnView> {
        let plan = self.return_to_origin_precheck(db, actor, now, step_id, req)?;
        let ready = match plan {
            ReturnOriginPlan::Replay(view) => return Ok(view),
            ReturnOriginPlan::Ready(r) => r,
        };
        let tr = ready.run_bridge(actor, now, exec)?;
        self.return_to_origin_commit(db, actor, now, &ready, &tr)
    }

    pub fn reconcile_tool_return_precheck(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &ReconcileToolReturn,
    ) -> CoordResult<ReconcileReturnPlan> {
        let _ = now_millis(now)?;
        self.require_actor(actor, "read")?;
        init(db).map_err(db_err)?;
        check_id(&req.return_id, "returnId")?;
        check_id(&req.request_id, "requestId")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;

        let rec = store::return_by_id(db, &req.return_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let prop = store::proposal(db, &rec.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if prop.prop.user_id != actor.user_id
            || !self.facts.can_read_scope(actor, &prop.prop.scope_ref)
        {
            return Err(hidden());
        }

        let action_name = "CoordinationReconcileReturn";
        let params = fingerprint(req)?;
        if let Some(saved) = store::request(db, &req.request_id).map_err(db_err)? {
            if saved.action != action_name
                || saved.principal_key != principal_key(actor)
                || saved.params != params
            {
                return Err(conflict("同一核对 requestId 已绑定其他参数或主体。"));
            }
            let mut view: ReconcileReturnView =
                serde_json::from_str(&saved.result_json).map_err(db_err)?;
            view.replayed = true;
            view.queried = false;
            merge_mirror_reconcile(db, &mut view)?;
            return Ok(ReconcileReturnPlan::Replay(view));
        }

        Ok(ReconcileReturnPlan::Query(ReconcileReturnQueryPlan {
            run_id: rec.run_id,
            call_id: rec.call_id,
            params,
            req: req.clone(),
            principal_key: principal_key(actor),
        }))
    }

    pub fn reconcile_tool_return_commit(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        plan: &ReconcileReturnQueryPlan,
        outcome: &ReturnReconcileOutcome,
    ) -> CoordResult<ReconcileReturnView> {
        now_millis(now)?;
        check_plan_actor(actor, &plan.principal_key, "read")?;
        let tr = &outcome.tool_return;
        if tr.id != plan.req.return_id || tr.run_id != plan.run_id || tr.call_id != plan.call_id {
            return Err(clarify(
                "核对结果目标与预检冻结 returnId/runId/callId 不一致，拒绝写入。",
            ));
        }
        if fingerprint(&plan.req)? != plan.params {
            return Err(conflict("核对计划内部参数指纹与预检不一致。"));
        }
        let action_name = "CoordinationReconcileReturn";
        let tx = self.begin_tx(db)?;
        if let Some(saved) = store::request(&tx, &plan.req.request_id).map_err(db_err)? {
            if saved.action != action_name
                || saved.principal_key != plan.principal_key
                || saved.params != plan.params
            {
                return Err(conflict("并发写入了不同的核对去重记录，整笔回滚。"));
            }
            let mut view: ReconcileReturnView =
                serde_json::from_str(&saved.result_json).map_err(db_err)?;
            view.replayed = true;
            view.queried = false;
            merge_mirror_reconcile(&tx, &mut view)?;
            tx.commit().map_err(db_err)?;
            return Ok(view);
        }
        if let Some(local) = store::return_by_id(&tx, &tr.id).map_err(db_err)? {
            if tr.revision >= local.revision {
                store::return_update_state(&tx, &tr.id, &tr.state, tr.revision).map_err(db_err)?;
            }
        }
        let view = ReconcileReturnView {
            tool_return: tr.clone(),
            queried: outcome.queried,
            replayed: false,
        };
        dedup_put(
            &tx,
            actor,
            action_name,
            &plan.req.request_id,
            &plan.params,
            &view,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(view)
    }

    pub fn reconcile_tool_return(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &ReconcileToolReturn,
        exec: &mut dyn ExecutionCoordinationPort,
    ) -> CoordResult<ReconcileReturnView> {
        let plan = self.reconcile_tool_return_precheck(db, actor, now, req)?;
        let query = match plan {
            ReconcileReturnPlan::Replay(view) => return Ok(view),
            ReconcileReturnPlan::Query(q) => q,
        };
        let outcome = query.run_bridge(actor, now, exec)?;
        self.reconcile_tool_return_commit(db, actor, now, &query, &outcome)
    }

    fn followup_precheck(
        &self,
        db: &Connection,
        actor: &ActorContext,
        _now_ms: i64,
        source_step_id: &str,
        delivery_id: &str,
        version: &str,
        trigger_kind: &str,
        trigger_ref: &str,
        exec: &dyn ExecutionCoordinationPort,
    ) -> CoordResult<FollowupAssessment> {
        let base = |allowed: bool, reason: &str| FollowupAssessment {
            allowed,
            already_started: false,
            unknown_blocked: false,
            takeover_allowed: false,
            needs_new_run: false,
            parent_run_id: None,
            reason: reason.to_string(),
        };
        if trigger_ref.trim().is_empty() {
            return Ok(base(false, "触发依据标识为空"));
        }
        if let Some((d_id, ver, _)) = store::followup(db, trigger_ref).map_err(db_err)? {
            if d_id == delivery_id && ver == version {
                let mut a = base(false, "同一规则/用户触发已登记，重放只返回原提议");
                a.already_started = true;
                return Ok(a);
            }
            return Ok(base(false, "同一触发标识不得更换版本或交付复用"));
        }

        match trigger_kind {
            "user" => {
                if actor.actor_kind != "user" {
                    return Ok(base(false, "另起分析须本人显式操作，模型或规则不能代签"));
                }
            }
            "rule" => {
                if !self
                    .facts
                    .rule_authorized(trigger_ref, delivery_id, version)
                {
                    return Ok(base(false, "规则未获该交付版本的分析授权"));
                }
            }
            _ => return Ok(base(false, "triggerKind 只能是 user 或 rule")),
        }

        let ret_rec = store::return_by_step(db, source_step_id).map_err(db_err)?;
        if let Some(ret) = &ret_rec {
            if ret.state == "unknown" {
                let mut a = base(false, "交还结果未知，只核对原交还，禁止补送或另派分析");
                a.unknown_blocked = true;
                return Ok(a);
            }
            if ret.state == "received" {
                return Ok(base(false, "原工具已收到报告，禁止重复交还或补送分析"));
            }
        }

        let wait_run_id = ret_rec.map(|r| r.run_id).or_else(|| {
            let step_prop_id = store::step(db, source_step_id)
                .ok()
                .flatten()
                .map(|s| s.step.proposal_id)?;
            store::proposal(db, &step_prop_id)
                .ok()
                .flatten()
                .and_then(|p| self.facts.origin_run_id(&p.prop.origin_ref))
        });
        let src_step_row = store::step(db, source_step_id).map_err(db_err)?;
        let src_origin_kind = match src_step_row {
            Some(s) => store::proposal(db, &s.step.proposal_id)
                .map_err(db_err)?
                .map(|p| p.prop.origin_kind),
            None => None,
        };
        if matches!(src_origin_kind.as_deref(), Some("tool" | "director")) && wait_run_id.is_none()
        {
            let mut a = base(
                false,
                "tool/director 提议缺可核实 origin Run 映射，原调用状态不可核实，禁止另派分析",
            );
            a.unknown_blocked = true;
            return Ok(a);
        }
        if let Some(wid) = wait_run_id {
            // F3: 读不到 Run（不存在/无权限/读取出错）按不可核实 fail-closed。
            let Some(run) = exec.run(&wid) else {
                let mut a = base(
                    false,
                    "原执行尝试 Run 不存在或当前无权/无法读取，不可核实，禁止接管或另派分析",
                );
                a.unknown_blocked = true;
                return Ok(a);
            };
            if run.state == "unknown" {
                let mut a = base(
                    false,
                    "原执行尝试结果未知，未获本人接管裁定前禁止接管或改派",
                );
                a.unknown_blocked = true;
                return Ok(a);
            }
            if run.state == "accepted"
                && store::return_by_step(db, source_step_id)
                    .map_err(db_err)?
                    .is_none()
            {
                return Ok(base(
                    false,
                    "原工具调用仍在等待受理中的结果，优先原通道交还",
                ));
            }
        }

        if self.facts.delivery_version(delivery_id).as_deref() != Some(version) {
            return Ok(base(false, "指定报告交付版本不匹配"));
        }

        let mut ok = base(
            true,
            "原调用已结束且未交还，具备显式授权，只可另起新运行提议",
        );
        ok.needs_new_run = true;
        ok.parent_run_id = None;
        Ok(ok)
    }

    pub fn evaluate_followup(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        source_step_id: &str,
        delivery_id: &str,
        version: &str,
        trigger_kind: &str,
        trigger_ref: &str,
        exec: &dyn ExecutionCoordinationPort,
    ) -> CoordResult<FollowupAssessment> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "read")?;
        init(db).map_err(db_err)?;
        check_id(source_step_id, "sourceStepId")?;
        check_id(delivery_id, "deliveryId")?;
        check_id(version, "version")?;
        check_id(trigger_ref, "triggerRef")?;
        let step = store::step(db, source_step_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let prop = store::proposal(db, &step.step.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if prop.prop.user_id != actor.user_id
            || !self.facts.can_read_scope(actor, &prop.prop.scope_ref)
        {
            return Err(hidden());
        }
        self.followup_precheck(
            db,
            actor,
            now_ms,
            source_step_id,
            delivery_id,
            version,
            trigger_kind,
            trigger_ref,
            exec,
        )
    }

    pub fn propose_followup_analysis(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &ProposeCoordination,
        trigger_kind: &str,
        trigger_ref: &str,
        delivery_id: &str,
        version: &str,
        source_step_id: &str,
        exec: &dyn ExecutionCoordinationPort,
    ) -> CoordResult<ProposeCoordinationResult> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "write")?;
        init(db).map_err(db_err)?;
        if trigger_kind == "user" && actor.actor_kind != "user" {
            return Err(not_permitted("user 触发的接续提议必须本人显式操作。"));
        }
        check_id(source_step_id, "sourceStepId")?;
        check_id(trigger_ref, "triggerRef")?;
        let step = store::step(db, source_step_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let src_prop = store::proposal(db, &step.step.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if src_prop.prop.user_id != actor.user_id
            || !self.facts.can_read_scope(actor, &src_prop.prop.scope_ref)
        {
            return Err(hidden());
        }

        if let Some((d_id, ver, prop_id)) = store::followup(db, trigger_ref).map_err(db_err)? {
            if d_id != delivery_id || ver != version {
                return Err(conflict("同一规则触发号不得换版本或交付补送分析。"));
            }
            let existing = store::proposal(db, &prop_id)
                .map_err(db_err)?
                .ok_or_else(hidden)?;
            if !self.proposal_readable(actor, &existing.prop) {
                return Err(hidden());
            }
            let steps = store::steps_for_proposal(db, &prop_id)
                .map_err(db_err)?
                .into_iter()
                .map(|s| s.step)
                .collect();
            return Ok(ProposeCoordinationResult {
                proposal: existing.prop,
                steps,
                replayed: true,
            });
        }

        let assess = self.followup_precheck(
            db,
            actor,
            now_ms,
            source_step_id,
            delivery_id,
            version,
            trigger_kind,
            trigger_ref,
            exec,
        )?;
        if !assess.allowed {
            if assess.unknown_blocked {
                return Err(uncertain(&assess.reason));
            }
            return Err(clarify(&assess.reason));
        }

        let draft = self
            .facts
            .proposal_draft(&req.draft_ref)
            .ok_or_else(|| clarify("draftRef 不存在或不可解析。"))?;
        if !self.facts.can_write_scope(actor, &draft.scope_ref) {
            return Err(hidden());
        }
        match trigger_kind {
            "rule" => {
                if draft.origin_kind != "flow" || draft.origin_ref != trigger_ref {
                    return Err(invalid(
                        "规则触发的接续提议须 originKind=flow 且 originRef 绑定规则触发标识。",
                    ));
                }
            }
            "user" => {
                if draft.origin_kind != "local" {
                    return Err(invalid("本人显式触发的接续提议须 originKind=local。"));
                }
            }
            _ => return Err(invalid("triggerKind 只能是 user 或 rule。")),
        }

        let params = fingerprint(&(
            req,
            &draft,
            trigger_kind,
            trigger_ref,
            delivery_id,
            version,
            source_step_id,
        ))?;
        let tx = self.begin_tx(db)?;
        match dedup_check::<ProposeCoordinationResult>(
            &tx,
            actor,
            "ProposeCoordination",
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
        if store::followup(&tx, trigger_ref).map_err(db_err)?.is_some() {
            return Err(conflict("并发触发已登记同一规则接续。"));
        }
        let validated = self.validate_proposal_draft(&tx, actor, &draft, now_ms)?;
        let result = self.insert_new_proposal_tx(&tx, req, &draft, &validated, now, now_ms)?;
        store::followup_insert(&tx, trigger_ref, delivery_id, version, &result.proposal.id)
            .map_err(db_err)?;
        dedup_put(
            &tx,
            actor,
            "ProposeCoordination",
            &req.request_id,
            &params,
            &result,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }
}
