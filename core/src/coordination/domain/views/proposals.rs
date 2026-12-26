use super::{paginate_items, Page, Position};
use crate::coordination::store::{directors, proposals};
use crate::coordination::{db_err, CoordResult, CoordinationDomain, ReadCoordinationResult};
use std::collections::BTreeSet;

impl CoordinationDomain<'_> {
    pub(super) fn directors(
        &self,
        page: &Page<'_>,
        out: &mut ReadCoordinationResult,
    ) -> CoordResult<Option<Position>> {
        let all = directors::directors_all(page.db).map_err(db_err)?;
        let mut candidates = Vec::new();
        for row in all {
            if row.updated_seq > page.watermark || row.dir.scope_ref != page.req.scope_ref {
                continue;
            }
            if let Some(t) = page.req.target_ref.as_deref() {
                if t != row.dir.user_id && row.dir.bot_id.as_deref() != Some(t) {
                    continue;
                }
            }
            let key = format!("{}@{}", row.dir.user_id, row.dir.scope_ref);
            candidates.push((row.updated_ms, key, row));
        }
        let (dirs, next_pos) = paginate_items(candidates, page.last, self.page_size);

        out.directors = dirs.into_iter().map(|d| d.dir).collect();

        Ok(next_pos)
    }

    pub(super) fn proposals(
        &self,
        page: &Page<'_>,
        out: &mut ReadCoordinationResult,
    ) -> CoordResult<Option<Position>> {
        let mut source_set = BTreeSet::new();
        let all = proposals::proposals_all(page.db).map_err(db_err)?;
        let mut candidates = Vec::new();
        for row in all {
            if row.updated_seq > page.watermark || row.prop.scope_ref != page.req.scope_ref {
                continue;
            }
            if !self.proposal_readable(page.actor, &row.prop) {
                continue;
            }
            if let Some(t) = page.req.target_ref.as_deref() {
                if t != row.prop.id
                    && row.prop.chat_id.as_deref() != Some(t)
                    && row.prop.task_id.as_deref() != Some(t)
                {
                    continue;
                }
            }
            candidates.push((row.updated_ms, row.prop.id.clone(), row));
        }
        let (page_rows, next_pos) = paginate_items(candidates, page.last, self.page_size);

        let mut trimmed_any = false;
        let mut trimmed_inputs = false;
        for mut row in page_rows {
            let before = row.prop.evidence_refs.len();
            row.prop
                .evidence_refs
                .retain(|e| self.facts.evidence_readable(page.actor, e));
            if row.prop.evidence_refs.len() != before {
                trimmed_any = true;
            }
            for e in &row.prop.evidence_refs {
                source_set.insert(e.clone());
            }
            let steps = proposals::steps_for_proposal(page.db, &row.prop.id).map_err(db_err)?;
            for mut srow in steps {
                let before_in = srow.step.input_refs.len();
                srow.step.input_refs.retain(|ir| {
                    self.facts
                        .input_ref_version(page.actor, ir)
                        .is_some_and(|f| f.readable && !f.revoked && !f.version.trim().is_empty())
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
        out.sources = source_set.into_iter().collect();

        Ok(next_pos)
    }

    pub(super) fn invitations(
        &self,
        page: &Page<'_>,
        out: &mut ReadCoordinationResult,
    ) -> CoordResult<Option<Position>> {
        let all_inv = directors::invitations_all(page.db).map_err(db_err)?;
        let mut candidates = Vec::new();
        for row in all_inv {
            if row.updated_seq > page.watermark || row.inv.user_id != page.actor.user_id {
                continue;
            }
            let Some(prop) = proposals::proposal(page.db, &row.inv.proposal_id).map_err(db_err)?
            else {
                continue;
            };
            if prop.prop.scope_ref != page.req.scope_ref
                || !self.proposal_readable(page.actor, &prop.prop)
            {
                continue;
            }
            if let Some(t) = page.req.target_ref.as_deref() {
                if t != row.inv.proposal_id {
                    continue;
                }
            }
            candidates.push((row.updated_ms, row.inv.proposal_id.clone(), row));
        }
        let (invs, next_pos) = paginate_items(candidates, page.last, self.page_size);

        for row in &invs {
            out.notices
                .push(self.compute_notice(page.db, page.actor, row, page.now_ms)?);
            out.invitations.push(row.inv.clone());
        }

        Ok(next_pos)
    }
}
