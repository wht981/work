use super::{db_err, invalid, store, DResult, EpochChange, EventsDomain, QuarantineEntry};
use rusqlite::OptionalExtension;

impl EventsDomain<'_> {
    /// 设置保留窗口下界并实际清理窗口外依据：日志、去重/隔离指纹、批次
    /// 缓存与订阅进度。游标位置 < 下界即失效（reset）。
    pub fn prune_before(&mut self, seq: i64) -> DResult<()> {
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let current = store::get_meta(&tx, "retention_floor", 0).map_err(db_err)?;
        let floor = current.max(seq);
        store::set_meta(&tx, "retention_floor", floor).map_err(db_err)?;
        if floor > 0 {
            tx.execute("DELETE FROM events_seen WHERE seq < ?1", [floor])
                .map_err(db_err)?;
            tx.execute(
                "DELETE FROM events_quarantine WHERE record_seq < ?1",
                [floor],
            )
            .map_err(db_err)?;
            tx.execute("DELETE FROM events_log WHERE seq < ?1", [floor])
                .map_err(db_err)?;
            // 清理后新游标基线取 max(MAX(seq), floor)；递增 sqlite_sequence
            // 保证下一条日志 seq > floor，不会被新快照游标跳过。
            tx.execute(
                "UPDATE sqlite_sequence SET seq = ?1 WHERE name='events_log' AND seq < ?1",
                [floor],
            )
            .map_err(db_err)?;
            let has_seq: bool = tx
                .query_row(
                    "SELECT 1 FROM sqlite_sequence WHERE name='events_log'",
                    [],
                    |_| Ok(true),
                )
                .optional()
                .map_err(db_err)?
                .unwrap_or(false);
            if !has_seq {
                tx.execute(
                    "INSERT INTO sqlite_sequence(name, seq) VALUES('events_log', ?1)",
                    [floor],
                )
                .map_err(db_err)?;
            }
            tx.execute(
                "DELETE FROM events_batches WHERE next_cursor_id IN (
                    SELECT id FROM events_cursors WHERE position < ?1)",
                [floor],
            )
            .map_err(db_err)?;
            tx.execute(
                "DELETE FROM events_subscription_progress WHERE cursor_id IN (
                    SELECT id FROM events_cursors WHERE position < ?1)",
                [floor],
            )
            .map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    pub fn quarantine_entries(&self) -> DResult<Vec<QuarantineEntry>> {
        let mut stmt = self
            .db
            .prepare(
                "SELECT archive, source, account, event_id, reason, fingerprint
                 FROM events_quarantine ORDER BY seq ASC",
            )
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(QuarantineEntry {
                    archive: r.get(0)?,
                    source: r.get(1)?,
                    account: r.get(2)?,
                    event_id: r.get(3)?,
                    reason: r.get(4)?,
                    fingerprint: r.get(5)?,
                })
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(db_err)?);
        }
        Ok(out)
    }

    pub fn subscription_state(&self, subscription_id: &str) -> DResult<Option<String>> {
        self.db
            .query_row(
                "SELECT state FROM events_subscriptions WHERE id=?1",
                [subscription_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)
    }

    pub fn epoch_changes(&self) -> DResult<Vec<EpochChange>> {
        let mut stmt = self
            .db
            .prepare("SELECT generation, kind, at_epoch FROM events_epochs ORDER BY seq ASC")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(EpochChange {
                    generation: r.get(0)?,
                    kind: r.get(1)?,
                    at: r.get(2)?,
                })
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(db_err)?);
        }
        Ok(out)
    }

    /// 连接/服务代次切换：递增总代次，旧订阅转 closed，旧游标因代次不匹配
    /// 被拒绝；旧代事件在 ingest 入口被忽略且不污染新代。
    pub fn rotate_epoch(&mut self, kind: &str) -> DResult<i64> {
        if !matches!(kind, "connection" | "service") {
            return Err(invalid("epoch 类型必须为 connection 或 service"));
        }
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let generation = store::get_meta(&tx, "generation", 1).map_err(db_err)? + 1;
        store::set_meta(&tx, "generation", generation).map_err(db_err)?;
        let epoch_key = if kind == "connection" {
            "connection_epoch"
        } else {
            "service_epoch"
        };
        store::next_meta(&tx, epoch_key).map_err(db_err)?;
        tx.execute(
            "INSERT INTO events_epochs(kind, generation, at_epoch) VALUES(?1, ?2, ?3)",
            rusqlite::params![kind, generation, self.now],
        )
        .map_err(db_err)?;
        tx.execute(
            "UPDATE events_subscriptions SET state='closed' WHERE state != 'closed'",
            [],
        )
        .map_err(db_err)?;
        tx.execute("DELETE FROM events_batches", [])
            .map_err(db_err)?;
        tx.execute("DELETE FROM events_subscription_progress", [])
            .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(generation)
    }
}
