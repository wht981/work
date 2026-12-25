//! 已有 Git 事实查询。读取本地状态不触发外部核对。
use super::access::{require_repository_active, require_repository_owner, AccessTarget};
use super::{check_id, db_err};
use crate::materials::{missing, Failure, GitView, MaterialsDomain, PortResult};
use handoff::api::files::{Branch, Commit, ReadGit, Repository, Worktree};
use rusqlite::{Connection, OptionalExtension};

pub(super) fn fetch_repository(db: &Connection, id: &str) -> PortResult<Option<Repository>> {
    db.query_row(
        "SELECT id,host_id,root_id,revision FROM files_repositories WHERE id=?1",
        [id],
        |r| {
            Ok(Repository {
                id: r.get(0)?,
                host_id: r.get(1)?,
                root_id: r.get(2)?,
                revision: r.get(3)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

pub(super) struct WorktreeRow {
    pub(super) worktree: Worktree,
    pub(super) unknown: Vec<String>,
}

pub(super) fn parse_json_list(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

pub(super) fn fetch_worktree(db: &Connection, id: &str) -> PortResult<Option<WorktreeRow>> {
    db.query_row(
        "SELECT id,repository_id,directory_id,registration_id,revision,\"primary\",manager,
                harness_id,creation_run_id,branch_id,head_id,content_id,risks,unknown,checked_at
         FROM files_worktrees WHERE id=?1",
        [id],
        |r| {
            let risks: String = r.get(12)?;
            let unknown: String = r.get(13)?;
            Ok(WorktreeRow {
                worktree: Worktree {
                    id: r.get(0)?,
                    repository_id: r.get(1)?,
                    directory_id: r.get(2)?,
                    registration_id: r.get(3)?,
                    revision: r.get(4)?,
                    primary: r.get::<_, i64>(5)? != 0,
                    manager: r.get(6)?,
                    harness_id: r.get(7)?,
                    creation_run_id: r.get(8)?,
                    branch_id: r.get(9)?,
                    head_id: r.get(10)?,
                    content_id: r.get(11)?,
                    risks: parse_json_list(&risks),
                    checked_at: r.get(14)?,
                },
                unknown: parse_json_list(&unknown),
            })
        },
    )
    .optional()
    .map_err(db_err)
}

pub(super) fn fetch_branch(db: &Connection, id: &str) -> PortResult<Option<Branch>> {
    db.query_row(
        "SELECT id,repository_id,name,tip_id,revision FROM files_branches WHERE id=?1",
        [id],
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
    .map_err(db_err)
}

fn fetch_commit(db: &Connection, id: &str) -> PortResult<Option<Commit>> {
    db.query_row(
        "SELECT id,repository_id,object_id FROM files_commits WHERE id=?1",
        [id],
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

impl MaterialsDomain<'_> {
    pub fn read_git(&self, req: &ReadGit) -> PortResult<GitView> {
        let repository_id = check_id(&req.repository_id, "repositoryId")?;
        if let Some(wid) = &req.worktree_id {
            check_id(wid, "worktreeId")?;
        }
        let account_id = self.authorize(
            "ReadGit",
            "read",
            AccessTarget {
                object_id: Some(&repository_id),
                ..Default::default()
            },
        )?;
        let repository = fetch_repository(self.db, &repository_id)?
            .ok_or_else(|| Failure::Missing("仓库不存在".into()))?;
        require_repository_owner(self.db, &repository.id, &self.actor, &account_id)?;
        require_repository_active(self.db, &repository.id)?;
        let mut stmt = self
            .db
            .prepare("SELECT id FROM files_worktrees WHERE repository_id=?1 ORDER BY id")
            .map_err(db_err)?;
        let ids: Vec<String> = stmt
            .query_map([&repository.id], |r| r.get(0))
            .map_err(db_err)?
            .collect::<std::result::Result<_, _>>()
            .map_err(db_err)?;
        let mut worktrees = Vec::new();
        let mut unknown = Vec::new();
        for id in ids {
            if let Some(wid) = &req.worktree_id {
                if id != wid.trim() {
                    continue;
                }
            }
            if let Some(row) = fetch_worktree(self.db, &id)? {
                if row.worktree.repository_id != repository.id {
                    continue;
                }
                for item in &row.unknown {
                    if !unknown.contains(item) {
                        unknown.push(item.clone());
                    }
                }
                worktrees.push(row.worktree);
            }
        }
        if req.worktree_id.is_some() && worktrees.is_empty() {
            return missing("工作树不存在");
        }
        let mut stmt = self
            .db
            .prepare(
                "SELECT id,repository_id,name,tip_id,revision FROM files_branches
                 WHERE repository_id=?1 ORDER BY id",
            )
            .map_err(db_err)?;
        let branches: Vec<Branch> = stmt
            .query_map([&repository.id], |r| {
                Ok(Branch {
                    id: r.get(0)?,
                    repository_id: r.get(1)?,
                    name: r.get(2)?,
                    tip_id: r.get(3)?,
                    revision: r.get(4)?,
                })
            })
            .map_err(db_err)?
            .collect::<std::result::Result<_, _>>()
            .map_err(db_err)?;
        let head = if req.worktree_id.is_some() || worktrees.len() == 1 {
            match worktrees.first().and_then(|w| w.head_id.clone()) {
                Some(cid) => fetch_commit(self.db, &cid)?,
                None => None,
            }
        } else {
            None
        };
        Ok(GitView {
            repository,
            worktrees,
            branches,
            head,
            unknown,
        })
    }
}
