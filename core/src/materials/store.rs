//! 模块内存储：幂等 DDL 与行助手。所有表以 `files_` 前缀隔离，
//! 不开第二个数据库文件或连接；#74 集成时在 Core 的同一连接上调用。
use anyhow::Result;
use rusqlite::Connection;

/// 幂等建表，可重复调用；调用方负责把它包进自己的接入事务。
/// 不触碰 `core/migrations/` 管理的既有表（含 #15 的 materials 事实表，
/// 本模块是独立的 v0.1 领域登记，互不读写）。
pub(crate) const DDL: &str = "
CREATE TABLE IF NOT EXISTS files_meta(
    kind TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS files_requests(
    request_id TEXT PRIMARY KEY,
    actor TEXT NOT NULL,
    account_id TEXT NOT NULL,
    action TEXT NOT NULL,
    frozen TEXT NOT NULL,
    result TEXT NOT NULL
);
-- F3 适配（contracts gaps files-request-id）：InspectLocation、ReadMaterial、
-- InspectGit 是 external_read 却无 requestId。调用方传入的去重标识登记在
-- 本台账，先于任何外部端口调用持久化；result 为空表示已登记但从未完成
-- （崩溃或中断），重放按未知处理，需新标识主动核对。external 记录是否发生
-- 过真实外部读取（拒绝路径严格为 0）。
CREATE TABLE IF NOT EXISTS files_lookups(
    request_key TEXT PRIMARY KEY,
    actor TEXT NOT NULL,
    account_id TEXT NOT NULL,
    action TEXT NOT NULL,
    frozen TEXT NOT NULL,
    result TEXT,
    external INTEGER NOT NULL DEFAULT 0,
    source_id TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS files_sources(
    id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL,
    origin_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    root_id TEXT NOT NULL,
    host_id TEXT,
    state TEXT NOT NULL,
    checked_at TEXT NOT NULL,
    owner_actor TEXT NOT NULL,
    owner_account TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files_materials(
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL,
    object_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    version_id TEXT,
    seq INTEGER NOT NULL,
    UNIQUE(source_id, object_id)
);
-- 版本不可变；同号异内容隔离而不是覆盖。content 为 NULL 表示未留存
-- （二进制或撤回后清除的派生缓存），content_id 仍作为出处保留。
CREATE TABLE IF NOT EXISTS files_versions(
    id TEXT PRIMARY KEY,
    material_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    content_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    content TEXT,
    location_id TEXT,
    repository_id TEXT,
    commit_id TEXT,
    relative_id TEXT,
    observed_at TEXT NOT NULL,
    UNIQUE(material_id, id)
);
CREATE TABLE IF NOT EXISTS files_references(
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL,
    material_id TEXT NOT NULL,
    version_id TEXT NOT NULL,
    start INTEGER,
    end INTEGER,
    direction TEXT NOT NULL,
    revision INTEGER NOT NULL,
    state TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files_locations(
    id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL,
    source_id TEXT NOT NULL,
    source_revision INTEGER NOT NULL,
    host_id TEXT NOT NULL,
    root_id TEXT NOT NULL,
    directory_id TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    project_id TEXT,
    project_revision INTEGER,
    repository_id TEXT,
    worktree_id TEXT,
    worktree_revision INTEGER,
    state TEXT NOT NULL,
    checked_at TEXT NOT NULL,
    UNIQUE(source_id, directory_id)
);
CREATE TABLE IF NOT EXISTS files_repositories(
    id TEXT PRIMARY KEY,
    host_id TEXT NOT NULL,
    root_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    owner_actor TEXT NOT NULL,
    owner_account TEXT NOT NULL,
    source_id TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS files_repository_sources(
    repo_id TEXT NOT NULL,
    source_id TEXT NOT NULL,
    PRIMARY KEY(repo_id, source_id)
);
CREATE TABLE IF NOT EXISTS files_worktrees(
    id TEXT PRIMARY KEY,
    repository_id TEXT NOT NULL,
    directory_id TEXT NOT NULL,
    registration_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    \"primary\" INTEGER NOT NULL,
    manager TEXT NOT NULL,
    harness_id TEXT,
    creation_run_id TEXT,
    branch_id TEXT,
    head_id TEXT,
    content_id TEXT NOT NULL,
    risks TEXT NOT NULL,
    unknown TEXT NOT NULL DEFAULT '[]',
    checked_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files_branches(
    id TEXT PRIMARY KEY,
    repository_id TEXT NOT NULL,
    name TEXT NOT NULL,
    tip_id TEXT,
    revision INTEGER NOT NULL,
    UNIQUE(repository_id, name)
);
CREATE TABLE IF NOT EXISTS files_commits(
    id TEXT PRIMARY KEY,
    repository_id TEXT NOT NULL,
    object_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files_plans(
    id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL,
    operation TEXT NOT NULL,
    repository_id TEXT NOT NULL,
    repository_revision INTEGER NOT NULL,
    target_id TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    worktree_id TEXT,
    worktree_revision INTEGER,
    branch_id TEXT,
    base_id TEXT,
    remote_id TEXT,
    risks TEXT NOT NULL,
    expires_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files_runs(
    id TEXT PRIMARY KEY,
    plan_id TEXT NOT NULL,
    approval_id TEXT NOT NULL,
    request_id TEXT NOT NULL DEFAULT '',
    actor TEXT NOT NULL DEFAULT '',
    account_id TEXT NOT NULL DEFAULT '',
    run_id TEXT,
    state TEXT NOT NULL,
    receipt TEXT,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files_disclosures(
    id TEXT PRIMARY KEY,
    reference_id TEXT NOT NULL,
    reference_revision INTEGER NOT NULL,
    destination_id TEXT NOT NULL,
    purpose_id TEXT NOT NULL,
    run_id TEXT,
    state TEXT NOT NULL,
    receipt TEXT,
    at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files_events(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL,
    object_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    payload TEXT NOT NULL
);
";

pub(crate) fn apply(db: &Connection) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute_batch(DDL)?;
    tx.commit()?;
    Ok(())
}

/// 单调对象标识：`prefix-N`，按档案内序列生成，稳定且非空。
pub(crate) fn next_id(db: &Connection, prefix: &str) -> Result<String> {
    db.execute(
        "INSERT INTO files_meta(kind, value) VALUES(?1, 0) ON CONFLICT(kind) DO NOTHING",
        [prefix],
    )?;
    db.execute(
        "UPDATE files_meta SET value = value + 1 WHERE kind = ?1",
        [prefix],
    )?;
    let value: i64 = db.query_row(
        "SELECT value FROM files_meta WHERE kind = ?1",
        [prefix],
        |r| r.get(0),
    )?;
    Ok(format!("{prefix}-{value}"))
}

pub(crate) fn now_epoch() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// RFC3339 UTC 时间戳（事件与记录的 at/checkedAt 字段）。
pub(crate) fn rfc3339(epoch: i64) -> String {
    let days = epoch.div_euclid(86_400);
    let rem = epoch.rem_euclid(86_400);
    let (h, m, s) = (rem / 3600, rem % 3600 / 60, rem % 60);
    // Howard Hinnant 的 civil_from_days。
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mut mp = 0;
    while mp < 11 && doy >= (153 * (mp + 1) + 2) / 5 {
        mp += 1;
    }
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}Z")
}

pub(crate) fn trim_owned(value: &str) -> String {
    value.trim().to_string()
}

pub(crate) fn non_empty(value: &str) -> bool {
    !value.trim().is_empty()
}

/// UTF-16 码元长度（与桌面 v1 Anchor 及 chat 域一致）。
pub(crate) fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// 校验选区端点：0..=UTF-16 长度、不切开代理对。
pub(crate) fn valid_offset(text: &str, offset: i64) -> bool {
    if offset < 0 {
        return false;
    }
    let offset = offset as usize;
    let mut n = 0usize;
    for ch in text.chars() {
        if n == offset {
            return true;
        }
        n += ch.len_utf16();
        if n > offset {
            return false;
        }
    }
    n == offset
}

/// 按 UTF-16 半开区间 [start, end) 截取。端点必须先经 valid_offset 校验。
pub(crate) fn slice_utf16(text: &str, start: i64, end: i64) -> Option<String> {
    if start < 0 || end < start {
        return None;
    }
    let (start, end) = (start as usize, end as usize);
    if !valid_offset(text, start as i64) || !valid_offset(text, end as i64) {
        return None;
    }
    let mut out = String::new();
    let mut n = 0usize;
    for ch in text.chars() {
        if n >= end {
            break;
        }
        if n >= start {
            out.push(ch);
        }
        n += ch.len_utf16();
    }
    Some(out)
}
