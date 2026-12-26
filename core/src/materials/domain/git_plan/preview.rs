//! PreviewGit 只根据已授权的本地事实冻结计划，不申请执行或刷新 Git。
use super::super::access::{require_repository_active, require_repository_owner, AccessTarget};
use super::super::git_read::{fetch_repository, fetch_worktree, WorktreeRow};
use super::super::{begin, check_id, db_err};
use super::{
    create, dedup_strings, deletion_risks, find_branch, removal_risks, worktree_dir_exists,
};
use crate::materials::{invalid, stale, store, Failure, MaterialsDomain, PortResult};
use handoff::api::files::{Commit, GitPlan, PreviewGit};
use rusqlite::{params, Connection, OptionalExtension};

const PREVIEW_TTL_SECS: i64 = 300;

impl MaterialsDomain<'_> {
    pub fn preview_git(&self, req: &PreviewGit) -> PortResult<GitPlan> {
        let operation = check_id(&req.operation, "operation")?;
        let repository_id = check_id(&req.repository_id, "repositoryId")?;
        let target_id = check_id(&req.target_id, "targetId")?;
        let scope_id = check_id(&req.scope_id, "scopeId")?;
        if let Some(v) = &req.base_id {
            check_id(v, "baseId")?;
        }
        if let Some(v) = &req.branch_id {
            check_id(v, "branchId")?;
        }
        if let Some(v) = &req.remote_id {
            check_id(v, "remoteId")?;
        }
        if !matches!(
            operation.as_str(),
            "create" | "switch" | "commit" | "deleteBranch" | "fetch" | "pull" | "push" | "remove"
        ) {
            return invalid("未知 Git 操作意图");
        }
        let account_id = self.authorize(
            "PreviewGit",
            "read",
            AccessTarget {
                scope_id: Some(&scope_id),
                object_id: Some(&repository_id),
                ..Default::default()
            },
        )?;
        let tx = begin(self.db)?;
        let repo = fetch_repository(&tx, &repository_id)?
            .ok_or_else(|| Failure::Missing("仓库不存在".into()))?;
        require_repository_owner(self.db, &repo.id, &self.actor, &account_id)?;
        require_repository_active(self.db, &repo.id)?;
        let base_commit = match &req.base_id {
            Some(value) => Some(
                find_commit(self.db, &repo.id, value.trim())?
                    .ok_or_else(|| Failure::Missing("基准提交未登记".into()))?,
            ),
            None => None,
        };
        let branch = match &req.branch_id {
            Some(value) => find_branch(self.db, &repo.id, value.trim())?,
            None => None,
        };
        let mut risks = Vec::new();
        let mut branch_id = branch
            .as_ref()
            .map(|b| b.id.clone())
            .or_else(|| req.branch_id.as_ref().map(|v| v.trim().to_string()));
        let base_id = base_commit.map(|c| c.id);
        // 保持各操作的校验次序。例如 switch 先查工作树，push 先查远端与分支。
        let checkout = match operation.as_str() {
            "create" => {
                if base_id.is_none() {
                    return Err(Failure::Missing("create 需要 baseId".into()));
                }
                let name = req
                    .branch_id
                    .as_deref()
                    .ok_or_else(|| Failure::Missing("create 需要 branchId".into()))?;
                create::check_intent(&req.target_id, name, req.remote_id.as_deref())?;
                create::origin(&tx, &repo, &scope_id)?;
                let occupied_path = worktree_dir_exists(self.db, &repo.id, &target_id)?;
                risks = creation_risks(branch.is_some(), occupied_path);
                None
            }
            "switch" => {
                let wt = preview_worktree(self.db, &repo.id, &target_id)?;
                if req.branch_id.is_none() && req.base_id.is_none() {
                    return Err(Failure::Missing("switch 需要 branchId 或 baseId".into()));
                }
                if req.branch_id.is_some() && branch.is_none() {
                    return Err(Failure::Missing("目标分支不存在".into()));
                }
                Some(wt)
            }
            "commit" => {
                let wt = preview_worktree(self.db, &repo.id, &target_id)?;
                if base_id.is_none() {
                    return Err(Failure::Missing("commit 需要 baseId".into()));
                }
                branch_id = wt.worktree.branch_id.clone();
                Some(wt)
            }
            "deleteBranch" => {
                let target = branch
                    .as_ref()
                    .ok_or_else(|| Failure::Missing("deleteBranch 需要已登记 branchId".into()))?;
                deletion_risks(self.db, &target.id, &mut risks)?;
                None
            }
            "fetch" => {
                if req.remote_id.is_none() {
                    return Err(Failure::Missing("fetch 需要 remoteId".into()));
                }
                None
            }
            "pull" | "push" => {
                if req.remote_id.is_none() {
                    return Err(Failure::Missing(format!("{operation} 需要 remoteId")));
                }
                if branch.is_none() {
                    return Err(Failure::Missing(format!("{operation} 需要已登记 branchId")));
                }
                Some(preview_worktree(self.db, &repo.id, &target_id)?)
            }
            "remove" => Some(preview_worktree(self.db, &repo.id, &target_id)?),
            _ => unreachable!(),
        };
        let (worktree_id, worktree_revision) = match checkout {
            Some(wt) => {
                risks.extend(wt.worktree.risks.iter().cloned());
                risks.extend(wt.unknown);
                if operation == "remove" {
                    removal_risks(&wt.worktree, &mut risks);
                }
                (Some(wt.worktree.id), Some(wt.worktree.revision))
            }
            None => (None, None),
        };
        dedup_strings(&mut risks);
        let risks_json = serde_json::to_string(&risks)
            .map_err(|_| Failure::Invalid("风险列表无法序列化".into()))?;
        let now = store::now_epoch();
        let expires_at = store::rfc3339(now + PREVIEW_TTL_SECS);
        let id = store::next_id(&tx, "plan").map_err(db_err)?;
        tx.execute(
            "INSERT INTO files_plans(id,revision,operation,repository_id,repository_revision,
                target_id,scope_id,worktree_id,worktree_revision,branch_id,base_id,remote_id,
                risks,expires_at)
             VALUES(?1,1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![
                id,
                operation,
                repo.id,
                repo.revision,
                target_id,
                scope_id,
                worktree_id,
                worktree_revision,
                branch_id,
                base_id,
                req.remote_id,
                risks_json,
                expires_at
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(GitPlan {
            id,
            revision: 1,
            operation,
            repository_id: repo.id,
            repository_revision: repo.revision,
            target_id,
            scope_id,
            worktree_id,
            worktree_revision,
            branch_id,
            base_id,
            remote_id: req.remote_id.clone(),
            risks,
            expires_at,
        })
    }
}

// 只决定新建预览的提示顺序。提交时已有风险原样阻止，空计划才重新查占用。
fn creation_risks(occupied_branch: bool, occupied_path: bool) -> Vec<String> {
    let mut risks = Vec::new();
    if occupied_branch {
        risks.push("occupied_branch".into());
    }
    if occupied_path {
        risks.push("occupied_path".into());
    }
    risks
}

fn preview_worktree(
    db: &Connection,
    repository_id: &str,
    target_id: &str,
) -> PortResult<WorktreeRow> {
    let wt = fetch_worktree(db, target_id)?
        .ok_or_else(|| Failure::Missing("目标工作树不存在".into()))?;
    if wt.worktree.repository_id != repository_id {
        return stale("工作树不属于该仓库");
    }
    Ok(wt)
}

fn find_commit(db: &Connection, repository_id: &str, key: &str) -> PortResult<Option<Commit>> {
    db.query_row(
        "SELECT id,repository_id,object_id FROM files_commits
         WHERE repository_id=?1 AND (id=?2 OR object_id=?2) ORDER BY id LIMIT 1",
        params![repository_id, key],
        |r| {
            Ok(Commit {
                id: r.get(0)?,
                repository_id: r.get(1)?,
                object_id: r.get(2)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}
