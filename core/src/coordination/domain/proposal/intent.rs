//! Local structured suggestions only. The host resolves an immutable,
//! versioned draft_ref independently of the candidate and intersects the
//! request's scope with current Bot/environment capabilities. Neither the
//! draft nor that ceiling may be populated from the model response.

use super::super::check_id;
use super::input::DirectorInput;
use crate::coordination::store::bots;
use crate::coordination::{
    clarify, db_err, hidden, invalid, not_permitted, stale, withdrawn, ActorContext, CoordResult,
    CoordinationDomain, ProposalDraft, ProposeCoordinationResult,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Intent {
    Lookup,
    Compare,
    RequestReview,
    MessageTask,
    Ambiguous,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reference {
    pub(crate) id: String,
    pub(crate) version: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Review {
    pub(crate) key: String,
    pub(crate) target: Reference,
    pub(crate) inputs: Vec<String>,
}

// A closed vocabulary. No free text, role, permission, budget, or route can
// travel from a material or model response to an authority-bearing field.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Candidate {
    intent: Intent,
    #[serde(default)]
    sources: Vec<Reference>,
    #[serde(default)]
    steps: Vec<Review>,
}

#[derive(Debug)]
pub(crate) struct DirectorSuggestion {
    pub(crate) saved: ProposeCoordinationResult,
    pub(crate) intent: Intent,
    pub(crate) reads: Vec<Reference>,
    /// Same order as saved.steps. No approval or execution has taken place.
    pub(crate) pending_reviews: Vec<Review>,
}

impl CoordinationDomain<'_> {
    /// Offline seam for the trusted core, never a desktop command. One
    /// immutable input revision per draft_ref, independent of transport retry.
    pub(crate) fn propose_director_intent(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        original: &DirectorInput,
        effective_tools: &[&str],
        candidate_json: &str,
    ) -> CoordResult<DirectorSuggestion> {
        self.require_actor(actor, "write")?;
        let candidate: Candidate = serde_json::from_str(candidate_json)
            .map_err(|_| invalid("候选仅接受意图、版本化引用与复核步骤，不能携带授权或指令。"))?;
        // A candidate cannot assert that a human selected a message.
        if candidate.intent == Intent::MessageTask {
            return Err(hidden());
        }
        let saved = self.propose(
            db,
            actor,
            now,
            &original.request(),
            Some((&candidate, original, effective_tools)),
        )?;
        Ok(DirectorSuggestion {
            saved,
            intent: candidate.intent,
            reads: candidate.sources,
            pending_reviews: candidate.steps,
        })
    }
}

impl Candidate {
    pub(super) fn message_task(
        id: &str,
        version: String,
        step: &crate::coordination::StepDraft,
        target: String,
    ) -> Self {
        Self {
            intent: Intent::MessageTask,
            sources: vec![Reference {
                id: id.into(),
                version,
            }],
            steps: vec![Review {
                key: step.key.clone(),
                target: Reference {
                    id: step.target_ref.clone(),
                    version: target,
                },
                inputs: step.input_refs.clone(),
            }],
        }
    }

    pub(super) fn check_original(&self, original: &DirectorInput) -> CoordResult<()> {
        for source in &self.sources {
            original.source(&source.id, &source.version)?;
        }
        for step in &self.steps {
            original.target(&step.target.id, &step.target.version, self.intent)?;
        }
        Ok(())
    }

    pub(super) fn prepare(
        &self,
        domain: &CoordinationDomain<'_>,
        db: &Connection,
        actor: &ActorContext,
        draft: &mut ProposalDraft,
        effective_tools: &[&str],
    ) -> CoordResult<()> {
        if draft.origin_kind != "director"
            || !draft
                .bot_id
                .as_deref()
                .is_some_and(|id| domain.facts.can_read_bot_config(actor, id))
        {
            return Err(hidden());
        }
        if draft.uncertainty.is_some() {
            return Err(clarify("请明确要查阅、比较哪些材料，或请求复核哪个目标。"));
        }
        self.check_tools(db, draft, effective_tools)?;
        let has_steps = matches!(self.intent, Intent::RequestReview | Intent::MessageTask);
        if !has_steps && !self.steps.is_empty() {
            return Err(not_permitted("查阅和比较不能附带复核步骤。"));
        }
        // Produce the description from the verified operation, never from
        // instructions embedded in a source, purpose, reason or impact.
        let (reason, impact) = match self.intent {
            Intent::Lookup => ("查阅已核实的材料", "仅读取所列依据"),
            Intent::Compare => ("比较已核实的材料", "仅读取并比较所列依据"),
            Intent::RequestReview => (
                "请求独立复核",
                "需读取所列依据，复核待确认，执行和披露需另行授权",
            ),
            Intent::MessageTask => {
                let [source] = self.sources.as_slice() else {
                    return Err(hidden());
                };
                domain.message_step(actor, draft, &source.id)?;
                ("根据本人选取的消息提出任务", "仅保存草案，执行需另行授权")
            }
            Intent::Ambiguous => return Err(clarify("请明确查阅、比较或请求复核。")),
        };
        let sources = self.check_sources(domain, actor, draft)?;
        if has_steps {
            self.check_steps(domain, actor, draft, &sources)?;
        } else {
            draft.steps.clear();
        }
        draft.evidence_refs = self.sources.iter().map(|s| s.id.clone()).collect();
        draft.reason = reason.into();
        draft.impact = impact.into();
        Ok(())
    }

    fn check_tools(
        &self,
        db: &Connection,
        draft: &ProposalDraft,
        effective_tools: &[&str],
    ) -> CoordResult<()> {
        let bot = draft.bot_id.as_deref().ok_or_else(hidden)?;
        let version = draft.config_version.ok_or_else(hidden)?;
        let config = bots::config(db, bot, version)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let available = |tool: &str| {
            effective_tools.contains(&tool) && config.tools.iter().any(|name| name == tool)
        };
        if !available("read") || (self.intent == Intent::RequestReview && !available("review")) {
            return Err(not_permitted("当前配置或环境缺少提案必需的能力。"));
        }
        Ok(())
    }

    fn check_sources(
        &self,
        domain: &CoordinationDomain<'_>,
        actor: &ActorContext,
        draft: &ProposalDraft,
    ) -> CoordResult<HashSet<&str>> {
        let mut seen = HashSet::new();
        for source in &self.sources {
            check_id(&source.id, "source")?;
            check_id(&source.version, "source.version")?;
            if !draft.evidence_refs.contains(&source.id) {
                return Err(hidden());
            }
            if !seen.insert(source.id.as_str()) {
                return Err(clarify("请指定不同的材料引用。"));
            }
            let fact = domain
                .facts
                .input_ref_version(actor, &source.id)
                .ok_or_else(hidden)?;
            if fact.revoked {
                return Err(withdrawn("材料来源已撤回。"));
            }
            if !fact.readable {
                return Err(hidden());
            }
            if fact.version != source.version {
                return Err(stale("材料版本已变化，请重新核实。"));
            }
        }
        if seen.is_empty() || (self.intent == Intent::Compare && seen.len() < 2) {
            return Err(clarify(
                "请指定查阅或复核依据，比较需要至少两份不同的材料。",
            ));
        }
        Ok(seen)
    }

    fn check_steps(
        &self,
        domain: &CoordinationDomain<'_>,
        actor: &ActorContext,
        draft: &mut ProposalDraft,
        sources: &HashSet<&str>,
    ) -> CoordResult<()> {
        if self.steps.is_empty() {
            return Err(clarify("请明确待复核目标和逐步依据。"));
        }
        if self.steps.len() != draft.steps.len() {
            return Err(hidden());
        }
        let mut used = HashSet::new();
        for (review, allowed) in self.steps.iter().zip(&mut draft.steps) {
            if review.key != allowed.key || review.target.id != allowed.target_ref {
                return Err(hidden());
            }
            if review.inputs.is_empty() {
                return Err(clarify("每一步复核都须提供依据。"));
            }
            if review.inputs.iter().collect::<HashSet<_>>().len() != review.inputs.len() {
                return Err(invalid("同一步骤的复核依据不能重复。"));
            }
            used.extend(review.inputs.iter().map(String::as_str));
            if review.inputs != allowed.input_refs
                || review
                    .inputs
                    .iter()
                    .any(|id| !sources.contains(id.as_str()))
            {
                return Err(hidden());
            }
            check_id(&review.target.version, "target.version")?;
            let target = domain
                .facts
                .target_fact(actor, &review.target.id)
                .filter(|t| t.valid)
                .ok_or_else(hidden)?;
            if target.version.as_ref() != Some(&review.target.version) {
                return Err(stale("目标未核实或版本已变化，请重新预览。"));
            }
            allowed.purpose = match self.intent {
                Intent::MessageTask => "单项任务（待本人确认）",
                _ => "独立复核（待本人确认）",
            }
            .into();
        }
        if &used != sources {
            return Err(hidden());
        }
        Ok(())
    }
}
