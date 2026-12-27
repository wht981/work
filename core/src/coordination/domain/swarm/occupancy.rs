use super::*;
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Occupied {
    workers: HashSet<String>,
    sessions: HashSet<String>,
    grants: HashSet<String>,
}

impl Occupied {
    pub(super) fn contains(&self, worker: &Worker) -> bool {
        self.workers.contains(&worker.bot_id) || self.sessions.contains(&worker.session_id)
    }

    pub(super) fn check_grant(&self, grant: &str) -> CoordResult<()> {
        if self.grants.contains(grant) {
            return Err(busy("执行许可已绑定原步骤。"));
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Unknown,
    Running,
    Succeeded,
    Failed,
    Interrupted,
    NotSent,
}

impl Claim {
    /// Read the authoritative local Run, never a callback's self-reported
    /// status. Absence, conflicting identity and stop requests all hold a slot.
    pub(crate) fn status(
        &self,
        db: &Connection,
        exec: &dyn ExecutionCoordinationPort,
    ) -> CoordResult<Status> {
        let Some(id) = links::child_for_step(db, &self.selected.step_id).map_err(db_err)? else {
            return Ok(Status::Unknown);
        };
        let Some(link) = links::step_run(db, &id).map_err(db_err)? else {
            return Ok(Status::Unknown);
        };
        let Some(run) = exec.run(&id) else {
            return Ok(Status::Unknown);
        };
        if run.id != id
            || link.proposal_id != self.selected.proposal_id
            || link.parent_run_id.as_deref() != self.parent()
            || run.parent_run_id.as_deref() != self.parent()
            || !self.matches_child(&run)
        {
            return Ok(Status::Unknown);
        }
        Ok(match run.state.as_str() {
            "accepted" => Status::Running,
            "succeeded" => Status::Succeeded,
            "failed" => Status::Failed,
            "interrupted" => Status::Interrupted,
            "not_sent" => Status::NotSent,
            _ => Status::Unknown,
        })
    }
}

/// The caller owns an IMMEDIATE transaction. No execution write, network
/// lookup or grant spend is allowed during this check.
pub(super) fn check(
    tx: &Transaction<'_>,
    ready: &Ready,
    exec: &dyn ExecutionCoordinationPort,
) -> CoordResult<Occupied> {
    let selection = &ready.selected;
    if links::child_for_step(tx, &selection.step_id)
        .map_err(db_err)?
        .is_some()
        || reservation(tx, &selection.step_id)?.is_some()
    {
        return Err(busy("此步骤已有占用或历史 Run，禁止再次分配。"));
    }
    let mut used = Occupied::default();
    let mut running = 0;
    for id in links::reserved_steps(tx, RESERVE).map_err(db_err)? {
        let step = id
            .strip_prefix("swarm:")
            .ok_or_else(|| uncertain("占用标识不可核实。"))?;
        let claim = reservation(tx, step)?.ok_or_else(|| uncertain("占用记录缺失。"))?;
        used.grants.insert(claim.grant_id.clone());
        if matches!(claim.status(tx, exec)?, Status::Unknown | Status::Running) {
            if claim.selected.proposal_id == selection.proposal_id {
                running += 1;
            }
            used.workers.insert(claim.bot_id);
            used.sessions.insert(claim.session_id);
        }
    }
    if running >= ready.parallelism {
        return Err(busy("提案并发已满，未知尝试仍占用名额。"));
    }
    Ok(used)
}
