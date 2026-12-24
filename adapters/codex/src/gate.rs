//! Permission gate. Every outbound business frame passes `check` first;
//! denial happens before any byte is written. The gate is fail-closed: a
//! permit it never saw is not permitted.
use std::collections::BTreeMap;

/// What a permit authorizes, bound to one concrete target. The wire target
/// is taken from the scope itself, so a caller cannot aim a permit at a
/// different turn, attempt or approval than the one it was issued for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Read native history of the bound thread. Never resumes or starts.
    ReadHistory,
    /// One read-only status query for the original attempt.
    Reconcile { attempt: String },
    /// One restricted new turn in the bound thread.
    Execute { turn: String },
    /// Interrupt exactly this turn of the bound thread.
    Interrupt { turn: String },
    /// Answer exactly this pending approval.
    Answer { approval: String },
}

/// A signed permission snapshot handed over by the trusted core. The
/// adapter validates it against its own view; it never looks it up itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Permit {
    pub id: String,
    pub account: String,
    pub profile: String,
    pub thread: String,
    pub scope: Scope,
    pub expires: i64,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateError {
    /// The gate never saw this permit id.
    NotPermitted,
    /// `now >= expires`.
    Expired,
    /// The grant was revoked.
    Revoked,
    /// The permit snapshot is older than the current grant revision.
    RevisionMismatch,
    /// Account, profile or thread differs from the bound target.
    TargetMismatch,
}

#[derive(Default)]
pub struct Gate {
    now: i64,
    grants: BTreeMap<String, Grant>,
}

#[derive(Clone, Copy)]
struct Grant {
    revision: u64,
    revoked: bool,
}

impl Gate {
    pub fn at(now: i64) -> Self {
        Gate {
            now,
            grants: BTreeMap::new(),
        }
    }
    pub fn advance(&mut self, now: i64) {
        self.now = now;
    }
    /// Record a freshly issued permit. Mirrors the core signing a grant.
    /// Revision is a high-water mark: only a strictly newer snapshot
    /// (re-)activates a grant. A snapshot at or below the highest revision
    /// ever seen is ignored, so re-issuing an old snapshot can never
    /// reactivate a revoked grant; re-granting requires the trusted core to
    /// issue a strictly higher revision.
    pub fn issue(&mut self, permit: &Permit) {
        match self.grants.get_mut(&permit.id) {
            Some(grant) if permit.revision > grant.revision => {
                *grant = Grant {
                    revision: permit.revision,
                    revoked: false,
                };
            }
            Some(_) => {}
            None => {
                self.grants.insert(
                    permit.id.clone(),
                    Grant {
                        revision: permit.revision,
                        revoked: false,
                    },
                );
            }
        }
    }
    /// Revoke a grant. The revision moves, so even a re-signed snapshot of
    /// the old revision is rejected afterwards.
    pub fn revoke(&mut self, id: &str) {
        if let Some(grant) = self.grants.get_mut(id) {
            grant.revision += 1;
            grant.revoked = true;
        }
    }
    /// Validate before any frame is emitted.
    pub fn check(
        &self,
        permit: &Permit,
        account: &str,
        profile: &str,
        thread: &str,
    ) -> Result<(), GateError> {
        let Some(grant) = self.grants.get(&permit.id) else {
            return Err(GateError::NotPermitted);
        };
        if grant.revoked {
            return Err(GateError::Revoked);
        }
        if grant.revision != permit.revision {
            return Err(GateError::RevisionMismatch);
        }
        if self.now >= permit.expires {
            return Err(GateError::Expired);
        }
        if permit.account != account || permit.profile != profile || permit.thread != thread {
            return Err(GateError::TargetMismatch);
        }
        Ok(())
    }
}

#[test]
fn gate_denies_before_any_frame() {
    let mut gate = Gate::at(10);
    let permit = Permit {
        id: "g1".into(),
        account: "acc".into(),
        profile: "p".into(),
        thread: "t".into(),
        scope: Scope::ReadHistory,
        expires: 20,
        revision: 1,
    };
    assert_eq!(
        gate.check(&permit, "acc", "p", "t"),
        Err(GateError::NotPermitted)
    );
    gate.issue(&permit);
    assert_eq!(gate.check(&permit, "acc", "p", "t"), Ok(()));
    assert_eq!(
        gate.check(&permit, "other", "p", "t"),
        Err(GateError::TargetMismatch)
    );
    assert_eq!(
        gate.check(&permit, "acc", "p", "other-thread"),
        Err(GateError::TargetMismatch)
    );
    let mut stale = permit.clone();
    stale.revision = 0;
    assert_eq!(
        gate.check(&stale, "acc", "p", "t"),
        Err(GateError::RevisionMismatch)
    );
    gate.advance(20);
    assert_eq!(
        gate.check(&permit, "acc", "p", "t"),
        Err(GateError::Expired)
    );
    gate.advance(10);
    gate.revoke("g1");
    assert_eq!(
        gate.check(&permit, "acc", "p", "t"),
        Err(GateError::Revoked)
    );
    // Re-issuing the revoked snapshot (or an even older one) is ignored:
    // revision is a high-water mark and cannot reactivate the grant.
    gate.issue(&permit);
    assert_eq!(
        gate.check(&permit, "acc", "p", "t"),
        Err(GateError::Revoked)
    );
    let mut older = permit.clone();
    older.revision = 0;
    gate.issue(&older);
    assert_eq!(
        gate.check(&permit, "acc", "p", "t"),
        Err(GateError::Revoked)
    );
    // Only a strictly higher revision is a legitimate new grant; the stale
    // snapshot then fails as a revision mismatch.
    let mut renewed = permit.clone();
    renewed.revision = 3;
    gate.issue(&renewed);
    assert_eq!(gate.check(&renewed, "acc", "p", "t"), Ok(()));
    assert_eq!(
        gate.check(&permit, "acc", "p", "t"),
        Err(GateError::RevisionMismatch)
    );
}
