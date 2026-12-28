//! 在同一批中逐行保留最新事实和可见投影，日志按首次变化的顺序写入最终值。
use super::super::{
    db_err, envelope::NormalizedEnvelope, load_current, DResult, Failure, IngestOutcome, RowFact,
};
use super::snapshot::{LinkSet, Snapshot};
use rusqlite::{Connection, OptionalExtension, Transaction};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
struct DirtyRow {
    archive: String,
    row_id: String,
    old: Option<RowFact>,
    new: Option<RowFact>,
    final_fact: RowFact,
}

type RowKey = (String, String);

pub(super) const REVISION_CONFLICT: &str = "same-revision-different-content";

#[derive(Default)]
pub(super) struct Delta {
    rows: Vec<String>,
    pub conflict: bool,
    pub remember: bool,
    stale: bool,
}

impl Delta {
    // 仅含冲突行的普通通知不占用事件号。迟到或相同的行仍需去重。
    fn accepts(&mut self, current: Option<&RowFact>, fact: &RowFact) -> bool {
        if let Some(old) = current {
            if fact.revision < old.revision {
                self.stale = true;
                self.remember = true;
                return false;
            }
            // 保留墓碑在同修订重新进入的例外（锚点恢复）。
            if fact.revision == old.revision && (!old.deleted || fact.deleted) {
                self.remember |= old == fact;
                self.conflict |= old != fact;
                return false;
            }
        }
        self.remember = true;
        true
    }

    pub fn outcome(self, event_id: &str) -> IngestOutcome {
        if !self.rows.is_empty() {
            IngestOutcome::Applied {
                event_id: event_id.into(),
                row_ids: self.rows,
                txn: 0,
            }
        } else if self.conflict {
            IngestOutcome::Quarantined {
                reason: REVISION_CONFLICT.into(),
            }
        } else if self.stale {
            IngestOutcome::Stale
        } else {
            IngestOutcome::Unchanged
        }
    }
}

struct RowState {
    current: Option<RowFact>,
    visible: Option<RowFact>,
}

#[derive(Default)]
pub(super) struct Projection {
    cache: HashMap<RowKey, RowState>,
    current_writes: HashMap<RowKey, RowFact>,
    dirty: HashMap<RowKey, DirtyRow>,
    dirty_order: Vec<RowKey>,
}

impl Projection {
    fn load(&mut self, db: &Connection, key: &RowKey) -> DResult<&RowState> {
        if !self.cache.contains_key(key) {
            self.cache.insert(
                key.clone(),
                RowState {
                    current: load_current(db, &key.0, &key.1)?,
                    visible: load_projection(db, &key.0, &key.1)?,
                },
            );
        }
        Ok(&self.cache[key])
    }

    fn replace(&mut self, key: RowKey, fact: RowFact, delta: &mut Delta) {
        let state = self
            .cache
            .get_mut(&key)
            .expect("row loaded before replacement");
        state.current = Some(fact.clone());
        self.current_writes.insert(key.clone(), fact.clone());
        let new = if fact.deleted {
            None
        } else if state.visible.as_ref().is_some_and(|old| {
            !old.summary_visible && !fact.summary_visible && private_only_equal(old, &fact)
        }) {
            // 私有字段变化只推进当前事实。
            return;
        } else {
            Some(fact.clone())
        };
        if state.visible == new {
            return;
        }
        let old = std::mem::replace(&mut state.visible, new.clone());
        delta.rows.push(key.1.clone());
        if let Some(entry) = self.dirty.get_mut(&key) {
            entry.new = new;
            entry.final_fact = fact;
        } else {
            self.dirty_order.push(key.clone());
            self.dirty.insert(
                key.clone(),
                DirtyRow {
                    archive: key.0,
                    row_id: key.1,
                    old,
                    new,
                    final_fact: fact,
                },
            );
        }
    }

    fn remove_missing_anchors(
        &mut self,
        db: &Connection,
        n: &NormalizedEnvelope,
        link: LinkSet,
        rows: &[RowFact],
        delta: &mut Delta,
    ) -> DResult<()> {
        let base = &link.base;
        let target: HashSet<_> = rows.iter().map(|f| &f.row_id).collect();
        let mut keys = load_link_row_keys(db, &n.archive, base)?;
        for ((archive, id), state) in &self.cache {
            if archive == &n.archive
                && state
                    .visible
                    .iter()
                    .chain(&state.current)
                    .any(|f| &f.source_id == base)
            {
                keys.push(id.clone());
            }
        }
        keys.sort();
        keys.dedup();
        for id in keys {
            if target.contains(&id) {
                continue;
            }
            let key = (n.archive.clone(), id);
            let state = self.load(db, &key)?;
            let Some(template) = state.visible.as_ref().or(state.current.as_ref()) else {
                continue;
            };
            let rev = link
                .revision
                .max(state.current.as_ref().map_or(0, |f| f.revision));
            let tomb = link_tombstone_row(template, base, rev, n.timestamp.clone());
            self.replace(key, tomb, delta);
        }
        Ok(())
    }

    pub fn apply(
        &mut self,
        db: &Connection,
        n: &NormalizedEnvelope,
        snapshot: Snapshot,
    ) -> DResult<Delta> {
        let mut delta = Delta::default();
        if let Some(link) = snapshot.link {
            self.remove_missing_anchors(db, n, link, &snapshot.rows, &mut delta)?;
            delta.remember = true;
        }
        for fact in snapshot.rows {
            let key = (n.archive.clone(), fact.row_id.clone());
            let state = self.load(db, &key)?;
            // 重建只更新最新事实和本查询快照。相同的消息可能尚未发布到共享投影。
            let unpublished = fact.message_sequence().is_some()
                && !fact.deleted
                && state.current.as_ref() == Some(&fact)
                && state.visible.as_ref() != Some(&fact);
            if !delta.accepts(state.current.as_ref(), &fact) && !unpublished {
                continue;
            }
            self.replace(key, fact, &mut delta);
        }
        Ok(delta)
    }

    pub fn write(&self, tx: &Transaction<'_>, generation: i64, now: i64) -> DResult<i64> {
        let mut txn_seq = 0i64;
        if !self.dirty_order.is_empty() {
            tx.execute(
                "INSERT INTO events_txns(generation, at_epoch) VALUES(?1, ?2)",
                rusqlite::params![generation, now],
            )
            .map_err(db_err)?;
            txn_seq = tx.last_insert_rowid();
            for key in &self.dirty_order {
                self.dirty[key].write(tx, txn_seq)?;
            }
        }
        for (key, fact) in &self.current_writes {
            let json = serde_json::to_string(fact)
                .map_err(|e| db_err(format!("当前行序列化失败：{e}")))?;
            tx.execute(
                "INSERT INTO events_current(archive, row_id, fact) VALUES(?1,?2,?3)
                 ON CONFLICT(archive, row_id) DO UPDATE SET fact=excluded.fact",
                rusqlite::params![key.0, key.1, json],
            )
            .map_err(db_err)?;
        }

        Ok(txn_seq)
    }
}

impl DirtyRow {
    fn write(&self, tx: &Transaction<'_>, txn_seq: i64) -> DResult<()> {
        let old_json = match &self.old {
            Some(f) => Some(
                serde_json::to_string(f).map_err(|e| db_err(format!("旧投影序列化失败：{e}")))?,
            ),
            None => None,
        };
        let new_json = match &self.new {
            Some(f) => Some(
                serde_json::to_string(f).map_err(|e| db_err(format!("新投影序列化失败：{e}")))?,
            ),
            None => None,
        };
        let revision = self
            .new
            .as_ref()
            .map(|f| f.revision)
            .unwrap_or(self.final_fact.revision);
        tx.execute(
            "INSERT INTO events_log(
                        txn_seq, archive, row_id, old_fact, new_fact, revision,
                        source_kind, source_id, source_revision)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            rusqlite::params![
                txn_seq,
                self.archive,
                self.row_id,
                old_json,
                new_json,
                revision,
                self.final_fact.source_kind,
                self.final_fact.source_id,
                self.final_fact.source_revision,
            ],
        )
        .map_err(db_err)?;

        match new_json {
            Some(json) => {
                tx.execute(
                    "INSERT INTO events_projection(archive, row_id, fact)
                             VALUES(?1,?2,?3)
                             ON CONFLICT(archive, row_id) DO UPDATE SET fact=excluded.fact",
                    rusqlite::params![self.archive, self.row_id, json],
                )
                .map_err(db_err)?;
                // 已重建查询拥有自己的查询快照；新事件变化同步到
                // 所有重建快照，避免跨查询共享投影被改写。

                tx.execute(
                    "INSERT INTO events_query_snapshots(archive, query_id, row_id, fact)
 SELECT archive, query_id, ?2, ?3 FROM events_queries WHERE archive=?1 AND rebuilt=1
 ON CONFLICT(archive, query_id, row_id) DO UPDATE SET fact=excluded.fact",
                    rusqlite::params![self.archive, self.row_id, json],
                )
                .map_err(db_err)?;
            }
            None => {
                tx.execute(
                    "DELETE FROM events_projection WHERE archive=?1 AND row_id=?2",
                    rusqlite::params![self.archive, self.row_id],
                )
                .map_err(db_err)?;
                tx.execute(
                    "DELETE FROM events_query_snapshots
                             WHERE archive=?1 AND row_id=?2",
                    rusqlite::params![self.archive, self.row_id],
                )
                .map_err(db_err)?;
            }
        }

        Ok(())
    }
}

fn load_projection(conn: &Connection, archive: &str, row_id: &str) -> DResult<Option<RowFact>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT fact FROM events_projection WHERE archive=?1 AND row_id=?2",
            rusqlite::params![archive, row_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    match raw {
        None => Ok(None),
        Some(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| Failure::Unavailable(format!("投影行损坏：{e}"))),
    }
}

fn private_only_equal(old: &RowFact, new: &RowFact) -> bool {
    old.row_id == new.row_id
        && old.source_kind == new.source_kind
        && old.source_id == new.source_id
        && old.provenance == new.provenance
        && old.gaps == new.gaps
        && old.allowed == new.allowed
        && old.version == new.version
        && old.deleted == new.deleted
        && old.summary_visible == new.summary_visible
        && old.audience == new.audience
        && old.modes == new.modes
        && old.due_day == new.due_day
}

fn load_link_row_keys(conn: &Connection, archive: &str, base: &str) -> DResult<Vec<String>> {
    let prefix = format!("{base}@");
    let mut found: HashSet<String> = HashSet::new();
    for table in ["events_projection", "events_current"] {
        let sql = format!(
            "SELECT row_id, fact FROM {table} WHERE archive=?1 AND (row_id=?2 OR instr(row_id, ?3)=1)"
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map(rusqlite::params![archive, base, prefix], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(db_err)?;
        for row in rows {
            let (row_id, text) = row.map_err(db_err)?;
            if let Ok(fact) = serde_json::from_str::<RowFact>(&text) {
                if fact.source_id == base {
                    found.insert(row_id);
                }
            }
        }
    }
    let mut keys: Vec<String> = found.into_iter().collect();
    keys.sort();
    Ok(keys)
}

fn link_tombstone_row(
    old: &RowFact,
    base: &str,
    revision: i64,
    updated_at: Option<String>,
) -> RowFact {
    let rev = revision.max(old.revision);
    RowFact {
        row_id: old.row_id.clone(),
        source_kind: "TaskLink".to_string(),
        source_id: base.to_string(),
        revision: rev,
        source_revision: rev,
        updated_at,
        summary: old.summary.clone(),
        provenance: old.provenance.clone(),
        gaps: old.gaps.clone(),
        allowed: old.allowed.clone(),
        version: None,
        deleted: true,
        summary_visible: old.summary_visible,
        audience: old.audience.clone(),
        modes: old.modes.clone(),
        due_day: old.due_day.clone(),
        anchor_id: old.anchor_id.clone(),
        scope_id: old.scope_id.clone(),
    }
}
