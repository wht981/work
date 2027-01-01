//! The original host selection is independent of both the draft resolver
//! and the candidate. It is a ceiling, never a grant or a saved actor.
use super::super::{check_id, fingerprint};
use crate::coordination::{
    hidden, invalid, stale, ActorContext, CoordResult, CoordinationDomain, ProposalDraft,
};
use handoff::api::coordination::ProposeCoordination;
use std::collections::HashMap;

pub(crate) struct DirectorInput {
    pub(super) request_id: String,
    draft_ref: String,
    draft: ProposalDraft,
    sources: HashMap<String, String>,
    targets: HashMap<String, String>,
    review: bool,
}

fn versions(pairs: &[(&str, &str)]) -> CoordResult<HashMap<String, String>> {
    let mut result = HashMap::new();
    for &(id, version) in pairs {
        check_id(id, "reference")?;
        check_id(version, "version")?;
        if result.insert(id.into(), version.into()).is_some() {
            return Err(invalid("同一引用只能绑定一个版本。"));
        }
    }
    Ok(result)
}

// Bind the exact caller for authorization and replay. Only the journal's
// uniqueness key omits the transport source and actor kind.
pub(super) fn request_id(actor: &ActorContext, draft_ref: &str) -> CoordResult<String> {
    fingerprint(&(
        "DirectorIntent",
        &actor.source_id,
        &actor.account_id,
        &actor.profile_id,
        &actor.actor_kind,
        &actor.user_id,
        draft_ref,
    ))
}

impl CoordinationDomain<'_> {
    /// Call with the original verified selection before consulting any
    /// candidate. No actor permissions or candidate text cross this boundary.
    pub(crate) fn bind_director_input(
        &self,
        actor: &ActorContext,
        draft_ref: &str,
        original: &ProposalDraft,
        sources: &[(&str, &str)],
        targets: &[(&str, &str)],
        requested_tools: &[&str],
    ) -> CoordResult<DirectorInput> {
        self.require_actor(actor, "read")?;
        check_id(draft_ref, "draftRef")?;
        check_id(&actor.account_id, "accountId")?;
        check_id(&actor.profile_id, "profileId")?;
        if !actor.has("write")
            || original.origin_kind != "director"
            || !requested_tools.contains(&"read")
            || !self.facts.can_read_scope(actor, &original.scope_ref)
            || !self.facts.can_write_scope(actor, &original.scope_ref)
            || !self.facts.verify_origin(
                actor,
                &original.origin_kind,
                &original.origin_ref,
                original.bot_id.as_deref(),
            )
        {
            return Err(hidden());
        }
        Ok(DirectorInput {
            request_id: request_id(actor, draft_ref)?,
            draft_ref: draft_ref.into(),
            draft: original.clone(),
            sources: versions(sources)?,
            targets: versions(targets)?,
            review: requested_tools.contains(&"review"),
        })
    }
}

impl DirectorInput {
    pub(super) fn request(&self) -> ProposeCoordination {
        ProposeCoordination {
            request_id: self.request_id.clone(),
            draft_ref: self.draft_ref.clone(),
            supersedes_id: None,
            expected_revision: 0,
        }
    }

    pub(super) fn verify(&self, actor: &ActorContext, live: &ProposalDraft) -> CoordResult<()> {
        if self.request_id != request_id(actor, &self.draft_ref)? || self.draft != *live {
            return Err(hidden());
        }
        Ok(())
    }

    pub(super) fn source(&self, id: &str, version: &str) -> CoordResult<()> {
        require_version(&self.sources, id, version)
    }

    pub(super) fn target(
        &self,
        id: &str,
        version: &str,
        intent: super::intent::Intent,
    ) -> CoordResult<()> {
        if intent != super::intent::Intent::MessageTask && !self.review {
            return Err(hidden());
        }
        require_version(&self.targets, id, version)
    }
}

fn require_version(versions: &HashMap<String, String>, id: &str, version: &str) -> CoordResult<()> {
    if versions.get(id).ok_or_else(hidden)? != version {
        return Err(stale("引用与原始选择的版本不一致，请重新核实。"));
    }
    Ok(())
}
