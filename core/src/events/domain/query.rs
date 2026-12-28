//! 查询归属、条件冻结与分页。初查、续页及重建共用同一分页签发逻辑。
mod rebuild;
use super::{
    current_log_head,
    cursor::{Binding, MessageBaseline, Target, Usage},
    db_err, invalid, reset, store,
    visibility::public_row,
    DResult, EventsDomain, Failure, Reader, RowFact, ViewPageResult,
};
use handoff::api::events::{QueryView, ViewPage, ViewQuery};
use rusqlite::{Connection, OptionalExtension, Transaction};

fn validate_query(query: &ViewQuery) -> DResult<()> {
    if !store::non_empty(&query.id)
        || !store::non_empty(&query.anchor_id)
        || !store::non_empty(&query.scope_id)
    {
        return Err(invalid("queryId/anchorId/scopeId 不能为空"));
    }
    if !matches!(query.entry.as_str(), "Chat" | "Task" | "Director") {
        return Err(invalid("entry 必须为 Chat、Task 或 Director"));
    }
    if !matches!(
        query.mode.as_str(),
        "links" | "search" | "today" | "unresolved" | "progress" | "members"
    ) {
        return Err(invalid("未知 mode"));
    }
    if !(1..=100).contains(&query.limit) {
        return Err(invalid("limit 必须在 1–100 之间"));
    }
    match query.mode.as_str() {
        "search" => {
            if !query.term.as_deref().map(store::non_empty).unwrap_or(false) {
                return Err(invalid("search 需要非空 term"));
            }
            if query.day.is_some() || query.zone.is_some() {
                return Err(invalid("仅 today 接受 day 与 zone"));
            }
        }
        "today" => {
            if query.term.is_some() {
                return Err(invalid("仅 search 接受 term"));
            }
            let day = query
                .day
                .as_deref()
                .ok_or_else(|| invalid("today 需要 day"))?;
            if !store::valid_day(day) {
                return Err(invalid("day 必须为公历 YYYY-MM-DD"));
            }
            let zone = query
                .zone
                .as_deref()
                .ok_or_else(|| invalid("today 需要 zone"))?;
            if !store::valid_zone(zone) {
                return Err(invalid("zone 必须为 IANA 时区名"));
            }
        }
        _ => {
            if query.term.is_some() || query.day.is_some() || query.zone.is_some() {
                return Err(invalid("该 mode 不接受 term/day/zone"));
            }
        }
    }
    Ok(())
}

fn spec_json(query: &ViewQuery) -> DResult<String> {
    serde_json::to_string(query).map_err(|e| invalid(format!("查询条件序列化失败：{e}")))
}

#[derive(Clone, Debug)]
pub(super) struct QueryRow {
    archive: String,
    principal: String,
    account: String,
    scope: String,
    purpose: String,
    pub spec: String,
    pub epoch: i64,
    pub(super) rebuilt: bool,
}

pub(super) fn load_query(
    conn: &Connection,
    archive: &str,
    query_id: &str,
) -> rusqlite::Result<Option<QueryRow>> {
    conn.query_row(
        "SELECT archive, principal, account, scope, purpose, spec, epoch, rebuilt
         FROM events_queries WHERE archive=?1 AND query_id=?2",
        rusqlite::params![archive, query_id],
        |r| {
            Ok(QueryRow {
                archive: r.get(0)?,
                principal: r.get(1)?,
                account: r.get(2)?,
                scope: r.get(3)?,
                purpose: r.get(4)?,
                spec: r.get(5)?,
                epoch: r.get(6)?,
                rebuilt: r.get::<_, i64>(7)? != 0,
            })
        },
    )
    .optional()
}

impl EventsDomain<'_> {
    pub(super) fn ensure_query_owner(row: &QueryRow, reader: &Reader) -> DResult<()> {
        if row.principal != reader.principal
            || row.account != reader.account
            || row.scope != reader.scope
            || row.purpose != reader.purpose
            || row.archive != reader.archive
        {
            return Err(Failure::Denied);
        }
        Ok(())
    }

    pub fn query_view(
        &mut self,
        reader: &Reader,
        action: &QueryView,
        query: &ViewQuery,
    ) -> DResult<ViewPageResult> {
        self.precheck_reader(reader)?;
        if !store::non_empty(&action.query_id) || action.query_id != query.id {
            return Err(invalid("QueryView.queryId 与 ViewQuery.id 不一致"));
        }
        validate_query(query)?;
        let spec = spec_json(query)?;
        let generation = self.generation()?;
        // 先核对既有 query 归属再查询级鉴权，避免用他人 queryId 触发关流。
        let existing_row =
            load_query(self.db, &reader.archive, &action.query_id).map_err(db_err)?;
        if let Some(row) = &existing_row {
            Self::ensure_query_owner(row, reader)?;
        }
        let grant = self.precheck_query(reader, query)?;
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let (query_epoch, rebuilt) = match existing_row {
            Some(row) => {
                if row.spec != spec {
                    return Err(Failure::Conflict(
                        "同一 queryId 提交了不同查询条件".to_string(),
                    ));
                }
                (row.epoch, row.rebuilt)
            }
            None => {
                if action.page_cursor_id.is_some() {
                    return Err(reset("分页游标指向未登记查询"));
                }
                tx.execute(
                    "INSERT INTO events_queries(
                        archive, query_id, principal, account, scope, purpose, spec, epoch)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,1)",
                    rusqlite::params![
                        reader.archive,
                        query.id,
                        reader.principal,
                        reader.account,
                        reader.scope,
                        reader.purpose,
                        spec
                    ],
                )
                .map_err(db_err)?;
                (1, false)
            }
        };

        let binding = Binding {
            reader,
            query,
            spec: &spec,
            grant: &grant,
            generation,
            query_epoch,
        };
        let result = if let Some(id) = &action.page_cursor_id {
            let cursor = self.resolve(&tx, &binding, id, Usage::Page)?;
            let text = cursor
                .snapshot_json
                .as_deref()
                .ok_or_else(|| reset("分页快照缺失"))?;
            let facts: Vec<RowFact> = serde_json::from_str(text)
                .map_err(|e| Failure::Unavailable(format!("分页快照损坏：{e}")))?;
            let start = cursor.offset.max(0) as usize;
            if start >= facts.len() {
                return Err(reset("分页位置越界"));
            }
            self.page(
                &tx,
                &binding,
                &facts,
                Some(start),
                cursor.position,
                cursor.as_of,
            )?
        } else {
            self.first_page(&tx, &binding, rebuilt)?
        };
        tx.commit().map_err(db_err)?;
        Ok(result)
    }

    fn first_page(
        &self,
        tx: &Transaction<'_>,
        binding: &Binding<'_>,
        rebuilt: bool,
    ) -> DResult<ViewPageResult> {
        let rows = self.collect_visible_facts(
            tx,
            binding.reader,
            &binding.reader.archive,
            binding.query,
            rebuilt,
        )?;
        self.page(
            tx,
            binding,
            &rows,
            None,
            current_log_head(tx)?,
            store::rfc3339(self.now),
        )
    }

    fn page(
        &self,
        tx: &Transaction<'_>,
        binding: &Binding<'_>,
        facts: &[RowFact],
        continuation: Option<usize>,
        position: i64,
        as_of: String,
    ) -> DResult<ViewPageResult> {
        let start = continuation.unwrap_or_default();
        let end = (start + binding.query.limit as usize).min(facts.len());
        // 首屏已在 collect_visible_facts 核权。续页先按冻结位置截取，再按当前权限过滤。
        let rows: Vec<_> = facts[start..end]
            .iter()
            .filter(|row| {
                continuation.is_none()
                    || self.view_visible(
                        binding.reader,
                        &binding.reader.archive,
                        binding.query,
                        row,
                    )
            })
            .map(public_row)
            .collect();
        let (page_cursor_id, change_cursor_id) = if end < facts.len() {
            (
                Some(self.issue(
                    tx,
                    binding,
                    Target::Page {
                        offset: end,
                        rows: facts,
                    },
                    position,
                    &as_of,
                )?),
                None,
            )
        } else {
            let baseline = unpublished_messages(tx, binding, facts, position)?;
            (
                None,
                Some(self.issue(tx, binding, Target::Start(&baseline), position, &as_of)?),
            )
        };
        Ok(ViewPageResult {
            page: ViewPage {
                query_id: binding.query.id.clone(),
                as_of,
                row_ids: rows.iter().map(|r| r.id.clone()).collect(),
                page_cursor_id,
                change_cursor_id,
            },
            rows,
        })
    }
}

fn unpublished_messages(
    tx: &Transaction<'_>,
    binding: &Binding<'_>,
    facts: &[RowFact],
    position: i64,
) -> DResult<MessageBaseline> {
    let mut pending = MessageBaseline::new();
    if binding.query_epoch == 1 || binding.query.entry != "Chat" || binding.query.mode != "progress"
    {
        return Ok(pending);
    }
    // 续页期间日志可能已前进。此时须以首屏冻结的行判断，不能用当前投影排除它们。
    let advanced = current_log_head(tx)? != position;
    let mut projected = tx.prepare(
        "SELECT json_extract(fact,'$.revision') FROM events_projection WHERE archive=?1 AND row_id=?2"
    ).map_err(db_err)?;
    for row in facts.iter().filter(|row| row.message_sequence().is_some()) {
        if advanced
            || projected
                .query_row(rusqlite::params![binding.reader.archive, row.row_id], |r| {
                    r.get::<_, i64>(0)
                })
                .optional()
                .map_err(db_err)?
                != Some(row.revision)
        {
            pending.insert(row.row_id.clone(), row.revision);
        }
    }
    Ok(pending)
}
