//! 游标签发与解析。调用方提供已核准的完整绑定和用途，不操作游标表。
use super::{db_err, reset, store, AccessGrant, DResult, EventsDomain, Reader, RowFact};
use handoff::api::events::ViewQuery;
use rusqlite::{Connection, OptionalExtension, Transaction};
use std::collections::BTreeMap;

// 重建快照可能早于共享日志看见消息。只在变更游标里冻结未发布的行号和修订。
pub(super) type MessageBaseline = BTreeMap<String, i64>;

pub(super) struct Binding<'a> {
    pub reader: &'a Reader,
    pub query: &'a ViewQuery,
    pub spec: &'a str,
    pub grant: &'a AccessGrant,
    pub generation: i64,
    pub query_epoch: i64,
}
pub(super) enum Usage<'a> {
    Page,
    Open,
    Read(&'a str),
    CachedNext,
}

pub(super) enum Target<'a> {
    Page { offset: usize, rows: &'a [RowFact] },
    Start(&'a MessageBaseline),
    Progress(&'a str, &'a MessageBaseline),
}

#[derive(Clone, Debug)]
pub(super) struct CursorRow {
    pub id: String,
    kind: String,
    archive: String,
    principal: String,
    account: String,
    scope: String,
    purpose: String,
    entry: String,
    query_id: String,
    spec: String,
    auth_revision: i64,
    generation: i64,
    query_epoch: i64,
    pub position: i64,
    pub offset: i64,
    pub snapshot_json: Option<String>,
    pub as_of: String,
    expires_epoch: i64,
    owner_subscription: Option<String>,
}

fn load_cursor(conn: &Connection, id: &str) -> rusqlite::Result<Option<CursorRow>> {
    conn.query_row(
        "SELECT id, kind, archive, principal, account, scope, purpose, entry, query_id, spec,
                auth_revision, generation, query_epoch, position, offset, snapshot_json, as_of,
                expires_epoch, owner_subscription
         FROM events_cursors WHERE id=?1",
        [id],
        |r| {
            Ok(CursorRow {
                id: r.get(0)?,
                kind: r.get(1)?,
                archive: r.get(2)?,
                principal: r.get(3)?,
                account: r.get(4)?,
                scope: r.get(5)?,
                purpose: r.get(6)?,
                entry: r.get(7)?,
                query_id: r.get(8)?,
                spec: r.get(9)?,
                auth_revision: r.get(10)?,
                generation: r.get(11)?,
                query_epoch: r.get(12)?,
                position: r.get(13)?,
                offset: r.get(14)?,
                snapshot_json: r.get(15)?,
                as_of: r.get(16)?,
                expires_epoch: r.get(17)?,
                owner_subscription: r.get(18)?,
            })
        },
    )
    .optional()
}

impl EventsDomain<'_> {
    pub(super) fn issue(
        &self,
        conn: &Transaction<'_>,
        binding: &Binding<'_>,
        target: Target<'_>,
        position: i64,
        as_of: &str,
    ) -> DResult<String> {
        let Binding {
            reader,
            query,
            spec,
            grant,
            generation,
            query_epoch,
        } = *binding;
        let (kind, offset, snapshot_json, owner_subscription) = match target {
            Target::Page { offset, rows } => (
                "page",
                offset as i64,
                Some(serde_json::to_string(rows).map_err(db_err)?),
                None,
            ),
            Target::Start(rows) => ("change", 0, encode_baseline(rows)?, None),
            Target::Progress(sub, rows) => ("change", 0, encode_baseline(rows)?, Some(sub)),
        };
        let seq = store::next_meta(conn, "cursor_seq").map_err(db_err)?;
        let id = format!("cur-{seq}");
        let expires_epoch = self
            .now
            .saturating_add(self.cursor_ttl)
            .min(grant.expires_at);
        let expires_at = store::rfc3339(expires_epoch);
        conn.execute(
            "INSERT INTO events_cursors(
                id, kind, archive, principal, account, scope, purpose, entry, query_id, spec,
                auth_revision, generation, query_epoch, position, offset, snapshot_json, as_of,
                expires_epoch, expires_at, owner_subscription)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)",
            rusqlite::params![
                id,
                kind,
                reader.archive,
                reader.principal,
                reader.account,
                reader.scope,
                self.handle_purpose(reader),
                query.entry,
                query.id,
                spec,
                grant.revision,
                generation,
                query_epoch,
                position,
                offset,
                snapshot_json,
                as_of,
                expires_epoch,
                expires_at,
                owner_subscription,
            ],
        )
        .map_err(db_err)?;

        Ok(id)
    }

    pub(super) fn resolve(
        &self,
        conn: &Transaction<'_>,
        binding: &Binding<'_>,
        cursor_id: &str,
        usage: Usage<'_>,
    ) -> DResult<CursorRow> {
        let Binding {
            reader,
            query,
            spec,
            grant,
            generation,
            query_epoch,
        } = *binding;
        let expected_kind = if matches!(usage, Usage::Page) {
            "page"
        } else {
            "change"
        };
        let cursor = load_cursor(conn, cursor_id)
            .map_err(db_err)?
            .ok_or_else(|| reset("游标不存在"))?;
        if cursor.kind != expected_kind {
            return Err(reset("游标用途不匹配"));
        }
        if cursor.archive != reader.archive
            || cursor.principal != reader.principal
            || cursor.account != reader.account
            || cursor.scope != reader.scope
            || cursor.purpose != self.handle_purpose(reader)
            || cursor.entry != query.entry
            || cursor.query_id != query.id
            || cursor.spec != spec
        {
            return Err(reset("游标绑定条件不匹配"));
        }
        if cursor.auth_revision != grant.revision
            || cursor.generation != generation
            || cursor.query_epoch != query_epoch
        {
            return Err(reset("游标代次或授权修订已失效"));
        }
        let floor = store::get_meta(conn, "retention_floor", 0).map_err(db_err)?;
        cursor.check_lifetime(self.now, floor)?;

        match usage {
            Usage::Open if cursor.owner_subscription.is_some() => {
                return Err(reset("游标属于另一订阅进度，不可用于新开订阅"))
            }
            Usage::Read(sub_id) => {
                let in_progress: bool = conn
                    .query_row(
                        "SELECT 1 FROM events_subscription_progress
                 WHERE subscription_id=?1 AND cursor_id=?2",
                        rusqlite::params![sub_id, cursor.id],
                        |_| Ok(true),
                    )
                    .optional()
                    .map_err(db_err)?
                    .unwrap_or(false);
                if !in_progress {
                    return Err(reset("游标不属于本订阅进度"));
                }
            }
            _ => {}
        }
        Ok(cursor)
    }
}

fn encode_baseline(rows: &MessageBaseline) -> DResult<Option<String>> {
    (!rows.is_empty())
        .then(|| serde_json::to_string(rows))
        .transpose()
        .map_err(db_err)
}

impl CursorRow {
    pub(super) fn message_baseline(&self) -> DResult<MessageBaseline> {
        self.snapshot_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map(Option::unwrap_or_default)
            .map_err(|_| reset("变更游标的消息截点损坏"))
    }
    // 同时覆盖调用方提交的游标和缓存批次持有的下一游标。过期不关闭订阅。
    fn check_lifetime(&self, now: i64, floor: i64) -> DResult<()> {
        if self.position < floor {
            return Err(reset("游标已越过保留窗口"));
        }
        if now >= self.expires_epoch {
            return Err(reset("游标已过期"));
        }
        Ok(())
    }
}
