//! Permission gate. Every outbound business frame passes `check` first;
//! denial happens before any byte is written. The gate is fail-closed: a
//! permit it never saw is not permitted.
use handoff::Route;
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
    /// Permit content or approval route differs from the issued target.
    TargetMismatch,
}

#[derive(Default)]
pub struct Gate {
    now: i64,
    attached: bool,
    grants: BTreeMap<String, Grant>,
    // Fresh for each connection. A grant captures the server request at
    // issuance, not whichever route is selected when the answer arrives.
    pending: BTreeMap<String, Route>,
}

struct Grant {
    issued: Permit,
    request: Option<String>,
    revision: u64,
    revoked: bool,
}

impl Gate {
    pub fn at(now: i64) -> Self {
        Gate {
            now,
            ..Self::default()
        }
    }
    // A gate moved out of a previous Session must not let matching server
    // request ids in a replacement instance inherit its write authority.
    pub(crate) fn attach(&mut self) {
        if self.attached {
            self.fence_writes();
        }
        self.attached = true;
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
    /// Legacy Answer permits bind only when a single pending request matches.
    /// No match or several matches leave the permit unusable for answers.
    pub fn issue(&mut self, permit: &Permit) {
        let request = match &permit.scope {
            Scope::Answer { approval } => {
                let mut candidates = self
                    .pending
                    .iter()
                    .filter(|(_, r)| r.thread == permit.thread && r.approval == *approval);
                match (candidates.next(), candidates.next()) {
                    (Some((id, _)), None) => Some(id.clone()),
                    _ => None,
                }
            }
            _ => None,
        };
        let _ = self.record(permit, request);
    }

    /// Issue against an explicit pending route, even when the thread has
    /// multiple approvals sharing the same approval id.
    pub fn issue_for_approval(&mut self, permit: &Permit, route: &Route) -> Result<(), GateError> {
        let Scope::Answer { approval } = &permit.scope else {
            return Err(GateError::TargetMismatch);
        };
        if permit.thread != route.thread || approval != &route.approval {
            return Err(GateError::TargetMismatch);
        }
        let id = self
            .pending
            .iter()
            .find_map(|(id, r)| (r == route).then(|| id.clone()))
            .ok_or(GateError::TargetMismatch)?;
        self.record(permit, Some(id))
    }

    fn record(&mut self, permit: &Permit, request: Option<String>) -> Result<(), GateError> {
        if self
            .grants
            .get(&permit.id)
            .is_some_and(|grant| grant.revision >= permit.revision)
        {
            return Err(GateError::RevisionMismatch);
        }
        self.grants.insert(
            permit.id.clone(),
            Grant {
                issued: permit.clone(),
                request,
                revision: permit.revision,
                revoked: false,
            },
        );
        Ok(())
    }

    pub(crate) fn register(&mut self, id: String, route: Route) {
        self.pending.insert(id, route);
    }

    pub(crate) fn pending_route(&self, id: &str) -> Option<&Route> {
        self.pending.get(id)
    }

    pub(crate) fn withdraw_request(&mut self, id: &str) -> Option<Route> {
        self.pending.remove(id)
    }

    pub(crate) fn retire(&mut self, route: &Route) {
        self.pending.retain(|_, r| r != route);
    }

    pub(crate) fn request_for(&self, permit: &Permit, route: &Route) -> Option<&str> {
        let id = self.grants.get(&permit.id)?.request.as_deref()?;
        (self.pending.get(id)? == route).then_some(id)
    }

    /// Revoke a grant. The revision moves, so even a re-signed snapshot of
    /// the old revision is rejected afterwards.
    pub fn revoke(&mut self, id: &str) {
        if let Some(grant) = self.grants.get_mut(id) {
            grant.revision = grant.revision.saturating_add(1);
            grant.revoked = true;
        }
    }
    // Check already succeeded. Reuse requires issuance at a newer revision.
    pub(crate) fn consume(&mut self, permit: &Permit) {
        if let Some(grant) = self.grants.get_mut(&permit.id) {
            grant.revoked = true;
        }
    }

    // A replacement connection needs fresh authority for every effect.
    pub(crate) fn fence_writes(&mut self) {
        self.pending.clear();
        for grant in self.grants.values_mut() {
            if !matches!(
                grant.issued.scope,
                Scope::ReadHistory | Scope::Reconcile { .. }
            ) {
                grant.revoked = true;
            }
        }
    }

    // A new process must not inherit even a read permission. Keep revision
    // high-water marks so an old snapshot cannot be re-issued there.
    pub(crate) fn fence_instance(&mut self) {
        self.pending.clear();
        for grant in self.grants.values_mut() {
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
        if self.now >= grant.issued.expires || self.now >= permit.expires {
            return Err(GateError::Expired);
        }
        if permit != &grant.issued
            || permit.account != account
            || permit.profile != profile
            || permit.thread != thread
        {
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
