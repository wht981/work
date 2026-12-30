// Local project review for one DiscloseReference. A preview is neither an
// execution grant nor permission to transfer a thread. Only Materials writes
// an attempt, deduplicates its stable request ID and records the receipt.
use crate::compose::SessionPrincipal;
use crate::events::{AccessGrant, Reader};
use crate::materials::{
    DiscloseOutcome, DisclosePort, DiscloseReply, DiscloseRequest, DiscloseVerdict, Failure,
    PortResult,
};
use crate::Core;
use handoff::api::files::{DiscloseReference, Reference};
use handoff::api::harness::Harness;
use std::rc::{Rc, Weak};

#[path = "project_read.rs"]
mod read;

/// Host-owned pins. Advance selection even on A -> B -> A. The Bot version
/// belongs to the current chat choice, never to the latest editable config.
#[derive(Clone, PartialEq)]
pub struct Choice {
    pub request_id: String,
    pub chat_id: String,
    pub project_id: String,
    pub reference: Reference,
    pub source_session: String,
    pub target_session: String,
    pub bot: Option<(String, i64)>,
    pub selection: i64,
    pub read_revision: i64,
}

/// Read-only, local lookups by the trusted host, never supplied by IPC.
/// current verifies live chat selection, project access and location/range
/// read rights. Return None on uncertainty, advance read_revision on regrant.
/// approval checks a separate, live, exact destination and excerpt permit.
/// Keep the same request_id for the same intent, including after restart.
pub trait Authority {
    fn current(&self, who: &SessionPrincipal, now: i64) -> Option<Choice>;
    fn approval(&self, who: &SessionPrincipal, scope: &Scope, now: i64) -> Option<i64>;
}

/// Bind a fresh principal, authority and clock at each action.
pub struct Live<'a, P = (), W = ()> {
    pub core: &'a Core<P, W>,
    pub who: &'a SessionPrincipal,
    pub now: i64,
    pub authority: &'a dyn Authority,
}

/// Local presentation only. No serde, debug logging or persistent body cache.
#[derive(Clone, PartialEq)]
pub struct Scope {
    pub chat_id: String,
    pub project_id: String,
    pub project_revision: i64,
    pub reference: Reference,
    pub content_id: String,
    pub text: String,
    pub target: Harness,
    pub target_session: String,
    pub bot: Option<(String, i64)>,
    pub purpose: String,
}

#[derive(PartialEq)]
pub struct Preview {
    scope: Scope,
    choice: Choice,
    reader: Reader,
    user: String,
    actor_kind: String,
    grant: AccessGrant,
    source: Harness,
    source_revision: i64,
    material_revision: i64,
    session_revisions: (i64, i64),
}

impl Preview {
    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    /// Stable local identity of the reviewed input beyond DiscloseReference.
    /// Materials freezes this alongside the original request before delivery.
    /// Pin content by version and exact range, never store the excerpt, clock,
    /// grant contents, UI names or native thread handles in the replay key.
    fn binding(&self) -> String {
        let s = &self.scope;
        let endpoint = |env: &Harness| {
            serde_json::json!([
                env.id,
                env.revision,
                env.source_id,
                env.account_id,
                env.profile_id
            ])
        };
        serde_json::json!({
            "format": "project-context-v1",
            "actor": [&self.actor_kind, &self.user, &self.reader.principal],
            "archive": self.reader.archive,
            "scope": self.reader.scope,
            "chat": s.chat_id,
            "project": [s.project_id, s.project_revision],
            "bot": s.bot,
            "selection": self.choice.selection,
            "from": [self.choice.source_session, self.session_revisions.0, endpoint(&self.source)],
            "to": [s.target_session, self.session_revisions.1, endpoint(&s.target)],
            "reference": s.reference,
            "content": s.content_id,
            "sourceRevision": self.source_revision,
            "materialRevision": self.material_revision,
        })
        .to_string()
    }
}

#[derive(Debug, PartialEq)]
pub enum Error {
    Stale,
    Unconfirmed,
    Denied,
    Disclosure(Failure),
}

/// One slot per chooser. Identity, not structural equality, distinguishes
/// successive previews. The slot itself does not keep excerpts alive.
#[derive(Default)]
pub struct ProjectContext {
    pending: Option<(Weak<Preview>, Option<i64>)>,
}

impl ProjectContext {
    pub fn preview<P, W>(&mut self, live: &Live<P, W>) -> Result<Rc<Preview>, Error> {
        self.pending = None;
        let preview = Rc::new(live.read()?);
        self.pending = Some((Rc::downgrade(&preview), None));
        Ok(preview)
    }

    fn take(&mut self, preview: &Rc<Preview>) -> Result<Option<i64>, Error> {
        self.pending
            .take_if(|(id, _)| id.ptr_eq(&Rc::downgrade(preview)))
            .map(|(_, approval)| approval)
            .ok_or(Error::Stale)
    }

    pub fn cancel(&mut self, preview: &Rc<Preview>) -> Result<(), Error> {
        self.take(preview).map(|_| ())
    }

    /// Only call for an explicit user confirmation of the displayed scope.
    pub fn confirm<P, W>(
        &mut self,
        live: &Live<P, W>,
        preview: &Rc<Preview>,
        displayed: &Scope,
    ) -> Result<(), Error> {
        if self.take(preview)?.is_some() || displayed != preview.scope() {
            return Err(Error::Stale);
        }
        let revision = live.verify(preview)?;
        self.pending = Some((Rc::downgrade(preview), Some(revision)));
        Ok(())
    }

    /// Consume before any fallible work. Errors and unknown receipts never
    /// restore confirmation. A duplicate intent goes through Materials dedup.
    pub fn handoff<P, W>(
        &mut self,
        live: &Live<P, W>,
        preview: &Rc<Preview>,
        port: &dyn DisclosePort,
    ) -> Result<DiscloseOutcome, Error> {
        let approval = self.take(preview)?.ok_or(Error::Unconfirmed)?;
        if live.verify(preview)? != approval {
            return Err(Error::Stale);
        }
        let s = preview.scope();
        let req = DiscloseReference {
            request_id: preview.choice.request_id.clone(),
            reference_id: s.reference.id.clone(),
            expected_revision: s.reference.revision,
            destination_id: s.target_session.clone(),
            purpose_id: s.purpose.clone(),
            run_id: None,
        };
        let gate = CheckedPort {
            live,
            preview,
            approval,
            port,
        };
        live.core
            .compose_materials_disclose_reference_bound(
                live.who,
                live.now,
                &req,
                &preview.binding(),
                &gate,
            )
            .map_err(Error::Disclosure)
    }
}

impl<P, W> Live<'_, P, W> {
    fn verify(&self, preview: &Preview) -> Result<i64, Error> {
        if !self.who.has("disclose") {
            return Err(Error::Denied);
        }
        if self.read()? != *preview {
            return Err(Error::Stale);
        }
        self.authority
            .approval(self.who, preview.scope(), self.now)
            .filter(|v| *v > 0)
            .ok_or(Error::Denied)
    }
}

struct CheckedPort<'a, P, W> {
    live: &'a Live<'a, P, W>,
    preview: &'a Preview,
    approval: i64,
    port: &'a dyn DisclosePort,
}

impl<P, W> CheckedPort<'_, P, W> {
    fn matches(&self, req: &DiscloseRequest) -> bool {
        let s = self.preview.scope();
        req.actor == self.preview.reader.principal
            && req.destination_id == s.target_session
            && req.reference_id == s.reference.id
            && req.purpose_id == s.purpose
            && req.version_id == s.reference.version_id
            && req.content_id == s.content_id
            && req.text == s.text
            && req.run_id.is_none()
    }
}

impl<P, W> DisclosePort for CheckedPort<'_, P, W> {
    fn authorize(&self, req: &DiscloseRequest) -> DiscloseVerdict {
        if !self.matches(req) {
            return DiscloseVerdict::Denied;
        }
        self.port.authorize(req)
    }

    fn deliver(&self, req: &DiscloseRequest) -> PortResult<DiscloseReply> {
        // Materials commits the attempt before calling this boundary. Recheck
        // after authorization, including withdrawals during authorization.
        if !self.matches(req) || self.live.verify(self.preview) != Ok(self.approval) {
            return Ok(DiscloseReply::Revoked);
        }
        self.port.deliver(req)
    }
}
