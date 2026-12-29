//! 先在内存按到达顺序完成整批判断。只有 commit 可以提交，子模块只借用事务。
mod ledger;
pub(super) use ledger::content_fingerprint;
mod projection;
mod snapshot;
mod stream;
pub use stream::MessageStream;

use super::{
    current_log_head, db_err, envelope::NormalizedEnvelope, DResult, Failure, IngestOutcome,
    SnapshotReadPort,
};
use ledger::{Decision, Ledger};
use projection::Projection;
use rusqlite::Connection;
pub(crate) use snapshot::{link_anchor_row_key, link_key};

#[derive(Default)]
pub(super) struct Batch {
    ledger: Ledger,
    projection: Projection,
    outcomes: Vec<IngestOutcome>,
    has_link: bool,
}

impl Batch {
    pub fn stage(
        &mut self,
        db: &Connection,
        snapshots: &dyn SnapshotReadPort,
        generation: i64,
        event: &NormalizedEnvelope,
    ) -> DResult<()> {
        if event.epoch.is_some_and(|epoch| epoch != generation) {
            self.outcomes.push(IngestOutcome::IgnoredOldEpoch);
            return Ok(());
        }
        // 重放也须获得完整快照。仅新事件可以改变投影，包括关联的旧锚点清理。
        let snapshot = snapshot::read(snapshots, event)?;
        self.stage_snapshot(db, event, snapshot)
    }

    fn stage_snapshot(
        &mut self,
        db: &Connection,
        event: &NormalizedEnvelope,
        snapshot: snapshot::Snapshot,
    ) -> DResult<()> {
        self.has_link |= snapshot.link.is_some();
        let result = match self.ledger.check(db, event)? {
            Decision::Skip(outcome) => outcome,
            Decision::Project(candidate) => {
                let delta = self.projection.apply(db, event, snapshot)?;
                if delta.conflict {
                    self.ledger
                        .quarantine(&candidate, projection::REVISION_CONFLICT);
                }
                if delta.remember {
                    self.ledger.accept(candidate);
                }
                delta.outcome(&event.event_id)
            }
        };
        self.outcomes.push(result);
        Ok(())
    }

    fn commit_quarantine(self, db: &Connection) -> DResult<()> {
        let tx = db.unchecked_transaction().map_err(db_err)?;
        self.ledger.write_quarantine(&tx, current_log_head(&tx)?)?;
        tx.commit().map_err(db_err)
    }

    pub fn commit(self, db: &Connection, generation: i64, now: i64) -> DResult<Vec<IngestOutcome>> {
        // 关联批次含冲突时只提交隔离证据。其它失败一律回滚。
        if self.has_link && self.outcomes.len() > 1 && self.ledger.has_conflict() {
            self.commit_quarantine(db)?;
            return Err(Failure::Conflict(
                "关联批次含冲突隔离，整批回滚".to_string(),
            ));
        }
        let tx = db.unchecked_transaction().map_err(db_err)?;
        let txn_seq = self.projection.write(&tx, generation, now)?;
        let record_seq = current_log_head(&tx)?;
        self.ledger.write_seen(&tx, record_seq)?;
        self.ledger.write_quarantine(&tx, record_seq)?;
        let mut outcomes = self.outcomes;
        if txn_seq != 0 {
            for outcome in &mut outcomes {
                if let IngestOutcome::Applied { txn, .. } = outcome {
                    *txn = txn_seq;
                }
            }
        }
        tx.commit().map_err(db_err)?;
        Ok(outcomes)
    }
}
