//! 预览和提交复核共用的本地查询与风险判定。调用方决定提示顺序和事务边界。
mod create;
mod preview;
mod submit;
use super::db_err;
use crate::materials::PortResult;
use handoff::api::files::{Branch, Worktree};
use rusqlite::{params, Connection, OptionalExtension};

fn removal_risks(worktree: &Worktree, risks: &mut Vec<String>) {
    if worktree.primary {
        risks.push("main".into());
    }
    if worktree.manager != "work" {
        risks.push(format!("manager:{}", worktree.manager));
    } else if worktree.creation_run_id.is_none() {
        risks.push("creation_evidence_missing".into());
    }
}

fn deletion_risks(db: &Connection, branch_id: &str, risks: &mut Vec<String>) -> PortResult<()> {
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM files_worktrees WHERE branch_id=?1",
            [branch_id],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    if count > 0 {
        risks.push("branch_in_use".into());
    }
    risks.push("merge_unverified".into());
    Ok(())
}

fn dedup_strings(values: &mut Vec<String>) {
    let mut out: Vec<String> = Vec::new();
    for value in values.drain(..) {
        if !out.contains(&value) {
            out.push(value);
        }
    }
    *values = out;
}

fn find_branch(db: &Connection, repository_id: &str, key: &str) -> PortResult<Option<Branch>> {
    db.query_row(
        "SELECT id,repository_id,name,tip_id,revision FROM files_branches
         WHERE repository_id=?1 AND (id=?2 OR name=?2) ORDER BY id LIMIT 1",
        params![repository_id, key],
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

fn worktree_dir_exists(db: &Connection, repository_id: &str, dir_id: &str) -> PortResult<bool> {
    db.query_row(
        "SELECT count(*) FROM files_worktrees WHERE repository_id=?1 AND directory_id=?2",
        params![repository_id, dir_id],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .map_err(db_err)
}
