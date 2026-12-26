use super::{
    check_id, check_nonnegative, dedup_check, dedup_put, emit_participant, fingerprint, now_millis,
    Dedup,
};
use crate::coordination::store::{bots, members};
use crate::coordination::{
    db_err, hidden, init, invalid, stale, store, ActorContext, CoordResult, CoordinationDomain,
    SetParticipationResult, BOT_DELETED,
};
use handoff::api::coordination::{Bot, Participation, SetParticipation};
use rusqlite::{Connection, Transaction};

pub(super) fn part_key_ref(sk: &str, sid: &str, ck: &str, cid: &str) -> String {
    format!("{sk}:{sid}|{ck}:{cid}")
}

// Membership survives suspension. Director and proposal authority are separate.
pub(super) fn participating_bot(db: &Connection, id: &str) -> CoordResult<Option<Bot>> {
    Ok(bots::bot(db, id)
        .map_err(db_err)?
        .map(|row| row.bot)
        .filter(|bot| bot.state != BOT_DELETED))
}

// The caller owns the transaction, including request deduplication or cleanup.
fn write_member(
    tx: &Transaction<'_>,
    part: &Participation,
    now: &str,
    now_ms: i64,
) -> CoordResult<()> {
    let seq = store::bump_seq(tx).map_err(db_err)?;
    members::participation_upsert(
        tx,
        &members::PartRow {
            part: part.clone(),
            updated_ms: now_ms,
            updated_seq: seq,
        },
        now,
    )
    .map_err(db_err)?;
    emit_participant(
        tx,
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

    Ok(())
}

pub(super) fn remove_member(
    tx: &Transaction<'_>,
    mut part: Participation,
    now: &str,
    now_ms: i64,
) -> CoordResult<()> {
    part.present = false;
    part.revision += 1;
    write_member(tx, &part, now, now_ms)
}

pub(super) fn remove_bot(
    tx: &Transaction<'_>,
    bot_id: &str,
    now: &str,
    now_ms: i64,
) -> CoordResult<()> {
    for row in members::participations_for_subject_bot(tx, bot_id).map_err(db_err)? {
        if row.part.present {
            remove_member(tx, row.part, now, now_ms)?;
        }
    }
    Ok(())
}

impl CoordinationDomain<'_> {
    pub(super) fn eligible_subject(
        &self,
        db: &Connection,
        kind: &str,
        id: &str,
    ) -> CoordResult<bool> {
        Ok(match kind {
            "User" => self.facts.verified_user(id).is_some(),
            "Bot" => participating_bot(db, id)?.is_some(),
            _ => false,
        })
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
        let existing = members::participation(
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

            write_member(&tx, &part, now, now_ms)?;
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
        if !self.eligible_subject(db, &req.subject_kind, &req.subject_id)? {
            return Err(hidden());
        }
        let container_rev = match req.container_kind.as_str() {
            "Team" => members::team(db, &req.container_id)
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
            members::participations_for_container(db, "Project", project_id)
                .map_err(db_err)?
                .into_iter()
                .filter(|p| p.part.present)
                .map(|p| p.part)
                .collect(),
        )
    }
}
