//! Bind one identified CLI to one ACP stream. No discovery, process or login.
use super::{agent_message, negotiation, Launch, LaunchError, Probe, TextDelta};
use crate::transport::{BoundFrame, Stream};
use crate::{Admission, Delivery, Error, Event, MockPipe, Open, Scope};
use serde_json::Value;

/// Installation kind is a trusted host observation, never a path heuristic.
pub enum Candidate<'a> {
    Desktop,
    Cli(Probe<'a>),
}

/// The stream owns the only protocol state. Retain the original target so
/// a fresh projection from the caller can veto opening after negotiation.
pub struct Bridge {
    stream: Stream,
    scope: Scope,
    operation: Open,
    cwd: String,
    version: String,
}

impl Bridge {
    /// Return exactly the LF-framed initialize for the injected route.
    pub fn start<'a>(
        admission: Admission,
        pinned: &str,
        inspect: impl FnOnce() -> Option<Candidate<'a>>,
        inject: impl FnOnce(Launch) -> MockPipe,
    ) -> Result<(Self, Vec<u8>), LaunchError> {
        let variant = negotiation::identify(&admission, pinned, || match inspect() {
            Some(Candidate::Cli(probe)) => Ok(probe),
            Some(Candidate::Desktop) => Err(LaunchError::DesktopOnly),
            None => Err(LaunchError::Missing),
        })?;
        let Admission::Granted {
            scope,
            operation,
            cwd,
        } = &admission
        else {
            return Err(LaunchError::Protocol(Error::Unauthorized));
        };
        let (scope, operation, cwd) = (scope.clone(), operation.clone(), cwd.clone());
        let (stream, output) =
            Stream::start(admission, || inject(variant)).map_err(LaunchError::Protocol)?;
        let initialize = output.into_bytes(&scope).map_err(LaunchError::Protocol)?;
        Ok((
            Self {
                stream,
                scope,
                operation,
                cwd,
                version: pinned.into(),
            },
            initialize,
        ))
    }

    /// For load, current must come from independently resolving the selected
    /// session, including its source. A bare session id is never sufficient.
    /// A changed or withdrawn selection retires this connection permanently.
    pub fn open(&mut self, current: &Admission) -> Result<Vec<u8>, Error> {
        let failure = match current {
            Admission::ManualReport | Admission::Denied => Error::Unauthorized,
            Admission::Granted { scope, .. } if scope != &self.scope => Error::Origin,
            Admission::Granted { operation, cwd, .. }
                if operation != &self.operation || cwd != &self.cwd =>
            {
                Error::Mismatch
            }
            Admission::Granted { scope, .. } => return self.stream.open()?.into_bytes(scope),
        };
        self.stream.eof(&self.scope);
        Err(failure)
    }

    /// A malformed negotiation may have advanced the common parser. Retire
    /// the stream on any dialect failure before another action can use it.
    /// Foreign fragments never enter or invalidate the original stream.
    pub fn feed(
        &mut self,
        origin: &Scope,
        bytes: &[u8],
        mut emit: impl FnMut(Delivery),
        mut on_text: impl FnMut(TextDelta<'_>),
    ) -> Result<(), LaunchError> {
        let mut outcome = Ok(());
        let result = self.stream.feed(origin, bytes, |reply| {
            if outcome.is_ok() {
                outcome = reply.map_err(LaunchError::Protocol).and_then(|bound| {
                    let delivery = checked(bound, &self.version, &mut on_text)?;
                    emit(delivery);
                    Ok(())
                });
            }
        });
        if outcome.is_err() {
            self.stream.eof(&self.scope);
        }
        outcome.and(result.map_err(LaunchError::Protocol))
    }

    pub fn eof(&mut self, origin: &Scope) -> Error {
        self.stream.eof(origin)
    }

    /// Offline transcript for counting setup frames, never a send queue.
    pub fn sent(&self) -> &[Value] {
        self.stream.sent()
    }
}

fn checked(
    bound: BoundFrame,
    pinned: &str,
    on_text: impl FnOnce(TextDelta<'_>),
) -> Result<Delivery, LaunchError> {
    let delivery = bound.delivery();
    match &delivery.event {
        Event::Initialized { .. } => {
            negotiation::handshake(&bound, pinned)?;
        }
        Event::RemoteError => return Err(negotiation::remote_error(bound.frame())),
        Event::Opened => {
            negotiation::only(bound.frame(), &["jsonrpc", "id", "result"])?;
            negotiation::only(&bound.frame()["result"], &["sessionId", "configOptions"])?;
        }
        Event::Live { kind } if kind == "agent_message_chunk" => {
            agent_message(
                bound.frame(),
                &delivery.scope,
                delivery
                    .session
                    .as_deref()
                    .ok_or(LaunchError::Protocol(Error::State))?,
                on_text,
            )
            .map_err(LaunchError::Protocol)?;
        }
        Event::Replay { .. } | Event::Live { .. } => {}
        // No prompt submission, approval or tool support in the bridge.
        Event::Permission(_) | Event::Prompt { .. } => {
            return Err(LaunchError::Protocol(Error::Unsupported));
        }
    }
    Ok(bound.into_parts().0)
}
