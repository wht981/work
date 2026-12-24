//! 模块内存储：幂等 DDL 与行助手。全部表以 `events_` 前缀隔离，复用 Core
//! 的同一个 SQLite 文件与连接，不开第二个数据库或连接（#74 接入时在同一
//! 连接、接入事务内调用 [`apply`]）。不触碰 `core/migrations/` 管理的表。
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};

/// 幂等建表，可重复调用。投影、去重台账、日志、游标、订阅与请求去重都
/// 落在同一连接上；任何写动作的投影行、日志与游标在同一事务提交。
pub(crate) const DDL: &str = "
CREATE TABLE IF NOT EXISTS events_meta(
    key TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS events_epochs(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    generation INTEGER NOT NULL,
    at_epoch INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS events_queries(
    archive TEXT NOT NULL,
    query_id TEXT NOT NULL,
    principal TEXT NOT NULL,
    account TEXT NOT NULL,
    scope TEXT NOT NULL,
    purpose TEXT NOT NULL,
    spec TEXT NOT NULL,
    epoch INTEGER NOT NULL,
    rebuilt INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(archive, query_id)
);
CREATE TABLE IF NOT EXISTS events_query_snapshots(
    archive TEXT NOT NULL,
    query_id TEXT NOT NULL,
    row_id TEXT NOT NULL,
    fact TEXT NOT NULL,
    PRIMARY KEY(archive, query_id, row_id)
);
CREATE TABLE IF NOT EXISTS events_current(
    archive TEXT NOT NULL,
    row_id TEXT NOT NULL,
    fact TEXT NOT NULL,
    PRIMARY KEY(archive, row_id)
);
CREATE TABLE IF NOT EXISTS events_projection(
    archive TEXT NOT NULL,
    row_id TEXT NOT NULL,
    fact TEXT NOT NULL,
    PRIMARY KEY(archive, row_id)
);
CREATE TABLE IF NOT EXISTS events_seen(
    archive TEXT NOT NULL,
    source TEXT NOT NULL,
    account TEXT NOT NULL,
    event_id TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    seq INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(archive, source, account, event_id)
);
CREATE TABLE IF NOT EXISTS events_quarantine(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    archive TEXT NOT NULL,
    source TEXT NOT NULL,
    account TEXT NOT NULL,
    event_id TEXT NOT NULL,
    reason TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    record_seq INTEGER NOT NULL DEFAULT 0,
    UNIQUE(archive, source, account, event_id, reason, fingerprint)
);
CREATE TABLE IF NOT EXISTS events_txns(
    txn_seq INTEGER PRIMARY KEY AUTOINCREMENT,
    generation INTEGER NOT NULL,
    at_epoch INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS events_log(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    txn_seq INTEGER NOT NULL,
    archive TEXT NOT NULL,
    row_id TEXT NOT NULL,
    old_fact TEXT,
    new_fact TEXT,
    revision INTEGER NOT NULL,
    source_kind TEXT NOT NULL,
    source_id TEXT NOT NULL,
    source_revision INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS events_log_archive_seq ON events_log(archive, seq);
CREATE TABLE IF NOT EXISTS events_cursors(
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    archive TEXT NOT NULL,
    principal TEXT NOT NULL,
    account TEXT NOT NULL,
    scope TEXT NOT NULL,
    purpose TEXT NOT NULL,
    entry TEXT NOT NULL,
    query_id TEXT NOT NULL,
    spec TEXT NOT NULL,
    auth_revision INTEGER NOT NULL,
    generation INTEGER NOT NULL,
    query_epoch INTEGER NOT NULL,
    position INTEGER NOT NULL,
    offset INTEGER NOT NULL DEFAULT 0,
    snapshot_json TEXT,
    as_of TEXT NOT NULL,
    expires_epoch INTEGER NOT NULL,
    expires_at TEXT NOT NULL,
    owner_subscription TEXT
);
CREATE TABLE IF NOT EXISTS events_subscriptions(
    id TEXT PRIMARY KEY,
    archive TEXT NOT NULL,
    principal TEXT NOT NULL,
    account TEXT NOT NULL,
    scope TEXT NOT NULL,
    purpose TEXT NOT NULL,
    entry TEXT NOT NULL,
    query_id TEXT NOT NULL,
    spec TEXT NOT NULL,
    auth_revision INTEGER NOT NULL,
    generation INTEGER NOT NULL,
    query_epoch INTEGER NOT NULL,
    state TEXT NOT NULL,
    expires_epoch INTEGER NOT NULL,
    expires_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS events_subscription_progress(
    subscription_id TEXT NOT NULL,
    cursor_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    PRIMARY KEY(subscription_id, cursor_id)
);
CREATE TABLE IF NOT EXISTS events_requests(
    principal TEXT NOT NULL,
    request_id TEXT NOT NULL,
    frozen TEXT NOT NULL,
    subscription_id TEXT NOT NULL,
    PRIMARY KEY(principal, request_id)
);
CREATE TABLE IF NOT EXISTS events_batches(
    subscription_id TEXT NOT NULL,
    from_cursor_id TEXT NOT NULL,
    next_cursor_id TEXT NOT NULL,
    batch_json TEXT NOT NULL,
    PRIMARY KEY(subscription_id, from_cursor_id)
);
";

pub(crate) fn apply(db: &Connection) -> Result<()> {
    db.execute_batch(DDL)?;
    Ok(())
}

pub(crate) fn get_meta(db: &Connection, key: &str, default: i64) -> Result<i64> {
    let value: Option<i64> = db
        .query_row("SELECT value FROM events_meta WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(value.unwrap_or(default))
}

pub(crate) fn set_meta(db: &Connection, key: &str, value: i64) -> Result<()> {
    db.execute(
        "INSERT INTO events_meta(key, value) VALUES(?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        rusqlite::params![key, value],
    )?;
    Ok(())
}

pub(crate) fn next_meta(db: &Connection, key: &str) -> Result<i64> {
    let next = get_meta(db, key, 0)? + 1;
    set_meta(db, key, next)?;
    Ok(next)
}

/// RFC3339 UTC 时间戳，格式化合成逻辑时钟或真实时钟。
pub(crate) fn rfc3339(epoch: i64) -> String {
    let days = epoch.div_euclid(86_400);
    let rem = epoch.rem_euclid(86_400);
    let (h, m, s) = (rem / 3600, rem % 3600 / 60, rem % 60);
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

/// 校验公历日期 `YYYY-MM-DD`（today 模式）。
pub(crate) fn valid_day(day: &str) -> bool {
    let bytes = day.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let parse = |start: usize, end: usize| -> Option<i64> {
        let part = &day[start..end];
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        part.parse::<i64>().ok()
    };
    let (Some(y), Some(m), Some(d)) = (parse(0, 4), parse(5, 7), parse(8, 10)) else {
        return false;
    };
    if !(1..=12).contains(&m) || y < 1 {
        return false;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let max = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=max).contains(&d)
}

/// 宽松校验 IANA 时区名形状（不引入时区数据库；真实换算由端口/上层提供）。
pub(crate) fn valid_zone(zone: &str) -> bool {
    if zone.is_empty() || zone.len() > 64 || zone.starts_with('/') || zone.ends_with('/') {
        return false;
    }
    zone.split('/').all(|seg| {
        !seg.is_empty()
            && seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+'))
    })
}

pub(crate) fn non_empty(value: &str) -> bool {
    !value.trim().is_empty()
}
