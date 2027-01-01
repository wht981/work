//! The host passes the message the human selected, independently of the
//! resolved draft. Only its original chat, id and revision enter the receipt.
use super::intent::Candidate;
use super::{check_id, check_nonnegative};
use crate::coordination::{
    clarify, hidden, invalid, ActorContext, CoordResult, CoordinationDomain, ProposalDraft,
};
use handoff::api::chat::Message;

impl CoordinationDomain<'_> {
    /// Propose one task, without creating a Task or allowing execution.
    /// The same immutable draft_ref returns only the same proposal id. Use
    /// read_coordination for details under the caller's current permissions.
    pub fn propose_task_from_message<P, W>(
        &self,
        core: &crate::Core<P, W>,
        actor: &ActorContext,
        now: &str,
        draft_ref: &str,
        selected: &Message,
        effective_tools: &[&str],
    ) -> CoordResult<String> {
        self.require_human(actor, "read")?;
        check_id(draft_ref, "draftRef")?;
        check_id(&selected.id, "messageId")?;
        check_id(&selected.chat_id, "chatId")?;
        check_nonnegative(selected.revision, "message.revision")?;
        if selected.revision == 0 {
            return Err(invalid("消息须有已保存的修订。"));
        }
        let draft = self.facts.proposal_draft(draft_ref).ok_or_else(hidden)?;
        if draft.chat_id.as_ref() != Some(&selected.chat_id)
            || !self.facts.can_read_scope(actor, &draft.scope_ref)
            || !self.facts.can_write_scope(actor, &draft.scope_ref)
        {
            return Err(hidden());
        }
        let step = self.message_step(actor, &draft, &selected.id)?;
        let target = self
            .facts
            .target_fact(actor, &step.target_ref)
            .filter(|fact| fact.valid)
            .and_then(|fact| fact.version)
            .ok_or_else(hidden)?;
        let version = selected.revision.to_string();
        let original = self.bind_director_input(
            actor,
            draft_ref,
            &draft,
            &[(&selected.id, &version)],
            &[(&step.target_ref, &target)],
            effective_tools,
        )?;
        let candidate = Candidate::message_task(&selected.id, version, step, target);
        let result = self.propose(
            &core.db,
            actor,
            now,
            &original.request(),
            Some((&candidate, &original, effective_tools)),
        )?;
        Ok(result.proposal.id)
    }

    // Repeated inside the writer transaction, including during preselection.
    pub(super) fn message_step<'a>(
        &self,
        actor: &ActorContext,
        draft: &'a ProposalDraft,
        message: &str,
    ) -> CoordResult<&'a crate::coordination::StepDraft> {
        let chat = draft.chat_id.as_deref().ok_or_else(hidden)?;
        if draft.origin_kind != "director"
            || actor.actor_kind != "user"
            || draft.user_id != actor.user_id
            || !self.facts.object_visible(actor, "Chat", chat)
            || !self.facts.in_scope("Chat", chat, &draft.scope_ref)
            || !self.facts.object_visible(actor, "Message", message)
            || !self.facts.in_scope("Message", message, chat)
        {
            return Err(hidden());
        }
        let [step] = draft.steps.as_slice() else {
            return Err(clarify("一次只能提出一项任务。"));
        };
        if draft.evidence_refs != [message] || step.input_refs != [message] {
            return Err(hidden());
        }
        Ok(step)
    }
}
