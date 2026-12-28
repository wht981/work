//! Offline, local-only context handoff. No session restore, grant consumption,
//! delivery or dispatch. A verified selection still requires explicit submission
//! through the owning domains with their live checks.
//!
//! Until registration by the integration owner, run from the task root with
//! `sh core/src/compose/context/check.sh`. The authority is a fixture for
//! message provenance, the current target and target-specific consent.

mod read;

#[cfg(test)]
mod tests;

use super::SessionPrincipal;
use crate::Core;
use handoff::api::files::Reference;

/// Trusted, current choice from Chat/Session. Advance selection on every
/// retarget, including a return to the original session or a new route.
#[derive(Clone)]
pub(super) struct Targets {
    pub source_session_id: String,
    pub target_session_id: String,
    pub selection: i64,
}

/// Narrow local lookups only. Never accept these facts from a page. A message
/// needs a verified binding even when ReadChat/detail has no historical route.
/// A missing or uncertain binding (including unknown ownership) fails closed.
pub(super) trait Authority {
    fn current(&self, principal: &SessionPrincipal, chat_id: &str) -> Option<Targets>;
    fn message_session(&self, chat_id: &str, id: &str, revision: i64) -> Option<String>;

    /// Check the exact actor, purpose, endpoints, version and range against
    /// disclose_ref. Return a fresh revision on regrant, None on expiry,
    /// withdrawal, scope mismatch or uncertainty. This never spends a grant.
    fn approval_revision(&self, scope: &Scope, item: &Selection, now: i64) -> Option<i64>;
}

#[derive(PartialEq)]
pub(super) struct Endpoint {
    pub session_id: String,
    pub revision: i64,
    pub harness_id: String,
    pub harness_revision: i64,
    pub source_id: String,
    pub account_id: String,
    pub profile_id: String,
}

#[derive(PartialEq)]
pub(super) struct Scope {
    pub chat_id: String,
    pub source: Endpoint,
    pub target: Endpoint,
    pub selection: i64,
    pub actor: String,
    pub actor_kind: String,
    pub user: String,
    pub archive: String,
    pub scope_id: String,
    pub purpose: String,
    pub disclose_ref: Option<String>,
    grant_revision: i64,
}

/// Message offsets use a half-open UTF-16 range. A material selection pins
/// the original source, reference, revision, version and exact range.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Selection {
    Message {
        id: String,
        revision: i64,
        start: i64,
        end: i64,
    },
    Material(Reference),
}

#[derive(Debug, PartialEq)]
pub(super) enum Exclusion {
    Unavailable,
    VersionChanged,
    InvalidRange,
    NotApproved,
    Duplicate,
}

#[derive(Debug, PartialEq)]
pub(super) struct Stale;

#[derive(PartialEq)]
struct Approval {
    disclosure: i64,
    material_access: Option<i64>,
}

/// Only caller-known positions and safe reasons for exclusions. The pending
/// plan contains no bodies and cannot be edited or reconstructed from IPC.
pub(super) struct Pending {
    scope: Scope,
    approved: Vec<(Selection, Approval)>,
    excluded: Vec<(usize, Exclusion)>,
}

impl Pending {
    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    pub fn included(&self) -> impl Iterator<Item = &Selection> {
        self.approved.iter().map(|(item, _)| item)
    }

    pub fn excluded(&self) -> &[(usize, Exclusion)] {
        &self.excluded
    }
}

/// Transient local result. Do not serialize, persist or log the excerpts.
pub(super) struct Verified {
    pub scope: Scope,
    pub items: Vec<(Selection, String)>,
}

/// One trusted read at a time. Rebind the principal and clock for verification.
pub(super) struct ContextReader<'a, P = (), W = ()> {
    pub core: &'a Core<P, W>,
    pub principal: &'a SessionPrincipal,
    pub now: i64,
    pub authority: &'a dyn Authority,
}

impl<P, W> ContextReader<'_, P, W> {
    pub fn prepare_context(
        self,
        chat_id: &str,
        selected: &[Selection],
        disclose_ref: Option<&str>,
    ) -> Result<Pending, Stale> {
        let scope = self.scope(chat_id, disclose_ref)?;
        let mut approved = Vec::new();
        let mut excluded = Vec::new();
        for (index, item) in selected.iter().enumerate() {
            if selected[..index].contains(item) {
                excluded.push((index, Exclusion::Duplicate));
                continue;
            }
            match self.check(&scope, item) {
                Ok((approval, _)) => approved.push((item.clone(), approval)),
                Err(reason) => excluded.push((index, reason)),
            }
        }
        Ok(Pending {
            scope,
            approved,
            excluded,
        })
    }

    /// Use a freshly bound reader and clock. Only re-read the frozen, approved
    /// subset. Any failure discards the entire result, including earlier items.
    pub fn verify_context(self, pending: Pending) -> Result<Verified, Stale> {
        if pending.approved.is_empty() {
            return Err(Stale);
        }
        let scope = self.scope(
            &pending.scope.chat_id,
            pending.scope.disclose_ref.as_deref(),
        )?;
        if scope != pending.scope {
            return Err(Stale);
        }
        let mut items = Vec::with_capacity(pending.approved.len());
        for (item, prior) in pending.approved {
            let (approval, excerpt) = self.check(&scope, &item).map_err(|_| Stale)?;
            if prior != approval {
                return Err(Stale);
            }
            items.push((item, excerpt));
        }
        Ok(Verified { scope, items })
    }
}
