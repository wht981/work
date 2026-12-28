//! 重放缓存与首次读取共用可见性判断。游标、缓存和进度使用同一笔事务。
mod log;
use super::super::{
    cursor::{Binding, CursorRow, MessageBaseline, Target, Usage},
    db_err, invalid, reset, store,
    visibility::public_row,
    ChangeBatchResult, DResult, EventsDomain, Failure, Reader,
};
use super::CheckedSubscription;
use handoff::api::events::{ReadViewChanges, ViewBatch, ViewChanged, ViewQuery, ViewRow};
use log::{load_after, load_log_row, LogRow};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredBatch {
    batch: ViewBatch,
    // 首读当时该档案的日志上界，包含当时不可见的后续事务。旧缓存缺少截点时须 reset。
    read_through: i64,
    changes: Vec<ViewChanged>,
    rows: Vec<ViewRow>,
}

impl StoredBatch {
    // 只凭游标仍有效不能证明这一批完整。缺少原事务或订阅进度时不能跳到下一批。
    fn verify(
        &self,
        tx: &Connection,
        archive: &str,
        sub_id: &str,
        from: &CursorRow,
        next: &CursorRow,
    ) -> DResult<i64> {
        if self.batch.subscription_id != sub_id
            || self.batch.from_cursor_id != from.id
            || self.batch.next_cursor_id != next.id
            || self.batch.as_of != next.as_of
            || next.position <= from.position
            || self.read_through < next.position
            || self.changes.is_empty()
            || !self
                .batch
                .change_ids
                .iter()
                .eq(self.changes.iter().map(|c| &c.id))
        {
            return Err(reset("缓存批次与订阅进度不一致"));
        }
        tx.query_row(
            "SELECT l.txn_seq FROM events_log l
             JOIN events_subscription_progress p ON p.position=l.seq
             JOIN events_log cutoff ON cutoff.archive=l.archive AND cutoff.seq=?5
             WHERE l.archive=?1 AND p.subscription_id=?2 AND p.cursor_id=?3 AND l.seq=?4",
            rusqlite::params![archive, sub_id, next.id, next.position, self.read_through],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?
        .ok_or_else(|| reset("补读事务、原截点或下一游标进度缺失"))
    }
}

#[derive(Default)]
struct VisibleTxn {
    end_seq: i64,
    changes: Vec<ViewChanged>,
    rows: Vec<ViewRow>,
}

impl EventsDomain<'_> {
    fn change_for_log(
        &self,
        reader: &Reader,
        query: &ViewQuery,
        log: &LogRow,
        baseline: &MessageBaseline,
    ) -> Option<(ViewChanged, Option<ViewRow>)> {
        if log.new_fact.as_ref().is_some_and(|row| {
            !row.deleted
                && row.message_sequence().is_some()
                && baseline.get(&row.row_id) == Some(&row.revision)
        }) {
            return None;
        }
        let is_removal = log.new_fact.as_ref().is_none_or(|f| f.deleted);
        let old_vis = log
            .old_fact
            .as_ref()
            .map(|r| {
                if is_removal {
                    self.view_visible_for_removal_old(reader, &reader.archive, query, r)
                } else {
                    self.view_visible(reader, &reader.archive, query, r)
                }
            })
            .unwrap_or(false);
        let new_vis = log
            .new_fact
            .as_ref()
            .map(|r| self.view_visible(reader, &reader.archive, query, r))
            .unwrap_or(false);

        if new_vis {
            let row = log.new_fact.as_ref()?;
            let value = public_row(row);
            Some((
                ViewChanged {
                    id: format!("chg-{}", log.seq),
                    row_id: row.row_id.clone(),
                    source_kind: row.source_kind.clone(),
                    source_id: row.source_id.clone(),
                    revision: row.revision,
                    op: "upsert".to_string(),
                    value_id: Some(row.row_id.clone()),
                    source_revision: row.source_revision,
                },
                Some(value),
            ))
        } else if old_vis {
            Some((
                ViewChanged {
                    id: format!("chg-{}", log.seq),
                    row_id: log.row_id.clone(),
                    source_kind: log.source_kind.clone(),
                    source_id: log.source_id.clone(),
                    revision: log.revision,
                    op: "remove".to_string(),
                    value_id: None,
                    source_revision: log.source_revision,
                },
                None,
            ))
        } else {
            None
        }
    }

    fn replay_batch(
        &self,
        tx: &Connection,
        binding: &Binding<'_>,
        sub_id: &str,
        batch_json: &str,
        from: &CursorRow,
        next: &CursorRow,
    ) -> DResult<ChangeBatchResult> {
        let (reader, query) = (binding.reader, binding.query);
        let stored: StoredBatch =
            serde_json::from_str(batch_json).map_err(|_| reset("批次缓存损坏"))?;
        let txn = stored.verify(tx, &reader.archive, sub_id, from, next)?;
        let baseline = from.message_baseline()?;
        // 以原日志为准。缓存可能同时缺少一条变更、行和引用，不能只遍历剩余条目。
        let mut stmt = tx
            .prepare(
                "SELECT seq FROM events_log WHERE archive=?1 AND seq>?2 AND seq<=?3 ORDER BY seq",
            )
            .map_err(db_err)?;
        let positions = stmt
            .query_map(
                rusqlite::params![reader.archive, from.position, stored.read_through],
                |row| row.get::<_, i64>(0),
            )
            .map_err(db_err)?;
        let mut changes = Vec::new();
        let mut rows = Vec::new();
        let mut more = false;
        let mut cached_changes = stored.changes.iter().peekable();
        let mut cached_rows = stored.rows.iter();
        for position in positions {
            let seq = position.map_err(db_err)?;
            let log = load_log_row(tx, seq)?.ok_or_else(|| reset("批次的原变更缺失"))?;
            let visible = self.change_for_log(reader, query, &log, &baseline);
            if seq > next.position {
                if log.txn_seq == txn {
                    return Err(reset("下一游标切断了原事务"));
                }
                // more 取决于原截点内后续事务的当前可见性，不能沿用首读的真假值。
                if visible.is_some() {
                    more = true;
                    break;
                }
                continue;
            }
            let Some(change) = cached_changes.next_if(|c| c.id == format!("chg-{seq}")) else {
                if visible.is_some() {
                    return Err(reset("缓存批次缺少游标范围内的可见变更"));
                }
                continue;
            };
            if log.txn_seq != txn || log.row_id != change.row_id {
                return Err(reset("批次的原变更不匹配"));
            }
            // 依照原批的 upsert 顺序取行。当前已隐藏的行也占原位置，但绝不从缓存交付。
            let cached_row = match (change.op.as_str(), change.value_id.as_deref()) {
                ("upsert", Some(id)) if id == change.row_id => Some(
                    cached_rows
                        .next()
                        .filter(|row| row.id == id)
                        .ok_or_else(|| reset("缓存批次缺行或行引用不匹配"))?,
                ),
                ("remove", None) => None,
                _ => return Err(reset("缓存批次变更类型或引用不匹配")),
            };
            if let Some((current_change, maybe_row)) = visible {
                if &current_change != change || maybe_row.as_ref() != cached_row {
                    return Err(reset("同一批次的可见变更内容不一致"));
                }
                changes.push(current_change);
                rows.extend(maybe_row);
            }
        }
        if cached_changes.next().is_some() || cached_rows.next().is_some() {
            return Err(reset("缓存变更或行未与原日志对齐"));
        }
        let batch = ViewBatch {
            change_ids: changes.iter().map(|c| c.id.clone()).collect(),
            more,
            ..stored.batch
        };

        Ok(ChangeBatchResult {
            batch,
            changes,
            rows,
        })
    }

    fn first_visible_txn(
        &self,
        logs: &[LogRow],
        reader: &Reader,
        query: &ViewQuery,
        baseline: &MessageBaseline,
    ) -> (VisibleTxn, bool) {
        let mut selected = VisibleTxn::default();
        let mut txn = None;
        let mut more = false;
        for log in logs {
            let change = self.change_for_log(reader, query, log, baseline);
            if txn.is_some_and(|id| id != log.txn_seq) {
                more |= change.is_some();
                continue;
            }
            if let Some((change, row)) = change {
                txn = Some(log.txn_seq);
                selected.changes.push(change);
                selected.rows.extend(row);
            }
            // 同一事务最后一条日志可能不可见，仍从整个事务的末尾继续。
            selected.end_seq = log.seq;
        }
        (selected, more)
    }

    pub fn read_view_changes(
        &mut self,
        reader: &Reader,
        action: &ReadViewChanges,
    ) -> DResult<ChangeBatchResult> {
        if !store::non_empty(&action.subscription_id) || !store::non_empty(&action.change_cursor_id)
        {
            return Err(invalid(
                "ReadViewChanges 需要非空 subscriptionId/changeCursorId",
            ));
        }

        let CheckedSubscription {
            tx,
            sub,
            query,
            grant,
            generation,
            query_epoch,
        } = self.checked_subscription(reader, &action.subscription_id)?;
        if sub.state == "paused" {
            return Err(Failure::Paused);
        }
        if sub.state != "live" {
            Self::close_sub_tx(&tx, &sub.id)?;
            tx.commit().map_err(db_err)?;
            return Err(Failure::Closed);
        }

        let binding = Binding {
            reader,
            query: &query,
            spec: &sub.spec,
            grant: &grant,
            generation,
            query_epoch,
        };
        let cursor = self.resolve(
            &tx,
            &binding,
            &action.change_cursor_id,
            Usage::Read(&sub.id),
        )?;
        // 重放同一订阅同一游标：返回已形成的相同批次（同内容幂等）。
        let cached: Option<(String, String)> = tx
            .query_row(
                "SELECT next_cursor_id, batch_json FROM events_batches
                 WHERE subscription_id=?1 AND from_cursor_id=?2",
                rusqlite::params![sub.id, cursor.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        if let Some((next_id, batch_json)) = cached {
            let next = self.resolve(&tx, &binding, &next_id, Usage::CachedNext)?;
            let result = self.replay_batch(&tx, &binding, &sub.id, &batch_json, &cursor, &next)?;
            tx.commit().map_err(db_err)?;
            return Ok(result);
        }
        let logs = load_after(&tx, &reader.archive, cursor.position)?;
        let mut baseline = cursor.message_baseline()?;
        let (selected, more) = self.first_visible_txn(&logs, reader, &query, &baseline);
        let as_of = store::rfc3339(self.now);
        if selected.changes.is_empty() {
            let batch = ViewBatch {
                subscription_id: sub.id.clone(),
                from_cursor_id: cursor.id.clone(),
                next_cursor_id: cursor.id.clone(),
                as_of,
                change_ids: vec![],
                more: false,
            };
            tx.commit().map_err(db_err)?;
            return Ok(ChangeBatchResult {
                batch,
                changes: vec![],
                rows: vec![],
            });
        };

        for log in logs.iter().take_while(|l| l.seq <= selected.end_seq) {
            baseline.remove(&log.row_id);
        }
        let next_id = self.issue(
            &tx,
            &binding,
            Target::Progress(&sub.id, &baseline),
            selected.end_seq,
            &as_of,
        )?;
        let change_ids: Vec<String> = selected.changes.iter().map(|c| c.id.clone()).collect();
        let batch = ViewBatch {
            subscription_id: sub.id.clone(),
            from_cursor_id: cursor.id.clone(),
            next_cursor_id: next_id.clone(),
            as_of,
            change_ids,
            more,
        };
        let stored = StoredBatch {
            batch: batch.clone(),
            read_through: logs.last().map_or(cursor.position, |log| log.seq),
            changes: selected.changes,
            rows: selected.rows,
        };
        let stored_json = serde_json::to_string(&stored)
            .map_err(|e| Failure::Unavailable(format!("批次序列化失败：{e}")))?;
        tx.execute(
            "INSERT INTO events_batches(subscription_id, from_cursor_id, next_cursor_id, batch_json)
             VALUES(?1,?2,?3,?4)",
            rusqlite::params![sub.id, cursor.id, next_id, stored_json],
        )
        .map_err(db_err)?;
        tx.execute(
            "INSERT OR IGNORE INTO events_subscription_progress(subscription_id, cursor_id, position)
             VALUES(?1,?2,?3)",
            rusqlite::params![sub.id, next_id, selected.end_seq],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(ChangeBatchResult {
            batch,
            changes: stored.changes,
            rows: stored.rows,
        })
    }
}
