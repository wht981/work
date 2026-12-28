//! 按外读键核实检出，或只核对原 Run。两条路径互斥。
use super::access::{
    location_scope_query, require_repository_owner, require_source_owner, scope_verdict,
    AccessTarget,
};
use super::catalog::{fetch_location, fetch_source, require_verified_location};
use super::lookup::{request_key_check, Lookup};
use super::requests::{decode_result, frozen_value};
use super::{check_id, check_revision, db_err};
use crate::materials::{
    invalid, stale, Failure, GitObserveRequest, GitReadPort, GitRunPort, InspectOutcome,
    MaterialsDomain, PortResult, RunReply, RunState, ScopeAccessPort, STATE_REVOKED,
    STATE_UNAVAILABLE,
};
use handoff::api::files::{InspectGit, WorkLocation};
use rusqlite::{params, Connection};

// 本地已有 Run 不能借另一仓库、范围或账户去核对。域外原尝试仍由执行端口鉴权。
fn check_run_binding(
    db: &Connection,
    run_id: &str,
    actor: &str,
    account: &str,
    location: &WorkLocation,
) -> PortResult<()> {
    let mismatch: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM files_runs r LEFT JOIN files_plans p ON p.id=r.plan_id
         WHERE r.run_id=?1 AND (r.actor<>?2 OR r.account_id<>?3
           OR p.repository_id IS NOT ?4 OR p.scope_id IS NOT ?5
           OR (p.worktree_id IS NOT NULL AND p.worktree_id IS NOT ?6)))",
            params![
                run_id,
                actor,
                account,
                location.repository_id,
                location.scope_id,
                location.worktree_id
            ],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    if mismatch {
        return Err(Failure::Denied);
    }
    Ok(())
}

impl MaterialsDomain<'_> {
    pub fn inspect_git(
        &self,
        request_key: &str,
        req: &InspectGit,
        scope: &dyn ScopeAccessPort,
        git: Option<&dyn GitReadPort>,
        run: Option<&dyn GitRunPort>,
    ) -> PortResult<InspectOutcome> {
        let key = request_key_check(request_key)?;
        let frozen = frozen_value(req)?;
        let location_id = check_id(&req.location_id, "locationId")?;
        let scope_id = check_id(&req.scope_id, "scopeId")?;
        check_revision(req.location_revision, "locationRevision")?;
        if let Some(run_id) = &req.run_id {
            if check_id(run_id, "runId")? != *run_id {
                return invalid("原 Run 核对需要精确标识");
            }
        }
        let compare_ids: Vec<String> = match &req.compare_ids {
            Some(ids) => {
                if ids.len() > 2 {
                    return invalid("compareIds 至多两个");
                }
                let mut out = Vec::new();
                for id in ids {
                    let id = check_id(id, "compareId")?;
                    if !out.contains(&id) {
                        out.push(id);
                    }
                }
                out
            }
            None => Vec::new(),
        };
        let account_id = self.authorize(
            "InspectGit",
            "external_read",
            AccessTarget {
                scope_id: Some(&scope_id),
                object_id: Some(&location_id),
                ..Default::default()
            },
        )?;
        let lookup = Lookup::open(self, &key, &account_id, "InspectGit", &frozen)?;
        lookup.check_identity()?;
        let location = fetch_location(self.db, &location_id)?
            .ok_or_else(|| Failure::Missing("位置不存在".into()))?;
        require_source_owner(self.db, &location.source_id, &self.actor, &account_id)?;
        let source = fetch_source(self.db, &location.source_id)?
            .ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        match source.state.as_str() {
            STATE_REVOKED => return Err(Failure::Revoked),
            STATE_UNAVAILABLE => return Err(Failure::Unavailable("来源当前不可核实".into())),
            _ => {}
        }
        if location.revision != req.location_revision {
            return stale("位置修订已变化");
        }
        if location.scope_id != scope_id {
            return Err(Failure::Denied);
        }
        require_verified_location(self.db, &location.id)?;
        scope_verdict(scope, &location_scope_query(&location, &self.actor))?;
        if let Some(repo_id) = &location.repository_id {
            require_repository_owner(self.db, repo_id, &self.actor, &account_id)?;
        }
        if let Some(run_id) = &req.run_id {
            check_run_binding(self.db, run_id, &self.actor, &account_id, &location)?;
        }
        // B1：主体/权限/来源/位置/范围复核先于 F3 台账查重。
        if let Some(json) = lookup.cached()? {
            let cached = decode_result::<InspectOutcome>(&json)?;
            if let InspectOutcome::Run(state) = &cached {
                if req.run_id.as_ref() != Some(&state.run_id) {
                    return stale("历史回执与原 Run 不符");
                }
            }
            return Ok(cached);
        }
        if let Some(run_id) = &req.run_id {
            let port = run.ok_or_else(|| Failure::Unsupported("执行核对端口未提供".into()))?;
            lookup.claim(&location.source_id)?;
            let outcome: PortResult<InspectOutcome> = match port.reconcile(&self.actor, run_id) {
                Ok(
                    RunReply::Dispatched { run_id: id, .. }
                    | RunReply::Unknown { run_id: Some(id) },
                ) if &id != run_id => stale("回执与原 Run 不符"),
                Ok(RunReply::Dispatched {
                    run_id: id,
                    receipt,
                }) => {
                    let state = if receipt.as_ref().is_some_and(|s| !s.trim().is_empty()) {
                        "verified"
                    } else {
                        "dispatched"
                    };
                    Ok(InspectOutcome::Run(RunState {
                        run_id: id,
                        state: state.to_string(),
                        receipt,
                    }))
                }
                Ok(RunReply::NeedsApproval) => Err(Failure::Missing("批准记录无法核实".into())),
                Ok(RunReply::Rejected(_)) => Err(Failure::Denied),
                Ok(RunReply::Unknown { run_id: id }) => Ok(InspectOutcome::Run(RunState {
                    run_id: id.unwrap_or_else(|| run_id.clone()),
                    state: "unknown".to_string(),
                    receipt: None,
                })),
                Err(e) => Err(e),
            };
            let guard_query = location_scope_query(&location, &self.actor);
            lookup.finish_checked(
                &location.source_id,
                &location_id,
                scope,
                &guard_query,
                &outcome,
            )?;
            return outcome;
        }
        if location.repository_id.is_none() || location.worktree_id.is_none() {
            return Err(Failure::Unsupported("位置未绑定检出，Git 不可用".into()));
        }
        let port = git.ok_or_else(|| Failure::Unsupported("Git 读取端口未提供".into()))?;
        lookup.claim(&location.source_id)?;
        let reply = port.observe(&GitObserveRequest {
            actor: self.actor.clone(),
            location_id: location.id.clone(),
            directory_id: location.directory_id.clone(),
            scope_id: scope_id.clone(),
            compare_ids: compare_ids.clone(),
            run_id: None,
        });
        let outcome = match reply {
            Err(e) => Err(e),
            Ok(obs) => self.finish_inspect_git(&lookup, &location, scope, &compare_ids, obs),
        };
        if let Err(e) = &outcome {
            let stored: PortResult<InspectOutcome> = Err(e.clone());
            let guard_query = location_scope_query(&location, &self.actor);
            lookup.finish_checked(
                &location.source_id,
                &location_id,
                scope,
                &guard_query,
                &stored,
            )?;
        }
        outcome
    }
}
