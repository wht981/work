use super::{
    check_id, check_nonnegative, dedup_check, dedup_put, emit_proposal, fingerprint, now_millis,
    Dedup,
};
use crate::coordination::store::{journal, proposals};
use crate::coordination::time::iso8601_millis;
use crate::coordination::{
    clarify, db_err, hidden, invalid, stale, store, ActorContext, CoordResult, CoordinationDomain,
    SelectCoordinationResult, PROP_OPEN, PROP_SELECTED, PROP_STALE, PROP_WITHDRAWN,
};
use handoff::api::coordination::{CoordinationProposal, SelectCoordination};
use rusqlite::{Connection, Transaction};

fn readable_input_version(f: &crate::coordination::InputRefFact) -> bool {
    f.readable && !f.revoked && !f.version.trim().is_empty()
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct StepVersions {
    pub target: String,
    pub inputs: Vec<(String, String)>,
}

// Old replies may still be viewed subject to current access. Consumption
// requires the recorded step versions and an independent live grant.
#[derive(serde::Serialize, serde::Deserialize)]
struct SelectionReceipt {
    #[serde(flatten)]
    result: SelectCoordinationResult,
    versions: std::collections::BTreeMap<String, StepVersions>,
    #[serde(default)]
    sources: Vec<(String, String)>,
}

pub(super) fn confirmed_versions(
    db: &Connection,
    actor: &ActorContext,
    proposal: &CoordinationProposal,
    step: &str,
    confirmation: &str,
) -> CoordResult<StepVersions> {
    let missing = || stale("选择时的原始版本无法核实，请重新预览。");
    let saved = journal::request(db, confirmation)
        .map_err(db_err)?
        .ok_or_else(missing)?;
    if saved.action != "SelectCoordination" || saved.principal_key != super::principal_key(actor) {
        return Err(hidden());
    }
    let original = SelectCoordination {
        request_id: confirmation.to_owned(),
        proposal_id: proposal.id.clone(),
        expected_revision: proposal.revision.checked_sub(1).ok_or_else(missing)?,
        choice: "select".into(),
    };
    if proposal.state != PROP_SELECTED || saved.params != fingerprint(&original)? {
        return Err(missing());
    }
    let mut receipt: SelectionReceipt =
        serde_json::from_str(&saved.result_json).map_err(|_| missing())?;
    if receipt.result.proposal != *proposal || receipt.result.dispatched || receipt.result.replayed
    {
        return Err(missing());
    }
    receipt.versions.remove(step).ok_or_else(missing)
}

impl CoordinationDomain<'_> {
    pub(super) fn require_current_human(
        &self,
        actor: &ActorContext,
        permission: &str,
        now_ms: i64,
    ) -> CoordResult<()> {
        self.require_human(actor, permission)?;
        // This host fact checks just the human session (identity, positive
        // revision and strict expiry). Operation permissions stay separate.
        if !self.facts.bot_management_grant_valid(actor, now_ms) {
            return Err(hidden());
        }
        Ok(())
    }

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

    /// Check the full stored inputs, including those trimmed from a view.
    /// A replayed selection is never a substitute for this current snapshot.
    pub(super) fn step_versions(
        &self,
        actor: &ActorContext,
        p: &CoordinationProposal,
        row: &proposals::StepRow,
        now_ms: i64,
    ) -> CoordResult<StepVersions> {
        let versions = self.current_step_versions(actor, p, row, now_ms)?;
        self.facts
            .limit_fact(&row.step.limit_ref)
            .filter(|l| l.valid && l.remaining_attempts > 0 && l.chain_remaining_attempts > 0)
            .ok_or_else(|| clarify("步骤或全链额度不足/限额无效，禁发。"))?;
        Ok(versions)
    }

    // After registration the attempt may have consumed the very last credit.
    fn current_step_versions(
        &self,
        actor: &ActorContext,
        p: &CoordinationProposal,
        row: &proposals::StepRow,
        now_ms: i64,
    ) -> CoordResult<StepVersions> {
        if p.uncertainty.is_some() {
            return Err(clarify(
                "提议仍含 uncertainty，须先澄清并重新提议，停在澄清。",
            ));
        }

        if now_ms >= row.expires_ms {
            return Err(clarify("步骤期限已到期，需重新预览。"));
        }
        let target = self
            .facts
            .target_fact(actor, &row.step.target_ref)
            .filter(|t| t.valid)
            .ok_or_else(|| clarify("步骤目标已不可核实，禁发。"))?;
        let version = target
            .version
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| clarify("步骤尚无具体产物/目标版本，不能凭受理回执填产物，禁发。"))?;
        let mut inputs = Vec::new();
        for ir in &row.step.input_refs {
            match self.facts.input_ref_version(actor, ir) {
                Some(f) if readable_input_version(&f) => inputs.push((ir.clone(), f.version)),
                _ => return Err(clarify("步骤输入引用已撤回、不可读或缺版本，禁发。")),
            }
        }
        if !self.facts.return_scope_valid(&row.step.return_scope_ref) {
            return Err(clarify("交还范围已失效，禁发。"));
        }
        Ok(StepVersions {
            target: version,
            inputs,
        })
    }

    fn selected_sources(
        &self,
        actor: &ActorContext,
        p: &CoordinationProposal,
    ) -> CoordResult<Vec<(String, String)>> {
        if !p.id.starts_with("prop-director-") {
            return Ok(Vec::new());
        }
        p.evidence_refs
            .iter()
            .map(|id| {
                let fact = self
                    .facts
                    .input_ref_version(actor, id)
                    .filter(readable_input_version)
                    .filter(|_| self.facts.evidence_readable(actor, id))
                    .ok_or_else(hidden)?;
                Ok((id.clone(), fact.version))
            })
            .collect()
    }

    fn check_choice_access(
        &self,
        tx: &Transaction<'_>,
        actor: &ActorContext,
        p: &CoordinationProposal,
        now_ms: i64,
    ) -> CoordResult<()> {
        if !actor.has("read")
            || !self.facts.can_write_scope(actor, &p.scope_ref)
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
        if p.id.starts_with("prop-director-") {
            // Only the original proposal can identify which evidence is a
            // message and recheck its Chat membership in this transaction.
            let config = store::bots::config(
                tx,
                p.bot_id.as_deref().ok_or_else(hidden)?,
                p.config_version.ok_or_else(hidden)?,
            )
            .map_err(db_err)?
            .ok_or_else(hidden)?;
            let tools = config.tools.iter().map(String::as_str).collect::<Vec<_>>();
            self.validate_director_selection(tx, actor, &iso8601_millis(now_ms), p, &tools)?;
        }
        Ok(())
    }

    // Both single-task admission and worker reservations compare live facts
    // with the same original selection. A spent attempt has no second debit.
    pub(super) fn verified_step_versions(
        &self,
        tx: &Transaction<'_>,
        actor: &ActorContext,
        (proposal, row): (&CoordinationProposal, &proposals::StepRow),
        confirmation: &str,
        now_ms: i64,
        registered: bool,
    ) -> CoordResult<StepVersions> {
        let confirmed = confirmed_versions(tx, actor, proposal, &row.step.id, confirmation)?;
        self.check_selection_sources(tx, actor, proposal, confirmation, now_ms)?;
        let current = if registered {
            self.current_step_versions(actor, proposal, row, now_ms)?
        } else {
            self.step_versions(actor, proposal, row, now_ms)?
        };
        if current != confirmed {
            return Err(stale("当前目标或输入版本与确认项不符。"));
        }
        Ok(confirmed)
    }

    fn check_selection_sources(
        &self,
        tx: &Transaction<'_>,
        actor: &ActorContext,
        p: &CoordinationProposal,
        confirmation: &str,
        now_ms: i64,
    ) -> CoordResult<()> {
        self.check_choice_access(tx, actor, p, now_ms)?;
        if p.id.starts_with("prop-director-") {
            let saved = journal::request(tx, confirmation)
                .map_err(db_err)?
                .ok_or_else(hidden)?;
            let receipt: SelectionReceipt =
                serde_json::from_str(&saved.result_json).map_err(db_err)?;
            if receipt.result.proposal != *p
                || receipt.sources != self.selected_sources(actor, p)?
            {
                return Err(stale("提案依据已变化，请重新选择。"));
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
        self.require_current_human(actor, "write", now_ms)?;
        check_id(&req.proposal_id, "proposalId")?;
        check_nonnegative(req.expected_revision, "expectedRevision")?;
        // A saved choice records a decision, not permission to read it later.
        let tx = self.begin_tx(db)?;
        let row = proposals::proposal(&tx, &req.proposal_id)
            .map_err(db_err)?
            .ok_or_else(hidden)?;
        if row.prop.user_id != actor.user_id || !self.proposal_readable(actor, &row.prop) {
            return Err(hidden());
        }

        let params = fingerprint(req)?;
        match dedup_check::<SelectCoordinationResult>(
            &tx,
            actor,
            "SelectCoordination",
            &req.request_id,
            &params,
        )? {
            Dedup::Replay(mut r) => {
                if req.choice == "select" || row.prop.id.starts_with("prop-director-") {
                    self.check_selection_sources(&tx, actor, &row.prop, &req.request_id, now_ms)?;
                }
                r.replayed = true;
                tx.commit().map_err(db_err)?;
                return Ok(r);
            }
            Dedup::None => {}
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
        let mut versions = std::collections::BTreeMap::new();
        let mut sources = Vec::new();
        let next_state = match req.choice.as_str() {
            "select" => {
                if row.prop.state != PROP_OPEN {
                    return Err(invalid("只有 open 建议可转为 selected。"));
                }
                if row.prop.uncertainty.is_some() {
                    return Err(clarify("提议仍待澄清。"));
                }
                self.check_choice_access(&tx, actor, &row.prop, now_ms)?;
                sources = self.selected_sources(actor, &row.prop)?;
                for step in &steps {
                    let snapshot = self.step_versions(actor, &row.prop, step, now_ms)?;
                    versions.insert(step.step.id.clone(), snapshot);
                }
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
            &SelectionReceipt {
                result: result.clone(),
                versions,
                sources,
            },
            now,
        )?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }
}

// Host-facing adapters retain the Core connection. The same domain methods
// are also used by hosts that already own the transaction boundary.
impl<P, W> crate::Core<P, W> {
    pub fn coordination_propose(
        &self,
        domain: &CoordinationDomain<'_>,
        actor: &ActorContext,
        now: &str,
        req: &handoff::api::coordination::ProposeCoordination,
    ) -> CoordResult<crate::coordination::ProposeCoordinationResult> {
        domain.propose_coordination(&self.db, actor, now, req)
    }

    pub fn coordination_select(
        &self,
        domain: &CoordinationDomain<'_>,
        actor: &ActorContext,
        now: &str,
        req: &SelectCoordination,
    ) -> CoordResult<SelectCoordinationResult> {
        domain.select_coordination(&self.db, actor, now, req)
    }
}
