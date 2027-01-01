//! Recheck what the owner may read, independently of the right to cancel.
use super::readable_input_version;
use crate::coordination::domain::fingerprint;
use crate::coordination::store::{bots, journal};
use crate::coordination::time::iso8601_millis;
use crate::coordination::{
    db_err, hidden, ActorContext, CoordResult, CoordinationDomain, SelectCoordinationResult,
};
use handoff::api::coordination::CoordinationProposal;
use rusqlite::Transaction;

type Sources = Vec<(String, String)>;

// Structured proposals have an indexed link. For manual Director drafts
// require a matching creation receipt for this window. A missing structured
// link must never downgrade a candidate (object) to a manual draft.
fn has_structured_receipt(
    tx: &Transaction<'_>,
    actor: &ActorContext,
    p: &CoordinationProposal,
) -> CoordResult<bool> {
    let link = fingerprint(&("DirectorProposal", &p.id))?;
    if journal::request(tx, &link)
        .map_err(db_err)?
        .is_some_and(|row| row.action == "DirectorProposal")
    {
        return Ok(true);
    }
    let principal = super::super::principal_key(actor);
    if principal.matches('|').count() != 4 {
        return Err(hidden());
    }
    let manual: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM coordination_request
             WHERE action='ProposeCoordination' AND principal_key=?1
               AND CASE WHEN json_valid(result_json) AND json_valid(params) THEN
                 json_extract(result_json,'$.proposal.id')=?2
                 AND (json_array_length(params)=2 OR json_type(params,'$[2]')='array')
               END)",
            rusqlite::params![principal, p.id],
            |row| row.get(0),
        )
        .map_err(db_err)?;
    if !manual {
        return Err(hidden());
    }
    Ok(false)
}

impl CoordinationDomain<'_> {
    // Some records Director provenance, including manual decisions which
    // have no structured source versions but must match the current row.
    pub(super) fn check_choice_access(
        &self,
        tx: &Transaction<'_>,
        actor: &ActorContext,
        p: &CoordinationProposal,
        now_ms: i64,
    ) -> CoordResult<Option<Sources>> {
        if !actor.has("read")
            || !self.facts.can_write_scope(actor, &p.scope_ref)
            || !p
                .evidence_refs
                .iter()
                .all(|id| self.facts.evidence_readable(actor, id))
            || !self
                .facts
                .verify_origin(actor, &p.origin_kind, &p.origin_ref, p.bot_id.as_deref())
            || p.task_id
                .as_ref()
                .is_some_and(|id| !self.facts.object_visible(actor, "Task", id))
            || p.chat_id
                .as_ref()
                .is_some_and(|id| !self.facts.object_visible(actor, "Chat", id))
        {
            return Err(hidden());
        }
        if p.origin_kind != "director" && p.director_revision.is_none() {
            return Ok(None);
        }
        if !has_structured_receipt(tx, actor, p)? {
            return Ok(Some(Vec::new()));
        }
        // Only the original proposal can identify which evidence is a
        // message and recheck its Chat membership in this transaction.
        let config = bots::config(
            tx,
            p.bot_id.as_deref().ok_or_else(hidden)?,
            p.config_version.ok_or_else(hidden)?,
        )
        .map_err(db_err)?
        .ok_or_else(hidden)?;
        let tools = config.tools.iter().map(String::as_str).collect::<Vec<_>>();
        self.validate_director_selection(tx, actor, &iso8601_millis(now_ms), p, &tools)?;
        let sources = p
            .evidence_refs
            .iter()
            .map(|id| {
                let fact = self
                    .facts
                    .input_ref_version(actor, id)
                    .filter(readable_input_version)
                    .ok_or_else(hidden)?;
                Ok((id.clone(), fact.version))
            })
            .collect::<CoordResult<_>>()?;
        Ok(Some(sources))
    }

    // Cancelling pending work needs the owner's write authority. Reading
    // its contents also needs the original sources, even on a retry.
    pub(super) fn withdrawal_view(
        &self,
        tx: &Transaction<'_>,
        actor: &ActorContext,
        result: &mut SelectCoordinationResult,
        now_ms: i64,
    ) -> CoordResult<()> {
        let p = &mut result.proposal;
        match self.check_choice_access(tx, actor, p, now_ms) {
            Ok(_) => return Ok(()),
            Err(err) if err.code == handoff::api::code::TEMPORARILY_UNAVAILABLE => return Err(err),
            _ => {}
        }
        p.reason.clear();
        p.impact.clear();
        p.uncertainty = None;
        p.evidence_refs.clear();
        p.step_ids.clear();
        p.origin_ref.clear();
        p.origin_kind.clear();
        p.bot_id = None;
        p.config_version = None;
        p.director_revision = None;
        p.task_id = None;
        p.chat_id = None;
        Ok(())
    }
}
