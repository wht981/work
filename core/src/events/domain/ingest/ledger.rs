//! 同一事件由档案、来源、账户及事件号定位。批内记录先暂存，随投影一起落库。
use super::super::{db_err, envelope::NormalizedEnvelope, DResult, IngestOutcome, QuarantineEntry};
use rusqlite::{Connection, OptionalExtension, Transaction};
use std::collections::{HashMap, HashSet};

type SeenKey = (String, String, String, String);

#[derive(Default)]
pub(super) struct Ledger {
    persisted: HashMap<SeenKey, Option<String>>,
    pending: HashMap<SeenKey, String>,
    quarantine_keys: HashSet<(SeenKey, &'static str, String)>,
    quarantines: Vec<QuarantineEntry>,
}

pub(super) struct Candidate {
    key: SeenKey,
    fingerprint: String,
}

pub(super) enum Decision {
    Skip(IngestOutcome),
    Project(Candidate),
}

impl Ledger {
    pub fn check(&mut self, db: &Connection, n: &NormalizedEnvelope) -> DResult<Decision> {
        let seen_key: SeenKey = (
            n.archive.clone(),
            n.source.clone(),
            n.account.clone(),
            n.event_id.clone(),
        );
        let immutable_fingerprint = content_fingerprint(&n.content);

        if !self.persisted.contains_key(&seen_key) {
            let existing: Option<String> = db
                .query_row(
                    "SELECT fingerprint FROM events_seen
                         WHERE archive=?1 AND source=?2 AND account=?3 AND event_id=?4",
                    rusqlite::params![n.archive, n.source, n.account, n.event_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err)?;
            self.persisted.insert(seen_key.clone(), existing);
        }

        let candidate = Candidate {
            key: seen_key,
            fingerprint: immutable_fingerprint,
        };
        let previous = self.persisted[&candidate.key]
            .as_ref()
            .or_else(|| self.pending.get(&candidate.key));
        let Some(previous) = previous else {
            return Ok(Decision::Project(candidate));
        };
        let outcome = if previous == &candidate.fingerprint {
            IngestOutcome::Replayed
        } else {
            let reason = "same-event-different-content";
            self.quarantine(&candidate, reason);
            IngestOutcome::Quarantined {
                reason: reason.into(),
            }
        };
        Ok(Decision::Skip(outcome))
    }

    pub fn accept(&mut self, candidate: Candidate) {
        self.pending.insert(candidate.key, candidate.fingerprint);
    }

    pub fn quarantine(&mut self, candidate: &Candidate, reason: &'static str) {
        let Candidate { key, fingerprint } = candidate;
        if self
            .quarantine_keys
            .insert((key.clone(), reason, fingerprint.clone()))
        {
            self.quarantines.push(QuarantineEntry {
                archive: key.0.clone(),
                source: key.1.clone(),
                account: key.2.clone(),
                event_id: key.3.clone(),
                reason: reason.to_string(),
                fingerprint: fingerprint.clone(),
            });
        }
    }

    pub fn has_conflict(&self) -> bool {
        !self.quarantines.is_empty()
    }

    pub fn write_seen(&self, tx: &Transaction<'_>, record_seq: i64) -> DResult<()> {
        for (key, fingerprint) in &self.pending {
            tx.execute(
                "INSERT INTO events_seen(
                    archive, source, account, event_id, fingerprint, seq)
                 VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(archive, source, account, event_id)
                 DO UPDATE SET fingerprint=excluded.fingerprint, seq=excluded.seq",
                rusqlite::params![key.0, key.1, key.2, key.3, fingerprint, record_seq],
            )
            .map_err(db_err)?;
        }

        Ok(())
    }

    pub fn write_quarantine(&self, tx: &Transaction<'_>, record_seq: i64) -> DResult<()> {
        for q in &self.quarantines {
            tx.execute(
                "INSERT OR IGNORE INTO events_quarantine(
                    archive, source, account, event_id, reason, fingerprint, record_seq)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)",
                rusqlite::params![
                    q.archive,
                    q.source,
                    q.account,
                    q.event_id,
                    q.reason,
                    q.fingerprint,
                    record_seq
                ],
            )
            .map_err(db_err)?;
        }

        Ok(())
    }
}

/// 去重/隔离台账只保存内容指纹，不落事件载荷、摘要或旧正文。
pub(in crate::events::domain) fn content_fingerprint(text: &str) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x9e37_79b9_7f4a_7c15;
    for (index, byte) in text.bytes().enumerate() {
        h1 ^= byte as u64;
        h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
        h2 = h2.rotate_left(7) ^ ((byte as u64) | ((index as u64) << 8));
        h2 = h2.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    }
    h1 ^= text.len() as u64;
    h2 ^= (text.len() as u64).rotate_left(29);
    format!("{h1:016x}{h2:016x}")
}
