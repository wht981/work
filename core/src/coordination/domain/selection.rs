use super::{
    check_id, check_nonnegative, dedup_check, dedup_put, emit_proposal, fingerprint, now_millis,
    Dedup,
};
use crate::coordination::store::proposals;
use crate::coordination::{
    clarify, db_err, hidden, invalid, stale, store, ActorContext, CoordResult, CoordinationDomain,
    SelectCoordinationResult, PROP_OPEN, PROP_SELECTED, PROP_STALE, PROP_WITHDRAWN,
};
use handoff::api::coordination::{CoordinationProposal, SelectCoordination};
use rusqlite::{Connection, Transaction};

impl CoordinationDomain<'_> {
    pub(super) fn stale_bot_proposals(
        &self,
        tx: &Transaction<'_>,
        bot_id: &str,
        new_config_version: Option<i64>,
        now: &str,
        now_ms: i64,
    ) -> CoordResult<Vec<String>> {
        let mut affected = Vec::new();
        for row in proposals::proposals_all(tx).map_err(db_err)? {
            if !matches!(row.prop.state.as_str(), PROP_OPEN | PROP_SELECTED) {
                continue;
            }
            if row.prop.bot_id.as_deref() != Some(bot_id) {
                continue;
            }
            if let Some(cv) = new_config_version {
                if row.prop.config_version == Some(cv) {
                    continue;
                }
            }
            let new_rev = row.prop.revision + 1;
            let seq = store::bump_seq(tx).map_err(db_err)?;
            proposals::proposal_update_state(
                tx,
                &row.prop.id,
                PROP_STALE,
                new_rev,
                now_ms,
                seq,
                now,
            )
            .map_err(db_err)?;
            emit_proposal(tx, &row.prop.id, new_rev, PROP_STALE, now)?;
            affected.push(row.prop.id);
        }
        Ok(affected)
    }

    pub(super) fn proposal_readable(&self, actor: &ActorContext, p: &CoordinationProposal) -> bool {
        self.facts.can_read_scope(actor, &p.scope_ref)
            && self
                .facts
                .object_visible(actor, "CoordinationProposal", &p.id)
    }

    pub(super) fn steps_ready_for_select(
        &self,
        actor: &ActorContext,
        p: &CoordinationProposal,
        steps: &[proposals::StepRow],
        now_ms: i64,
    ) -> CoordResult<()> {
        if p.uncertainty.is_some() {
            return Err(clarify(
                "提议仍含 uncertainty，须先澄清并重新提议，停在澄清。",
            ));
        }
        for row in steps {
            if now_ms >= row.expires_ms {
                return Err(clarify("步骤期限已到期，需重新预览。"));
            }
            let target = self
                .facts
                .target_fact(actor, &row.step.target_ref)
                .filter(|t| t.valid)
                .ok_or_else(|| clarify("步骤目标已不可核实，禁发。"))?;
            if target
                .version
                .as_deref()
                .is_none_or(|v| v.trim().is_empty())
            {
                return Err(clarify(
                    "步骤尚无具体产物/目标版本，不能凭受理回执填产物，禁发。",
                ));
            }
            for ir in &row.step.input_refs {
                match self.facts.input_ref_version(actor, ir) {
                    Some(f) if f.readable && !f.revoked && !f.version.trim().is_empty() => {}
                    _ => return Err(clarify("步骤输入引用已撤回、不可读或缺版本，禁发。")),
                }
            }
            let limit = self
                .facts
                .limit_fact(&row.step.limit_ref)
                .filter(|l| l.valid && l.remaining_attempts > 0 && l.chain_remaining_attempts > 0)
                .ok_or_else(|| clarify("步骤或全链额度不足/限额无效，禁发。"))?;
            let _ = limit;
            if !self.facts.return_scope_valid(&row.step.return_scope_ref) {
                return Err(clarify("交还范围已失效，禁发。"));
            }
        }
        Ok(())
    }

    pub fn select_coordination(
        &self,
        db: &Connection,
        actor: &ActorContext,
        now: &str,
        req: &SelectCoordination,
    ) -> CoordResult<SelectCoordinationResult> {
        let now_ms = now_millis(now)?;
        self.require_human(actor, "write")?;
        check_id(&req.proposal_id, "proposalId")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;
        let initial = proposals::proposal(db, &req.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if initial.prop.user_id != actor.user_id
            || !self.facts.can_read_scope(actor, &initial.prop.scope_ref)
        {
            return Err(hidden());
        }

        let params = fingerprint(req)?;
        let tx = self.begin_tx(db)?;
        match dedup_check::<SelectCoordinationResult>(
            &tx,
            actor,
            "SelectCoordination",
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

        let row = proposals::proposal(&tx, &req.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if row.prop.user_id != actor.user_id
            || !self.facts.can_read_scope(actor, &row.prop.scope_ref)
        {
            return Err(hidden());
        }
        if row.prop.revision != req.expected_revision {
            return Err(stale("建议 expectedRevision 已过期。"));
        }
        if !matches!(req.choice.as_str(), "select" | "withdraw") {
            return Err(invalid("choice 只能是 select 或 withdraw。"));
        }
        if matches!(row.prop.state.as_str(), PROP_STALE | PROP_WITHDRAWN) {
            return Err(invalid(
                "终态或已失效建议不可再变更；重新提议须使用新提议标识。",
            ));
        }

        if now_ms >= row.expires_ms || self.role_snapshot_stale(&tx, &row.prop, now_ms) {
            let next_rev = row.prop.revision + 1;
            let seq = store::bump_seq(&tx).map_err(db_err)?;
            proposals::proposal_update_state(
                &tx,
                &row.prop.id,
                PROP_STALE,
                next_rev,
                now_ms,
                seq,
                now,
            )
            .map_err(db_err)?;
            emit_proposal(&tx, &row.prop.id, next_rev, PROP_STALE, now)?;
            tx.commit().map_err(db_err)?;
            return Err(stale(
                "建议已过期或角色/配置快照失效，已原子转为 stale，请重新预览。",
            ));
        }

        let steps = proposals::steps_for_proposal(&tx, &row.prop.id).map_err(db_err)?;
        let next_state = match req.choice.as_str() {
            "select" => {
                if row.prop.state != PROP_OPEN {
                    return Err(invalid("只有 open 建议可转为 selected。"));
                }
                self.steps_ready_for_select(actor, &row.prop, &steps, now_ms)?;
                PROP_SELECTED
            }
            "withdraw" => PROP_WITHDRAWN,
            _ => unreachable!(),
        };

        let next_rev = row.prop.revision + 1;
        let seq = store::bump_seq(&tx).map_err(db_err)?;
        proposals::proposal_update_state(&tx, &row.prop.id, next_state, next_rev, now_ms, seq, now)
            .map_err(db_err)?;
        emit_proposal(&tx, &row.prop.id, next_rev, next_state, now)?;
        let updated = proposals::proposal(&tx, &row.prop.id)
            .map_err(db_err)?
            .ok_or_else(hidden)?
            .prop;
        let result = SelectCoordinationResult {
            proposal: updated,
            dispatched: false,
            replayed: false,
        };
        dedup_put(
            &tx,
            actor,
            "SelectCoordination",
            &req.request_id,
            &params,
            &result,
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }
}
