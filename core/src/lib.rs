//! The embedded core owns all persistence. A desktop without execution ports
//! can only read and edit the local handoff.
mod execution;
mod reports;
mod storage;
use anyhow::Result;
pub use execution::Outcome;
use handoff::{Decision, Reading, Report, Scene, Snapshot};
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
            paper: handoff::sample().paper,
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
}
#[cfg(test)]
mod boundary;
#[cfg(test)]
mod records_tests;
