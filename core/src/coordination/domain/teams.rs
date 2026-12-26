use super::{
    check_id, check_nonnegative, dedup_check, dedup_put, emit_participant, fingerprint, now_millis,
    trimmed, Dedup,
};
use crate::coordination::store::members;
use crate::coordination::{
    db_err, hidden, stale, store, ActorContext, CoordResult, CoordinationDomain, SaveTeamResult,
};
use handoff::api::coordination::{SaveTeam, Team};
use rusqlite::Connection;

impl CoordinationDomain<'_> {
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
            let existing = members::team(db, team_id)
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
            let current = members::team(&tx, team_id)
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
                members::team_update(
                    &tx,
                    &members::TeamRow {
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
        members::team_insert(
            &tx,
            &members::TeamRow {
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
}
