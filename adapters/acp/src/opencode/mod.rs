//! Offline OpenCode dialect. A single client consumes a single admitted mock connection.
//! No process launch, model calls, grants, retries or cancellation writes.
mod extensions;
pub mod handshake;
pub mod timing;

pub use handshake::bridge::{Bridge, Diagnostic};

use crate::{rpc, Admission, Error, Event, MockPipe, Models, Open, Permission, Protocol, Scope};
use serde_json::Value;

/// Provider scheduling information. Never a command to repeat an attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Retry {
    Cleared,
    Scheduled { attempt: u64, rate_limited: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    OtherDirectory,
    ProviderLimit,
    Unclassified,
}

/// Session is the effective recipient, not necessarily the ACP envelope's session.
/// The parent of a child update remains available for grouping and inspection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub scope: Scope,
    pub session: Option<String>,
    pub parent: Option<String>,
    pub event: Event,
    pub retry: Option<Retry>,
    pub refusal: Option<Refusal>,
}

pub struct Client {
    protocol: Protocol,
}

fn check_admission<'a>(
    admission: &'a Admission,
    configured_cwd: &str,
) -> Result<(&'a Scope, &'a Open), Error> {
    let Admission::Granted {
        scope,
        cwd,
        operation,
    } = admission
    else {
        return Err(Error::Unauthorized);
    };
    if !matches!(scope.client.as_str(), "opencode" | "opencode2") {
        return Err(Error::Origin);
    }
    if configured_cwd != cwd || cwd.split('/').any(|p| matches!(p, "." | "..")) {
        return Err(Error::Mismatch);
    }
    Ok((scope, operation))
}

impl Client {
    /// Compare the admitted working directory to the trusted, configured one
    /// before requesting a transport. Worktree equivalence is not inferred.
    pub fn start(
        admission: Admission,
        configured_cwd: &str,
        inject: impl FnOnce() -> MockPipe,
    ) -> Result<Self, Error> {
        check_admission(&admission, configured_cwd)?;
        Ok(Self {
            protocol: Protocol::start(admission, inject)?,
        })
    }

    /// Check native history on an existing connection without opening,
    /// loading or subscribing. Unsupported means no verified read-only page.
    pub fn check_history(
        &self,
        origin: &Scope,
        session: &str,
        grant: Option<crate::HistoryGrant<'_>>,
    ) -> Result<(), Error> {
        self.protocol.check_history(origin, session, grant)
    }

    pub fn open(&mut self) -> Result<(), Error> {
        self.protocol.open()
    }

    /// The caller must supply the actual source out of band, not from the frame.
    pub fn receive(&mut self, origin: &Scope, raw: &[u8]) -> Result<Notice, Error> {
        let p = &mut self.protocol;
        if origin != &p.pipe.origin {
            return Err(Error::Origin);
        }
        if p.phase == crate::Phase::Lost {
            return Err(Error::Unknown);
        }
        // Inspect the exact, duplicate-checked bytes before ACP can update the
        // parent model list. Invalid envelopes still reach #141's id fencing.
        let frame = match rpc::parse(raw) {
            Ok(frame) => frame,
            Err(error) => {
                let _ = p.receive(origin, raw);
                return Err(error);
            }
        };
        if frame.get("method").is_none() {
            extensions::check_response(&frame, &p.operation, &p.cwd)?;
        }
        let details = extensions::read(&frame).inspect_err(|_| {
            // A conflicting child identity may otherwise look like an identical
            // replay of an outstanding parent request to the generic validator.
            if frame.get("method").is_some() && frame.get("id").is_some() {
                p.permissions.invalidate(frame["id"].clone());
            }
        })?;
        let delivery = p.receive(origin, raw)?;
        Ok(Notice::routed(
            delivery,
            &frame,
            details,
            &p.operation,
            &p.cwd,
        ))
    }

    /// Model ids are opaque provider options, not executable capabilities.
    pub fn models(&self, origin: &Scope, cwd: &str) -> Option<&Models> {
        if origin != &self.protocol.pipe.origin || cwd != self.protocol.cwd {
            return None;
        }
        self.protocol.models()
    }

    /// The ticket keeps its wire session. A prefixed id was verified against
    /// toolCall._meta at ingress, so it must be answered from the child route.
    pub fn reject(
        &mut self,
        origin: &Scope,
        target: &str,
        ticket: &Permission,
    ) -> Result<(), Error> {
        let recipient = ticket
            .call
            .split_once(':')
            .map_or(ticket.session.as_str(), |(id, _)| id);
        if &ticket.scope != origin || target != recipient {
            return Err(Error::Mismatch);
        }
        self.protocol.reject(ticket)
    }

    /// Only the root session could be addressed. The offline protocol has no
    /// cancel method and must not report a stop, release a writer or emit a frame.
    pub fn cancel(&self, origin: &Scope, session: &str) -> Result<(), Error> {
        let p = &self.protocol;
        if &p.pipe.origin != origin {
            return Err(Error::Origin);
        }
        if p.phase != crate::Phase::Live {
            return Err(p.inactive());
        }
        if p.session.as_deref() != Some(session) {
            return Err(Error::Mismatch);
        }
        Err(Error::Unsupported)
    }

    pub fn sent(&self) -> &[Value] {
        self.protocol.sent()
    }

    pub fn disconnect(&mut self) -> Error {
        self.protocol.disconnect()
    }
}

impl Notice {
    fn routed(
        delivery: crate::Delivery,
        frame: &Value,
        details: extensions::Details,
        operation: &Open,
        cwd: &str,
    ) -> Self {
        let refusal = matches!(delivery.event, Event::RemoteError)
            .then(|| extensions::refusal(frame, operation, cwd));
        let (session, parent) = match details.child {
            Some(id) => (Some(id), delivery.session),
            None => (delivery.session, None),
        };
        // Loading history must never imply that the provider is retrying now.
        let retry = match delivery.event {
            Event::Live { .. } => details.retry,
            _ => None,
        };
        Self {
            scope: delivery.scope,
            session,
            parent,
            event: delivery.event,
            retry,
            refusal,
        }
    }
}
