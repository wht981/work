//! 仅允许在已核实的检出旁申请一个新分支和空槽位。这里不触碰文件或 Git。
use super::super::db_err;
use super::super::git_read::{fetch_branch, fetch_worktree};
use super::super::location::{contained_absolute, valid_relative_candidate};
use crate::materials::{invalid, stale, DirFact, Failure, GitObservation, PortResult};
use handoff::api::files::{GitPlan, Repository, Worktree};
use rusqlite::{params, Connection};

pub(super) fn check_intent(target: &str, branch: &str, remote: Option<&str>) -> PortResult<()> {
    if target != target.trim()
        || !valid_relative_candidate(target)
        || target.contains('\\')
        || target
            .split('/')
            .any(|s| s.is_empty() || s == "." || s.eq_ignore_ascii_case(".git"))
    {
        return Err(Failure::Denied);
    }
    if remote.is_some()
        || branch.is_empty()
        || branch.starts_with('-')
        || branch.ends_with('.')
        || matches!(branch, "HEAD" | "@")
        || branch.contains("..")
        || branch.contains("@{")
        || branch
            .chars()
            .any(|c| c.is_control() || " ~^:?*[\\".contains(c))
        || branch
            .split('/')
            .any(|s| s.is_empty() || s.starts_with('.') || s.ends_with(".lock"))
    {
        return invalid("新建工作树需要明确的新分支，不接受远端参数");
    }
    Ok(())
}

// create 的 worktreeId 留空（目标尚不存在）。在同一仓库修订和范围内必须能唯一确定原检出。
pub(super) fn origin(db: &Connection, repo: &Repository, scope: &str) -> PortResult<Worktree> {
    let mut stmt = db
        .prepare(
            "SELECT DISTINCT w.id FROM files_locations l
         JOIN files_sources s ON s.id=l.source_id AND s.revision=l.source_revision
         JOIN files_worktrees w ON w.id=l.worktree_id AND w.repository_id=l.repository_id
             AND w.directory_id=l.directory_id
         WHERE l.repository_id=?1 AND l.scope_id=?2 AND l.host_id=?3 AND l.root_id=?4
             AND l.state='verified' AND s.state='available' LIMIT 2",
        )
        .map_err(db_err)?;
    let mut rows = stmt
        .query(params![repo.id, scope, repo.host_id, repo.root_id])
        .map_err(db_err)?;
    let id: String = rows
        .next()
        .map_err(db_err)?
        .ok_or(Failure::Denied)?
        .get(0)
        .map_err(db_err)?;
    if rows.next().map_err(db_err)?.is_some() {
        return Err(Failure::Range("范围内有多个检出，请明确工作位置".into()));
    }
    let row = fetch_worktree(db, &id)?.ok_or(Failure::Denied)?;
    if row.worktree.head_id.is_none() || !row.unknown.is_empty() || !row.worktree.risks.is_empty() {
        return Err(Failure::Unavailable(
            "原检出缺少 HEAD 或仍有未核清的风险".into(),
        ));
    }
    Ok(row.worktree)
}

pub(super) fn require_free_slot(db: &Connection, plan: &GitPlan) -> PortResult<()> {
    let busy: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM files_runs r JOIN files_plans p ON p.id=r.plan_id
         WHERE p.operation='create' AND p.repository_id=?1 AND r.state<>'not_sent'
             AND (p.target_id=?2 OR p.branch_id=?3))",
            params![plan.repository_id, plan.target_id, plan.branch_id],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    if busy {
        return Err(Failure::Busy(
            "同一槽位或分支已有创建尝试，请核对原 Run".into(),
        ));
    }
    Ok(())
}

pub(super) fn verify_create(
    db: &Connection,
    repo: &Repository,
    plan: &GitPlan,
    approved_slot: &DirFact,
    live: &GitObservation,
    slot: &DirFact,
) -> PortResult<()> {
    let path = contained_absolute(&slot.root_path, &slot.resolved_path).ok_or(Failure::Denied)?;
    let root = contained_absolute(&slot.root_path, &slot.root_path).ok_or(Failure::Denied)?;
    if slot.link_escaped
        || slot.host_id != repo.host_id
        || slot.root_id != repo.root_id
        || slot.directory_id != plan.target_id
        || path == root
        || path[root.len()..]
            .split('/')
            .any(|s| s.eq_ignore_ascii_case(".git"))
    {
        return Err(Failure::Denied);
    }
    if slot.repository_id.is_some()
        || slot.worktree_id.is_some()
        || slot.worktree_fact.is_some()
        || live
            .branches
            .iter()
            .any(|b| Some(&b.name) == plan.branch_id.as_ref())
    {
        return stale("目标目录或新分支已被占用");
    }
    // 两份证据都应指向同一个空槽位。目录标识相同也不能沿用换址前的批准。
    if slot != approved_slot {
        return stale("目标与批准时的空槽位不符，请重新预览");
    }
    let original = origin(db, repo, &plan.scope_id)?;
    let current = &live.worktree;
    if live.repository_id != repo.id
        || live.host_id != repo.host_id
        || live.root_id != repo.root_id
        || current.worktree_id != original.id
        || current.directory_id != original.directory_id
        || current.registration_id != original.registration_id
        || current.primary != original.primary
        || current.manager != original.manager
        || current.harness_id != original.harness_id
        || current.creation_run_id != original.creation_run_id
        || current.content_id != original.content_id
        || !current.risks.is_empty()
        || !live.unknown.is_empty()
    {
        return stale("原检出身份、工作区内容或风险已变化");
    }
    let head = object_id(db, &repo.id, original.head_id.as_deref())?;
    let base = object_id(db, &repo.id, plan.base_id.as_deref())?;
    if current.head.as_deref() != Some(&head)
        || (base != head && !live.commits.iter().any(|c| c.object_id == base))
    {
        return stale("HEAD 或基准提交已变化");
    }
    if let Some(id) = original.branch_id {
        let branch = fetch_branch(db, &id)?.ok_or(Failure::Denied)?;
        let mut tips = live.branches.iter().filter(|b| b.name == branch.name);
        if branch.repository_id != repo.id
            || branch.tip_id != original.head_id
            || current.branch.as_ref() != Some(&branch.name)
            || tips.next().and_then(|b| b.tip.as_ref()) != Some(&head)
            || tips.next().is_some()
        {
            return stale("原分支或指向已变化");
        }
    } else if current.branch.is_some() {
        return stale("原分离检出已切换分支");
    }
    Ok(())
}

fn object_id(db: &Connection, repo: &str, id: Option<&str>) -> PortResult<String> {
    db.query_row(
        "SELECT object_id FROM files_commits WHERE repository_id=?1 AND id=?2",
        params![repo, id],
        |r| r.get(0),
    )
    .map_err(|_| Failure::Stale("提交身份无法核实".into()))
}
