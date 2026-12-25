//! The embedded core owns all persistence. A desktop without execution ports
//! can only read and edit the local handoff.
pub mod chat;
pub mod compose;
pub mod coordination;
pub mod delivery;
pub mod dispatch;
pub mod events;
mod execution;
pub mod harness;
mod judgment;
pub(crate) mod ledger;
pub mod materials;
pub mod project;
mod reports;
mod storage;
use anyhow::Result;
pub use execution::Outcome;
use handoff::{Decision, Reading, Report, Scene, Snapshot};
pub use judgment::{Judgment, Supporter};
pub use reports::Imported;
use std::path::Path;

pub struct Core<P = (), W = ()> {
    db: rusqlite::Connection,
    pool: P,
    wire: W,
}
impl Core {
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self {
            db: storage::open(path)?,
            pool: (),
            wire: (),
        })
    }
    #[cfg(test)]
    fn memory() -> Result<Self> {
        Ok(Self {
            db: storage::memory()?,
            pool: (),
            wire: (),
        })
    }
    /// Only trusted callers can assemble an execution-capable core.
    pub fn with_ports<P: handoff::Pool, W: handoff::Connection>(
        self,
        pool: P,
        wire: W,
    ) -> Core<P, W> {
        Core {
            db: self.db,
            pool,
            wire,
        }
    }
}
impl<P, W> Core<P, W> {
    pub fn read(&self) -> Result<Snapshot> {
        let tx = self.db.unchecked_transaction()?;
        let snapshot = reports::read(&tx)?;
        tx.commit()?;
        Ok(snapshot)
    }
    pub fn reading(&self) -> Result<Reading> {
        Ok(Reading {
            snapshot: self.read()?,
            protocol: handoff::PROTOCOL,
            paper: reports::paper(&self.db)?,
        })
    }
    pub fn select(&mut self, expected: i64, event: &str) -> Result<Snapshot> {
        reports::select(&mut self.db, expected, event)
    }
    pub fn save(
        &mut self,
        expected: i64,
        scene: &Scene,
        decision: Option<&Decision>,
    ) -> Result<i64> {
        reports::save(&mut self.db, expected, scene, decision)
    }
    pub fn import(&mut self, report: &Report) -> Result<Imported> {
        reports::import(&self.db, report)
    }
    /// Tombstone one delivered report. The material, draft and the other
    /// report stay readable; the removed one reads as missing.
    pub fn remove_report(&mut self, source: &str, account: &str, event: &str) -> Result<bool> {
        reports::remove(&mut self.db, source, account, event)
    }
    /// Tombstone every report delivered by one source account.
    pub fn remove_source(&mut self, source: &str, account: &str) -> Result<usize> {
        reports::remove_source(&mut self.db, source, account)
    }
    /// A trusted source replaces the open material with a new version.
    pub fn replace_material(&mut self, identity: &str, version: &str, content: &str) -> Result<()> {
        reports::replace_material(&mut self.db, identity, version, content)
    }
    /// The candidate judgment over the current review group.
    pub fn judgment(&self) -> Result<Judgment> {
        judgment::judge(&self.db)
    }
    /// The Director proposes a simple explicit relation; the core verifies
    /// it against stored facts and records whether it held.
    pub fn propose(&mut self, relation: &str, note: &str) -> Result<bool> {
        judgment::propose(&mut self.db, relation, note)
    }
}
#[cfg(test)]
mod boundary;
#[cfg(test)]
mod judgment_tests;
#[cfg(test)]
mod records_tests;
