use super::super::{
    db_err, invalid, load_current, reset, store, DResult, EventsDomain, Failure,
    ProjectionReadRequest, Reader, RowsRead, ViewPageResult,
};
use super::{load_query, Binding};
use handoff::api::events::{RebuildView, ViewQuery};
use std::collections::HashSet;

impl EventsDomain<'_> {
    /// 重建视图：先鉴权（拒绝时快照端口调用为 0），再从获准来源取完整
    /// 快照，影子构建完成后在同一 SQLite 事务只替换本查询拥有的查询快照
    /// 并递增该查询代次、关闭该查询旧订阅；不覆盖其他查询共享的档案投影。
    /// 失败时原可用视图与旧句柄保持可用。
    pub fn rebuild_view(
        &mut self,
        reader: &Reader,
        action: &RebuildView,
    ) -> DResult<ViewPageResult> {
        self.precheck_reader(reader)?;
        if !store::non_empty(&action.query_id) {
            return Err(invalid("RebuildView 需要非空 queryId"));
        }
        let qrow = load_query(self.db, &reader.archive, &action.query_id)
            .map_err(db_err)?
            .ok_or(Failure::Denied)?;
        Self::ensure_query_owner(&qrow, reader)?;
        let query: ViewQuery = serde_json::from_str(&qrow.spec)
            .map_err(|e| Failure::Unavailable(format!("查询条件损坏：{e}")))?;
        let grant = self.precheck_query(reader, &query)?;
        let generation = self.generation()?;
        let req = ProjectionReadRequest {
            reader: reader.clone(),
            archive: reader.archive.clone(),
            query: query.clone(),
            now: self.now,
        };
        let facts = match self.snapshots.read_projection(&req) {
            RowsRead::Rows(rows) => rows,
            RowsRead::Unavailable(detail) => return Err(Failure::Unavailable(detail)),
            RowsRead::Unsupported(detail) => return Err(Failure::Unsupported(detail)),
        };
        let mut seen_ids: HashSet<String> = HashSet::new();
        for fact in &facts {
            if !fact.complete() || !seen_ids.insert(fact.row_id.clone()) {
                return Err(reset("重建快照不完整或含重复行"));
            }
        }

        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let current_epoch = load_query(&tx, &reader.archive, &action.query_id)
            .map_err(db_err)?
            .ok_or(Failure::Denied)?
            .epoch;
        let new_epoch = current_epoch + 1;
        // 仅替换本查询拥有的快照，绝不清空档案共享 events_projection。
        tx.execute(
            "DELETE FROM events_query_snapshots WHERE archive=?1 AND query_id=?2",
            rusqlite::params![reader.archive, action.query_id],
        )
        .map_err(db_err)?;
        for fact in &facts {
            let json = serde_json::to_string(fact)
                .map_err(|e| Failure::Unavailable(format!("行序列化失败：{e}")))?;
            let existing_current = load_current(&tx, &reader.archive, &fact.row_id)?;
            let update_current = match &existing_current {
                None => true,
                Some(old) => fact.revision > old.revision,
            };
            if update_current {
                tx.execute(
                    "INSERT INTO events_current(archive, row_id, fact) VALUES(?1,?2,?3)
                     ON CONFLICT(archive, row_id) DO UPDATE SET fact=excluded.fact",
                    rusqlite::params![reader.archive, fact.row_id, json],
                )
                .map_err(db_err)?;
            }
            if !fact.deleted {
                tx.execute(
                    "INSERT INTO events_query_snapshots(archive, query_id, row_id, fact)
                     VALUES(?1,?2,?3,?4)",
                    rusqlite::params![reader.archive, action.query_id, fact.row_id, json],
                )
                .map_err(db_err)?;
            }
        }
        tx.execute(
            "UPDATE events_queries SET epoch=?3, rebuilt=1 WHERE archive=?1 AND query_id=?2",
            rusqlite::params![reader.archive, action.query_id, new_epoch],
        )
        .map_err(db_err)?;
        tx.execute(
            "UPDATE events_subscriptions SET state='closed'
             WHERE archive=?1 AND query_id=?2 AND state != 'closed'",
            rusqlite::params![reader.archive, action.query_id],
        )
        .map_err(db_err)?;
        tx.execute(
            "DELETE FROM events_batches WHERE subscription_id IN (
                SELECT id FROM events_subscriptions WHERE archive=?1 AND query_id=?2)",
            rusqlite::params![reader.archive, action.query_id],
        )
        .map_err(db_err)?;
        tx.execute(
            "DELETE FROM events_subscription_progress WHERE subscription_id IN (
                SELECT id FROM events_subscriptions WHERE archive=?1 AND query_id=?2)",
            rusqlite::params![reader.archive, action.query_id],
        )
        .map_err(db_err)?;

        let binding = Binding {
            reader,
            query: &query,
            spec: &qrow.spec,
            grant: &grant,
            generation,
            query_epoch: new_epoch,
        };
        let result = self.first_page(&tx, &binding, true)?;
        tx.commit().map_err(db_err)?;
        Ok(result)
    }
}
