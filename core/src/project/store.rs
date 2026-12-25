//! 模块内存储：幂等 DDL 与行助手。所有表以 `project_` 前缀隔离，
//! 不开第二个数据库文件或连接；#74 集成时在 Core 的同一连接上调用。
use anyhow::Result;
use rusqlite::Connection;

/// 幂等建表，可重复调用；调用方负责把它包进自己的接入事务。
/// 不触碰 `core/migrations/` 管理的既有表。
pub(crate) const DDL: &str = "
CREATE TABLE IF NOT EXISTS project_meta(
    kind TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS project_requests(
    actor TEXT NOT NULL,
    request_id TEXT NOT NULL,
    action TEXT NOT NULL,
    frozen TEXT NOT NULL,
    result TEXT NOT NULL,
    PRIMARY KEY(actor, request_id)
);
CREATE TABLE IF NOT EXISTS project_projects(
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    revision INTEGER NOT NULL,
    archived INTEGER NOT NULL DEFAULT 0,
    removed INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS project_links(
    project_id TEXT NOT NULL,
    target_kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    linked INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    PRIMARY KEY(project_id, target_kind, target_id)
);
CREATE TABLE IF NOT EXISTS project_goals(
    id TEXT PRIMARY KEY,
    outcome TEXT NOT NULL,
    revision INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS project_tasks(
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    revision INTEGER NOT NULL,
    phase TEXT NOT NULL,
    criteria TEXT NOT NULL,
    review_required INTEGER NOT NULL,
    paused INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0,
    returned INTEGER NOT NULL DEFAULT 0,
    parent_id TEXT,
    delivery_id TEXT,
    delivery_revision INTEGER,
    decision_id TEXT,
    version TEXT,
    reason TEXT,
    removed INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS project_task_goals(
    task_id TEXT NOT NULL,
    goal_id TEXT NOT NULL,
    PRIMARY KEY(task_id, goal_id)
);
CREATE TABLE IF NOT EXISTS project_task_dependencies(
    task_id TEXT NOT NULL,
    prerequisite_id TEXT NOT NULL,
    scope TEXT NOT NULL,
    linked INTEGER NOT NULL,
    condition TEXT,
    revision INTEGER NOT NULL,
    PRIMARY KEY(task_id, prerequisite_id, scope)
);
CREATE TABLE IF NOT EXISTS project_task_links(
    task_id TEXT NOT NULL,
    target_kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    mark TEXT,
    revision INTEGER NOT NULL,
    PRIMARY KEY(task_id, target_kind, target_id)
);
CREATE TABLE IF NOT EXISTS project_task_link_history(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL,
    target_kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    linked INTEGER NOT NULL,
    mark TEXT,
    actor_id TEXT NOT NULL,
    at TEXT NOT NULL,
    change_id TEXT NOT NULL,
    event_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS project_events(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL,
    object_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    payload TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS project_previews(
    preview_id TEXT PRIMARY KEY,
    object_kind TEXT NOT NULL,
    object_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    snapshot TEXT NOT NULL,
    expires_at INTEGER NOT NULL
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
        "INSERT INTO project_meta(kind, value) VALUES(?1, 0) ON CONFLICT(kind) DO NOTHING",
        [prefix],
    )?;
    db.execute(
        "UPDATE project_meta SET value = value + 1 WHERE kind = ?1",
        [prefix],
    )?;
    let value: i64 = db.query_row(
        "SELECT value FROM project_meta WHERE kind = ?1",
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

/// RFC3339 UTC 时间戳（TaskLinkChanged.at 等事件字段）。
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
    // 月首偏移是 (153*mp+2)/5 的阶梯函数，直接查表反查月份。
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
