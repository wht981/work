//! 在调用方事务内维护仓库、检出与分支提交的身份。
use super::access::require_repository_owner;
use super::db_err;
use super::git_read::{fetch_repository, fetch_worktree};
use crate::materials::{invalid, store, Failure, PortResult, WorktreeFact};
use handoff::api::files::{Branch, Commit, Repository, Worktree};
use rusqlite::{params, Connection, OptionalExtension};

pub(super) fn ensure_repository(
    tx: &Connection,
    id: &str,
    host_id: &str,
    root_id: &str,
    owner_actor: &str,
    owner_account: &str,
    source_id: &str,
) -> PortResult<Repository> {
    if let Some(repo) = fetch_repository(tx, id)? {
        require_repository_owner(tx, id, owner_actor, owner_account)?;
        if store::non_empty(source_id) {
            tx.execute(
                "INSERT OR IGNORE INTO files_repository_sources(repo_id, source_id) VALUES(?1, ?2)",
                params![id, source_id],
            )
            .map_err(db_err)?;
        }
        return Ok(repo);
    }
    tx.execute(
        "INSERT INTO files_repositories(id,host_id,root_id,revision,owner_actor,owner_account,source_id)
         VALUES(?1,?2,?3,1,?4,?5,?6)",
        params![id, host_id, root_id, owner_actor, owner_account, source_id],
    )
    .map_err(db_err)?;
    if store::non_empty(source_id) {
        tx.execute(
            "INSERT OR IGNORE INTO files_repository_sources(repo_id, source_id) VALUES(?1, ?2)",
            params![id, source_id],
        )
        .map_err(db_err)?;
    }
    Ok(Repository {
        id: id.to_string(),
        host_id: host_id.to_string(),
        root_id: root_id.to_string(),
        revision: 1,
    })
}

pub(super) fn upsert_worktree_from_fact(
    tx: &Connection,
    repository_id: &str,
    fact: &WorktreeFact,
    now: &str,
) -> PortResult<Worktree> {
    if !store::non_empty(&fact.worktree_id)
        || !store::non_empty(&fact.directory_id)
        || !store::non_empty(&fact.registration_id)
        || !store::non_empty(&fact.content_id)
        || !store::non_empty(&fact.manager)
    {
        return invalid("工作树事实缺少必需字段");
    }
    let branch_id = match &fact.branch {
        Some(name) if store::non_empty(name) => {
            Some(ensure_branch(tx, repository_id, name, None)?.id)
        }
        _ => None,
    };
    let head_id = match &fact.head {
        Some(object_id) if store::non_empty(object_id) => {
            Some(ensure_commit(tx, repository_id, object_id)?.id)
        }
        _ => None,
    };
    let risks_json = serde_json::to_string(&fact.risks)
        .map_err(|_| Failure::Invalid("风险列表无法序列化".into()))?;
    let existing = fetch_worktree(tx, &fact.worktree_id)?;
    match existing {
        Some(row) => {
            let old = row.worktree;
            if old.repository_id != repository_id {
                return Err(Failure::Conflict("工作树已属于其他仓库".into()));
            }
            let changed = old.directory_id != fact.directory_id
                || old.registration_id != fact.registration_id
                || old.primary != fact.primary
                || old.manager != fact.manager
                || old.harness_id != fact.harness_id
                || old.creation_run_id != fact.creation_run_id
                || old.branch_id != branch_id
                || old.head_id != head_id
                || old.content_id != fact.content_id
                || old.risks != fact.risks;
            if !changed {
                return Ok(old);
            }
            let revision = old.revision + 1;
            tx.execute(
                "UPDATE files_worktrees SET directory_id=?1,registration_id=?2,revision=?3,
                    \"primary\"=?4,manager=?5,harness_id=?6,creation_run_id=?7,branch_id=?8,
                    head_id=?9,content_id=?10,risks=?11,checked_at=?12 WHERE id=?13",
                params![
                    fact.directory_id,
                    fact.registration_id,
                    revision,
                    fact.primary as i64,
                    fact.manager,
                    fact.harness_id,
                    fact.creation_run_id,
                    branch_id,
                    head_id,
                    fact.content_id,
                    risks_json,
                    now,
                    old.id
                ],
            )
            .map_err(db_err)?;
            Ok(Worktree {
                directory_id: fact.directory_id.clone(),
                registration_id: fact.registration_id.clone(),
                revision,
                primary: fact.primary,
                manager: fact.manager.clone(),
                harness_id: fact.harness_id.clone(),
                creation_run_id: fact.creation_run_id.clone(),
                branch_id,
                head_id,
                content_id: fact.content_id.clone(),
                risks: fact.risks.clone(),
                checked_at: now.to_string(),
                ..old
            })
        }
        None => {
            let worktree = Worktree {
                id: fact.worktree_id.clone(),
                repository_id: repository_id.to_string(),
                directory_id: fact.directory_id.clone(),
                registration_id: fact.registration_id.clone(),
                revision: 1,
                primary: fact.primary,
                manager: fact.manager.clone(),
                harness_id: fact.harness_id.clone(),
                creation_run_id: fact.creation_run_id.clone(),
                branch_id,
                head_id,
                content_id: fact.content_id.clone(),
                risks: fact.risks.clone(),
                checked_at: now.to_string(),
            };
            tx.execute(
                "INSERT INTO files_worktrees(id,repository_id,directory_id,registration_id,
                    revision,\"primary\",manager,harness_id,creation_run_id,branch_id,head_id,
                    content_id,risks,unknown,checked_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,'[]',?14)",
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
                    worktree.checked_at
                ],
            )
            .map_err(db_err)?;
            Ok(worktree)
        }
    }
}

pub(super) fn ensure_commit(
    tx: &Connection,
    repository_id: &str,
    object_id: &str,
) -> PortResult<Commit> {
    if let Some(existing) = tx
        .query_row(
            "SELECT id,repository_id,object_id FROM files_commits
             WHERE repository_id=?1 AND object_id=?2",
            params![repository_id, object_id],
            |r| {
                Ok(Commit {
                    id: r.get(0)?,
                    repository_id: r.get(1)?,
                    object_id: r.get(2)?,
                })
            },
        )
        .optional()
        .map_err(db_err)?
    {
        return Ok(existing);
    }
    let id = store::next_id(tx, "commit").map_err(db_err)?;
    tx.execute(
        "INSERT INTO files_commits(id,repository_id,object_id) VALUES(?1,?2,?3)",
        params![id, repository_id, object_id],
    )
    .map_err(db_err)?;
    Ok(Commit {
        id,
        repository_id: repository_id.to_string(),
        object_id: object_id.to_string(),
    })
}

pub(super) fn ensure_branch(
    tx: &Connection,
    repository_id: &str,
    name: &str,
    tip: Option<&str>,
) -> PortResult<Branch> {
    let tip_id = match tip {
        Some(object_id) => Some(ensure_commit(tx, repository_id, object_id)?.id),
        None => None,
    };
    if let Some(existing) = tx
        .query_row(
            "SELECT id,repository_id,name,tip_id,revision FROM files_branches
             WHERE repository_id=?1 AND name=?2",
            params![repository_id, name],
            |r| {
                Ok(Branch {
                    id: r.get(0)?,
                    repository_id: r.get(1)?,
                    name: r.get(2)?,
                    tip_id: r.get(3)?,
                    revision: r.get(4)?,
                })
            },
        )
        .optional()
        .map_err(db_err)?
    {
        if existing.tip_id == tip_id {
            return Ok(existing);
        }
        let revision = existing.revision + 1;
        tx.execute(
            "UPDATE files_branches SET tip_id=?1,revision=?2 WHERE id=?3",
            params![tip_id, revision, existing.id],
        )
        .map_err(db_err)?;
        return Ok(Branch {
            tip_id,
            revision,
            ..existing
        });
    }
    let id = store::next_id(tx, "branch").map_err(db_err)?;
    tx.execute(
        "INSERT INTO files_branches(id,repository_id,name,tip_id,revision) VALUES(?1,?2,?3,?4,1)",
        params![id, repository_id, name, tip_id],
    )
    .map_err(db_err)?;
    Ok(Branch {
        id,
        repository_id: repository_id.to_string(),
        name: name.to_string(),
        tip_id,
        revision: 1,
    })
}
