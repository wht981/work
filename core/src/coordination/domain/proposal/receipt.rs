//! A structured proposal has a private reverse link to its creation request.
//! The link and the request commit with the steps. A missing link must not
//! silently downgrade it to a legacy manual proposal.
use super::super::{dedup_put, fingerprint, now_millis, principal_key};
use super::{input, intent::Candidate};
use crate::coordination::store::{journal, proposals};
use crate::coordination::{
    db_err, hidden, stale, ActorContext, CoordResult, CoordinationDomain, ProposalDraft,
    ProposeCoordinationResult, PROP_OPEN, PROP_SELECTED, PROP_WITHDRAWN,
};
use handoff::api::coordination::{CoordinationProposal, ProposeCoordination};
use rusqlite::{Connection, Transaction};

pub(super) const PREFIX: &str = "prop-director";
const LINK: &str = "DirectorProposal";

pub(super) fn index(
    tx: &Transaction<'_>,
    actor: &ActorContext,
    id: &str,
    request: &str,
    key: &str,
    now: &str,
) -> CoordResult<()> {
    dedup_put(
        tx,
        actor,
        LINK,
        &fingerprint(&(LINK, id))?,
        request,
        &key,
        now,
    )
}

// Preserve the original assignment, including the order of its inputs.
// Untrusted free text is never saved as part of the assignment.
pub(super) fn mapping(mut draft: ProposalDraft) -> ProposalDraft {
    draft.reason.clear();
    draft.impact.clear();
    for step in &mut draft.steps {
        step.purpose.clear();
    }
    draft
}

fn changed() -> handoff::api::ApiError {
    stale("原始提案、输入映射或步骤已变化，请重新核实。")
}

struct Receipt {
    request: ProposeCoordination,
    draft: ProposalDraft,
    candidate: Candidate,
    principal: String,
}

impl CoordinationDomain<'_> {
    pub(super) fn replayed_director_proposal(
        &self,
        db: &Connection,
        actor: &ActorContext,
        id: &str,
        structured: bool,
    ) -> CoordResult<CoordinationProposal> {
        let current = proposals::proposal(db, id)
            .map_err(db_err)?
            .ok_or_else(hidden)?
            .prop;
        if !self.proposal_readable(actor, &current) {
            return Err(hidden());
        }
        if !matches!(current.state.as_str(), PROP_OPEN | PROP_SELECTED) {
            return Err(stale("Director 提案已经失效或撤回，请重新核实。"));
        }
        if structured {
            self.director_receipt(db, &current)?;
        }
        Ok(current)
    }

    // The role check used by selection and linking has no live actor.
    // Only compare immutable facts here. Never reconstruct a caller.
    pub(in crate::coordination::domain) fn director_content_stale(
        &self,
        db: &Connection,
        p: &CoordinationProposal,
    ) -> bool {
        p.id.strip_prefix(PREFIX)
            .is_some_and(|suffix| suffix.starts_with('-'))
            && (p.state == PROP_WITHDRAWN || self.director_receipt(db, p).is_err())
    }

    fn director_receipt(&self, db: &Connection, p: &CoordinationProposal) -> CoordResult<Receipt> {
        let link = journal::request(db, &fingerprint(&(LINK, &p.id))?)
            .map_err(db_err)?
            .filter(|row| row.action == LINK)
            .ok_or_else(changed)?;
        // Older links stored null and used the full source binding as the key.
        let key: Option<String> = serde_json::from_str(&link.result_json).map_err(|_| changed())?;
        let row = journal::request(db, key.as_deref().unwrap_or(&link.params))
            .map_err(db_err)?
            .filter(|row| {
                row.action == "ProposeCoordination" && row.principal_key == link.principal_key
            })
            .ok_or_else(changed)?;
        let (request, original, candidate): (ProposeCoordination, ProposalDraft, Candidate) =
            serde_json::from_str(&row.params).map_err(|_| changed())?;
        let draft = self
            .facts
            .proposal_draft(&request.draft_ref)
            .ok_or_else(changed)?;
        if request.request_id != link.params || mapping(draft.clone()) != original {
            return Err(changed());
        }

        // Only the state and revision may have changed since creation.
        if !matches!(
            (p.state.as_str(), p.revision),
            (PROP_OPEN, 1) | (PROP_SELECTED, 2) | (PROP_WITHDRAWN, 2 | 3)
        ) {
            return Err(changed());
        }
        let mut proposal = p.clone();
        proposal.state = PROP_OPEN.into();
        proposal.revision = 1;
        let steps = proposals::steps_for_proposal(db, &p.id)
            .map_err(db_err)?
            .into_iter()
            .map(|row| row.step)
            .collect();
        let saved = ProposeCoordinationResult {
            proposal,
            steps,
            replayed: false,
        };
        if fingerprint(&saved)? != row.result_json {
            return Err(changed());
        }
        Ok(Receipt {
            request,
            draft,
            candidate,
            principal: row.principal_key,
        })
    }

    /// Check content access for a choice or its replay in the caller's transaction.
    /// A withdrawal may follow open or selected. The caller must match the saved
    /// choice to this exact row before returning it. This grants no transition
    /// or execution rights and cannot make a withdrawn proposal active again.
    pub(crate) fn validate_director_selection(
        &self,
        db: &Transaction<'_>,
        actor: &ActorContext,
        now: &str,
        proposal: &CoordinationProposal,
        effective_tools: &[&str],
    ) -> CoordResult<()> {
        self.require_human(actor, "write")?;
        let now_ms = now_millis(now)?;
        if proposal.user_id != actor.user_id || !self.proposal_readable(actor, proposal) {
            return Err(hidden());
        }
        let current = proposals::proposal(db, &proposal.id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if current.prop != *proposal {
            return Err(changed());
        }
        let mut receipt = self.director_receipt(db, proposal)?;
        if receipt.principal != principal_key(actor)
            || receipt.request.request_id != input::request_id(actor, &receipt.request.draft_ref)?
            || !self.facts.can_write_scope(actor, &proposal.scope_ref)
        {
            return Err(hidden());
        }
        self.check_proposal_origin(db, actor, &receipt.draft, now_ms)?;
        receipt
            .candidate
            .prepare(self, db, actor, &mut receipt.draft, effective_tools)?;
        self.validate_content(actor, &receipt.draft, now_ms)?;
        Ok(())
    }
}
