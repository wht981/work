//! 核对在途观测，仓库修订、工作树、事件和查询结果同事务写入。
use super::access::{
    location_scope_query, require_repository_active, require_repository_owner,
    require_source_owner, scope_verdict, AccessTarget,
};
use super::catalog::{fetch_location, fetch_source, require_verified_location};
use super::checkout::{ensure_branch, ensure_commit};
use super::events::emit_event;
use super::git_read::{fetch_repository, fetch_worktree};
use super::lookup::Lookup;
use super::{begin, db_err};
use crate::materials::{
    stale, store, Failure, GitObservation, GitObservationView, InspectOutcome, MaterialsDomain,
    PortResult, ScopeAccessPort, STATE_REVOKED, STATE_UNAVAILABLE,
};
use handoff::api::files::{Branch, Commit, Repository, WorkLocation, Worktree};
use rusqlite::params;
use serde_json::json;

impl MaterialsDomain<'_> {
    pub(super) fn finish_inspect_git(
        &self,
        lookup: &Lookup<'_>,
        location: &WorkLocation,
        scope: &dyn ScopeAccessPort,
        compare_ids: &[String],
        obs: GitObservation,
    ) -> PortResult<InspectOutcome> {
        let account_id = lookup.account_id;
        let expected_repo = location
            .repository_id
            .clone()
            .ok_or_else(|| Failure::Unsupported("位置未绑定仓库".into()))?;
        let expected_wt = location
            .worktree_id
            .clone()
            .ok_or_else(|| Failure::Unsupported("位置未绑定工作树".into()))?;
        if obs.host_id != location.host_id || obs.root_id != location.root_id {
            return stale("Git 观察的主机或根与位置不符");
        }
        if obs.repository_id != expected_repo {
            return stale("仓库身份已变化");
        }
        if obs.worktree.worktree_id != expected_wt {
            return stale("工作树身份已变化");
        }
        if obs.worktree.directory_id != location.directory_id {
            return stale("工作树目录与位置不符");
        }
        // 比较版本必须按提交对象标识核对，不能把浮动分支名当不可变版本。
        for compare in compare_ids {
            let is_commit = obs.commits.iter().any(|c| &c.object_id == compare)
                || obs.worktree.head.as_deref() == Some(compare.as_str());
            if !is_commit {
                return Err(Failure::Missing(format!(
                    "比较版本 {compare} 不是已观察到的提交对象"
                )));
            }
        }
        let current_account = self.authorize(
            "InspectGit",
            "external_read",
            AccessTarget {
                source_id: Some(&location.source_id),
                scope_id: Some(&location.scope_id),
                object_id: Some(&location.id),
                ..Default::default()
            },
        )?;
        if current_account != account_id {
            return Err(Failure::Denied);
        }
        require_source_owner(self.db, &location.source_id, &self.actor, account_id)?;
        let fresh_source = fetch_source(self.db, &location.source_id)?
            .ok_or_else(|| Failure::Unavailable("来源当前不可核实".into()))?;
        match fresh_source.state.as_str() {
            STATE_REVOKED => return Err(Failure::Revoked),
            STATE_UNAVAILABLE => return Err(Failure::Unavailable("来源当前不可核实".into())),
            _ => {}
        }
        if fresh_source.revision != location.source_revision {
            return stale("来源修订在观察期间已变化");
        }
        require_repository_owner(self.db, &expected_repo, &self.actor, account_id)?;
        require_repository_active(self.db, &expected_repo)?;
        let location_now = fetch_location(self.db, &location.id)?;
        match location_now {
            Some(l) if l.revision == location.revision => {
                require_verified_location(self.db, &location.id)?;
            }
            Some(_) => return stale("位置在观察期间已变化"),
            None => return Err(Failure::Missing("位置不存在".into())),
        }
        scope_verdict(scope, &location_scope_query(location, &self.actor))?;
        let now = store::rfc3339(store::now_epoch());
        let tx = begin(self.db)?;
        let repo = fetch_repository(&tx, &expected_repo)?
            .ok_or_else(|| Failure::Missing("仓库不存在".into()))?;
        if repo.host_id != obs.host_id || repo.root_id != obs.root_id {
            return stale("仓库主机或根与观察不符");
        }
        let existing_branches: Vec<Branch> = {
            let mut stmt = tx
                .prepare(
                    "SELECT id,repository_id,name,tip_id,revision FROM files_branches
                     WHERE repository_id=?1",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map([&repo.id], |r| {
                    Ok(Branch {
                        id: r.get(0)?,
                        repository_id: r.get(1)?,
                        name: r.get(2)?,
                        tip_id: r.get(3)?,
                        revision: r.get(4)?,
                    })
                })
                .map_err(db_err)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(db_err)?);
            }
            out
        };
        let existing_commits: Vec<String> = {
            let mut stmt = tx
                .prepare("SELECT object_id FROM files_commits WHERE repository_id=?1")
                .map_err(db_err)?;
            let rows = stmt
                .query_map([&repo.id], |r| r.get::<_, String>(0))
                .map_err(db_err)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(db_err)?);
            }
            out
        };
        let mut repo_changed = false;

        let mut observed_branches: Vec<Branch> = Vec::new();
        for fact in &obs.branches {
            let old_tip = existing_branches
                .iter()
                .find(|b| b.name == fact.name)
                .and_then(|b| b.tip_id.clone());
            if !existing_branches.iter().any(|b| b.name == fact.name) {
                repo_changed = true;
            }
            let branch = ensure_branch(&tx, &repo.id, &fact.name, fact.tip.as_deref())?;
            if old_tip != branch.tip_id {
                repo_changed = true;
            }
            observed_branches.push(branch);
        }
        let branch_id = match &obs.worktree.branch {
            Some(name) => {
                let tip = obs
                    .branches
                    .iter()
                    .find(|b| &b.name == name)
                    .and_then(|b| b.tip.as_deref());
                let old_tip = existing_branches
                    .iter()
                    .find(|b| &b.name == name)
                    .and_then(|b| b.tip_id.clone());
                if !existing_branches.iter().any(|b| &b.name == name) {
                    repo_changed = true;
                }
                let branch = ensure_branch(&tx, &repo.id, name, tip)?;
                if old_tip != branch.tip_id {
                    repo_changed = true;
                }
                if !observed_branches.iter().any(|b| b.id == branch.id) {
                    observed_branches.push(branch.clone());
                }
                Some(branch.id)
            }
            None => None,
        };
        let head_commit = match &obs.worktree.head {
            Some(object_id) => Some(ensure_commit(&tx, &repo.id, object_id)?),
            None => None,
        };
        let head_id = head_commit.as_ref().map(|c| c.id.clone());
        if let Some(object_id) = &obs.worktree.head {
            if !existing_commits.contains(object_id) {
                repo_changed = true;
            }
        }

        let mut observed_commits: Vec<Commit> = Vec::new();
        for fact in &obs.commits {
            if !existing_commits.contains(&fact.object_id) {
                repo_changed = true;
            }
            let commit = ensure_commit(&tx, &repo.id, &fact.object_id)?;
            if !observed_commits.iter().any(|c| c.id == commit.id) {
                observed_commits.push(commit);
            }
        }
        if let Some(head) = &head_commit {
            if !observed_commits.iter().any(|c| c.id == head.id) {
                observed_commits.push(head.clone());
            }
        }
        let risks_json = serde_json::to_string(&obs.worktree.risks)
            .map_err(|_| Failure::Invalid("风险列表无法序列化".into()))?;
        let unknown_json = serde_json::to_string(&obs.unknown)
            .map_err(|_| Failure::Invalid("未知列表无法序列化".into()))?;
        let existing = fetch_worktree(&tx, &expected_wt)?;
        let worktree = match existing {
            Some(row) => {
                let old = row.worktree;
                let changed = old.directory_id != obs.worktree.directory_id
                    || old.registration_id != obs.worktree.registration_id
                    || old.primary != obs.worktree.primary
                    || old.manager != obs.worktree.manager
                    || old.harness_id != obs.worktree.harness_id
                    || old.creation_run_id != obs.worktree.creation_run_id
                    || old.branch_id != branch_id
                    || old.head_id != head_id
                    || old.content_id != obs.worktree.content_id
                    || old.risks != obs.worktree.risks
                    || row.unknown != obs.unknown;
                if changed {
                    repo_changed = true;
                    let revision = old.revision + 1;
                    tx.execute(
                        "UPDATE files_worktrees SET directory_id=?1,registration_id=?2,
                            revision=?3,\"primary\"=?4,manager=?5,harness_id=?6,creation_run_id=?7,
                            branch_id=?8,head_id=?9,content_id=?10,risks=?11,unknown=?12,
                            checked_at=?13 WHERE id=?14",
                        params![
                            obs.worktree.directory_id,
                            obs.worktree.registration_id,
                            revision,
                            obs.worktree.primary as i64,
                            obs.worktree.manager,
                            obs.worktree.harness_id,
                            obs.worktree.creation_run_id,
                            branch_id,
                            head_id,
                            obs.worktree.content_id,
                            risks_json,
                            unknown_json,
                            now,
                            old.id
                        ],
                    )
                    .map_err(db_err)?;
                    Worktree {
                        directory_id: obs.worktree.directory_id,
                        registration_id: obs.worktree.registration_id,
                        revision,
                        primary: obs.worktree.primary,
                        manager: obs.worktree.manager,
                        harness_id: obs.worktree.harness_id,
                        creation_run_id: obs.worktree.creation_run_id,
                        branch_id,
                        head_id,
                        content_id: obs.worktree.content_id,
                        risks: obs.worktree.risks,
                        checked_at: now.clone(),
                        ..old
                    }
                } else {
                    old
                }
            }
            None => {
                repo_changed = true;
                let worktree = Worktree {
                    id: obs.worktree.worktree_id,
                    repository_id: repo.id.clone(),
                    directory_id: obs.worktree.directory_id,
                    registration_id: obs.worktree.registration_id,
                    revision: 1,
                    primary: obs.worktree.primary,
                    manager: obs.worktree.manager,
                    harness_id: obs.worktree.harness_id,
                    creation_run_id: obs.worktree.creation_run_id,
                    branch_id,
                    head_id,
                    content_id: obs.worktree.content_id,
                    risks: obs.worktree.risks,
                    checked_at: now.clone(),
                };
                tx.execute(
                    "INSERT INTO files_worktrees(id,repository_id,directory_id,registration_id,
                        revision,\"primary\",manager,harness_id,creation_run_id,branch_id,head_id,
                        content_id,risks,unknown,checked_at)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
                    params![
                        worktree.id,
                        worktree.repository_id,
                        worktree.directory_id,
                        worktree.registration_id,
                        worktree.revision,
                        worktree.primary as i64,
                        worktree.manager,
                        worktree.harness_id,
                        worktree.creation_run_id,
                        worktree.branch_id,
                        worktree.head_id,
                        worktree.content_id,
                        risks_json,
                        unknown_json,
                        worktree.checked_at
                    ],
                )
                .map_err(db_err)?;
                worktree
            }
        };
        // 无变化的复核不升仓库修订，也不发 GitObserved（不使已冻结计划失效）。
        let repository = if repo_changed {
            let revision = repo.revision + 1;
            tx.execute(
                "UPDATE files_repositories SET revision=?1 WHERE id=?2",
                params![revision, repo.id],
            )
            .map_err(db_err)?;
            Repository {
                id: repo.id.clone(),
                host_id: repo.host_id.clone(),
                root_id: repo.root_id.clone(),
                revision,
            }
        } else {
            repo.clone()
        };
        if repo_changed {
            let mut payload = json!({
                "repositoryId": repository.id,
                "revision": repository.revision,
                "at": now,
            });
            payload["worktreeId"] = json!(worktree.id);
            emit_event(
                &tx,
                "GitObserved",
                &repository.id,
                repository.revision,
                payload,
            )?;
        }
        let view = GitObservationView {
            repository: repository.clone(),
            worktree: worktree.clone(),
            branches: observed_branches,
            commits: observed_commits,
            staged: obs.staged,
            unstaged: obs.unstaged,
            untracked: obs.untracked,
            unknown: obs.unknown,
        };
        let outcome = Ok(InspectOutcome::Observed(view));
        lookup.finish_tx(&tx, &outcome)?;
        tx.commit().map_err(db_err)?;
        outcome
    }
}
