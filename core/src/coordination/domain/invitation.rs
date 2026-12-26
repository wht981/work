use super::{
    check_id, check_nonnegative, dedup_check, dedup_put, emit_invitation, fingerprint, now_millis,
    Dedup,
};
use crate::coordination::store::{directors, proposals};
use crate::coordination::time::parse_rfc3339_millis;
use crate::coordination::{
    db_err, hidden, invalid, stale, store, ActorContext, CoordResult, CoordinationDomain,
    InvitationNotice, SetInvitationResult, PROP_OPEN,
};
use handoff::api::coordination::{DirectorInvitation, SetInvitation};
use rusqlite::Connection;

impl CoordinationDomain<'_> {
    pub(super) fn compute_notice(
        &self,
        db: &Connection,
        actor: &ActorContext,
        row: &directors::InvRow,
        now_ms: i64,
    ) -> CoordResult<InvitationNotice> {
        let proposal = proposals::proposal(db, &row.inv.proposal_id).map_err(db_err)?;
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
        let proposal = proposals::proposal(db, &req.proposal_id)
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

        let existing =
            directors::invitation(&tx, &req.proposal_id, &actor.user_id).map_err(db_err)?;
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
            directors::invitation_upsert(
                &tx,
                &directors::InvRow {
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
        let inv_row = directors::invitation(&tx, &req.proposal_id, &actor.user_id)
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
        let proposal = proposals::proposal(&tx, proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if proposal.prop.user_id != actor.user_id
            || !self.facts.can_read_scope(actor, &proposal.prop.scope_ref)
        {
            return Err(hidden());
        }
        let row = directors::invitation(&tx, proposal_id, &actor.user_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        let mut updated = row.clone();
        updated.updated_ms = now_ms;
        updated.updated_seq = store::bump_seq(&tx).map_err(db_err)?;
        directors::invitation_upsert(&tx, &updated, now, proposal.prop.revision).map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(updated.inv)
    }
}
