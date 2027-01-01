use super::{
    check_id, check_nonnegative, dedup_ids, emit_proposal, fingerprint, now_millis, trimmed, Dedup,
    MAX_SAFE_INT,
};
use crate::coordination::store::{bots, proposals};
use crate::coordination::time::parse_rfc3339_millis;
use crate::coordination::{
    clarify, db_err, expired, hidden, invalid, not_permitted, stale, store, ActorContext,
    CoordResult, CoordinationDomain, ProposalDraft, ProposeCoordinationResult, StepDraft,
    BOT_ENABLED, PROP_OPEN, PROP_STALE,
};
use handoff::api::coordination::{CoordinationProposal, CoordinationStep, ProposeCoordination};
use rusqlite::{Connection, Transaction};
use std::collections::{HashMap, HashSet};

mod input;
mod intent;
mod ledger;
mod message;
mod receipt;

struct ValidatedStep {
    draft: StepDraft,
    input_refs: Vec<String>,
    expires_ms: i64,
}

pub(super) struct ValidatedProposal {
    structured: bool,
    as_of_ms: i64,
    expires_ms: i64,
    steps: Vec<ValidatedStep>,
}

impl CoordinationDomain<'_> {
    pub(super) fn validate_proposal_draft(
        &self,
        db: &Connection,
        actor: &ActorContext,
        draft: &ProposalDraft,
        now_ms: i64,
    ) -> CoordResult<ValidatedProposal> {
        self.check_proposal_origin(db, actor, draft, now_ms)?;
        self.validate_content(actor, draft, now_ms)
    }

    fn check_proposal_origin(
        &self,
        db: &Connection,
        actor: &ActorContext,
        draft: &ProposalDraft,
        now_ms: i64,
    ) -> CoordResult<()> {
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
            let bot = bots::bot(db, bot_id)
                .map_err(db_err)?
                .ok_or_else(|| not_permitted("提议引用的 Bot 不存在或未启用。"))?;
            if bot.bot.state != BOT_ENABLED {
                return Err(not_permitted("已停用或删除的 Bot 不能发起新协调提议。"));
            }
            if bot.bot.config_version != cv {
                return Err(stale("提议绑定的 configVersion 不是该 Bot 当前配置版本。"));
            }
        }

        if draft.origin_kind == "director" || draft.director_revision.is_some() {
            super::director::check_seat(
                db,
                &draft.user_id,
                &draft.scope_ref,
                draft.bot_id.as_deref(),
                draft.director_revision,
                now_ms,
            )?;
            if !actor.has("read") || !self.facts.can_read_scope(actor, &draft.scope_ref) {
                return Err(hidden());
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

        Ok(())
    }

    fn validate_content(
        &self,
        actor: &ActorContext,
        draft: &ProposalDraft,
        now_ms: i64,
    ) -> CoordResult<ValidatedProposal> {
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
        if (draft.origin_kind == "director" || draft.director_revision.is_some())
            && as_of_ms > now_ms
        {
            return Err(invalid("Director 不得引用未来的核实时点。"));
        }
        let evidence_refs = dedup_ids(&draft.evidence_refs, "evidenceRefs")?;
        for e in &evidence_refs {
            if !self.facts.evidence_readable(actor, e) {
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
            structured: false,
            as_of_ms,
            expires_ms,
            steps: validated_steps,
        })
    }

    pub(super) fn insert_new_proposal_tx(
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
            let old = proposals::proposal(tx, old_id)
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
            proposals::proposal_update_state(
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

        let prefix = if validated.structured {
            receipt::PREFIX
        } else {
            "prop"
        };
        let prop_id = store::next_id(tx, prefix).map_err(db_err)?;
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
            proposals::step_insert(
                tx,
                &proposals::StepRow {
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
        proposals::proposal_insert(
            tx,
            &proposals::PropRow {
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
        self.propose(db, actor, now, req, None)
    }

    fn propose(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &ProposeCoordination,
        candidate: Option<(&intent::Candidate, &input::DirectorInput, &[&str])>,
    ) -> CoordResult<ProposeCoordinationResult> {
        let now_ms = now_millis(now)?;
        self.require_actor(actor, "write")?;
        check_id(&req.draft_ref, "draftRef")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;
        // The resolver determines whether this is a Director draft. Both
        // entry points must acquire the writer before taking that snapshot.
        let tx = ledger::begin(db)?;
        let mut draft = self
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
            let old = proposals::proposal(&tx, old_id)
                .map_err(db_err)?
                .ok_or_else(hidden)?;
            if !self.proposal_readable(actor, &old.prop) {
                return Err(hidden());
            }
        }
        let director = draft.origin_kind == "director" || draft.director_revision.is_some();
        let (entry, checked) = if director || candidate.is_some() {
            if let Some((input, original, _)) = candidate {
                original.verify(actor, &draft)?;
                input.check_original(original)?;
            }
            self.check_proposal_origin(&tx, actor, &draft, now_ms)?;
            let params = if let Some((input, _, tools)) = candidate {
                let params = fingerprint(&(req, receipt::mapping(draft.clone()), input))?;
                input.prepare(self, &tx, actor, &mut draft, tools)?;
                Some(params)
            } else {
                // An ordinary request has no independently selected message
                // revision. It must not claim or replay a message draft.
                if draft.chat_id.as_deref().is_some_and(|chat| {
                    draft
                        .evidence_refs
                        .iter()
                        .any(|id| self.facts.in_scope("Message", id, chat))
                }) {
                    return Err(hidden());
                }
                let bot = draft.bot_id.as_deref().ok_or_else(hidden)?;
                if !self.facts.can_read_bot_config(actor, bot) {
                    return Err(hidden());
                }
                None
            };
            // Both paths must revalidate before even an existence hint.
            let mut validated = self.validate_content(actor, &draft, now_ms)?;
            validated.structured = candidate.is_some();
            let entry = ledger::Entry::director(&tx, actor, req, &draft, params)?;
            (entry, Some(validated))
        } else {
            (ledger::Entry::manual(req, &draft)?, None)
        };
        if let Dedup::Replay(mut r) = entry.check(&tx, actor)? {
            if let Some(validated) = checked {
                r.proposal = self.replayed_director_proposal(
                    &tx,
                    actor,
                    &r.proposal.id,
                    validated.structured,
                )?;
            }
            r.replayed = true;
            tx.commit().map_err(db_err)?;
            return Ok(r);
        }
        let validated = match checked {
            Some(validated) => validated,
            None => self.validate_proposal_draft(&tx, actor, &draft, now_ms)?,
        };
        let result = self.insert_new_proposal_tx(&tx, req, &draft, &validated, now, now_ms)?;
        entry.save(&tx, actor, &result, now)?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
