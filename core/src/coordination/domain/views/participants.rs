use super::super::participation::{part_key_ref, participating_bot};
use super::{paginate_items, Page, Position};
use crate::coordination::store::members;
use crate::coordination::{db_err, CoordResult, CoordinationDomain, ReadCoordinationResult};
use std::collections::BTreeSet;

impl CoordinationDomain<'_> {
    pub(super) fn participants(
        &self,
        page: &Page<'_>,
        out: &mut ReadCoordinationResult,
    ) -> CoordResult<Option<Position>> {
        let all = members::participations_all(page.db).map_err(db_err)?;
        let mut candidates = Vec::new();
        let mut all_teams = members::teams_all(page.db).map_err(db_err)?;
        all_teams.sort_by(|a, b| a.team.id.cmp(&b.team.id));
        for row in all {
            if !row.part.present || row.updated_seq > page.watermark {
                continue;
            }
            if row.part.container_kind == "Team" {
                let team = members::team(page.db, &row.part.container_id).map_err(db_err)?;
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
                &page.req.scope_ref,
            ) && row.part.container_id != page.req.scope_ref
            {
                continue;
            }
            if let Some(t) = page.req.target_ref.as_deref() {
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
                page.actor,
                &row.part.subject_kind,
                &row.part.subject_id,
                &row.part.container_kind,
                &row.part.container_id,
            ) && !self.facts.object_visible(
                page.actor,
                &row.part.subject_kind,
                &row.part.subject_id,
            ) {
                continue;
            }

            if !self.eligible_subject(page.db, &row.part.subject_kind, &row.part.subject_id)? {
                continue;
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
        let (parts, next_pos) = paginate_items(candidates, page.last, self.page_size);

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
            if let Some(bot) = participating_bot(page.db, &bid)? {
                out.bots.push(bot);
            }
        }
        out.participations = parts;

        Ok(next_pos)
    }
}
