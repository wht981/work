//! One offline initialize exchange. Process lifetime and the monotonic clock
//! are supplied by the caller. No session, login or second output is exposed.
pub(super) mod bridge;

use super::{check_admission, extensions};
use crate::transport::{BoundFrame, Outbound, Stream};
use crate::{Admission, Error, Event, MockPipe, Open, Scope};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const RELEASE: &str = "1.19.6";

/// Trusted observations from the selected installation. Arguments exclude argv[0].
pub struct Launch<'a> {
    pub cwd: &'a str,
    pub version: &'a str,
    pub args: &'a [&'a str],
}

/// Never retain a peer message, argv, directory or account in the diagnosis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Admission(Error),
    Version,
    Arguments,
    InvalidParams,
    Exited(Option<i32>),
    Eof,
    Truncated,
    Timeout,
    Format,
    Negotiation,
    Capability,
    Revoked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Waiting,
    /// ACP v1 only. This proves neither authentication nor model availability.
    Ready {
        load_session: bool,
    },
    Failed(Failure),
}

pub enum Input<'a> {
    Bytes(&'a [u8]),
    Tick,
    Eof,
    Exited(Option<i32>),
    Revoked,
}

/// Single-use output paired with one handshake, even if another has the same
/// scope. Extraction proves local handoff only, not a write to the peer.
#[must_use]
pub struct Initialize {
    output: Outbound,
    taken: Arc<AtomicBool>,
}

impl Initialize {
    pub fn into_bytes(self, target: &Scope) -> Result<Vec<u8>, Error> {
        let bytes = self.output.into_bytes(target)?;
        self.taken.store(true, Ordering::Release);
        Ok(bytes)
    }
}

pub struct Handshake {
    stream: Stream,
    initialize_taken: Arc<AtomicBool>,
    origin: Scope,
    operation: Open,
    cwd: String,
    last_ms: u64,
    deadline_ms: u64,
    status: Status,
}

impl Handshake {
    pub fn start(
        admission: Admission,
        launch: Launch<'_>,
        now_ms: u64,
        budget_ms: u64,
        inject: impl FnOnce() -> MockPipe,
    ) -> Result<(Self, Initialize), Failure> {
        let (origin, operation) =
            check_admission(&admission, launch.cwd).map_err(Failure::Admission)?;
        // Limit the offline profile to the release and argv covered by fixtures.
        // Neither the opencode2 alias nor a later version implies support.
        if launch.version != RELEASE {
            return Err(Failure::Version);
        }
        if launch.args != ["acp"] || budget_ms == 0 {
            return Err(Failure::Arguments);
        }
        let deadline_ms = now_ms.checked_add(budget_ms).ok_or(Failure::Arguments)?;
        let (origin, operation) = (origin.clone(), operation.clone());
        let (stream, output) = Stream::start(admission, inject).map_err(Failure::Admission)?;
        let initialize_taken = Arc::new(AtomicBool::new(false));
        Ok((
            Self {
                stream,
                initialize_taken: Arc::clone(&initialize_taken),
                origin,
                operation,
                cwd: launch.cwd.into(),
                last_ms: now_ms,
                deadline_ms,
                status: Status::Waiting,
            },
            Initialize {
                output,
                taken: initialize_taken,
            },
        ))
    }

    /// Only this connection's observations advance its clock. A late reply
    /// cannot clear a failure, and loss invalidates even a negotiated channel.
    pub fn observe(
        &mut self,
        origin: &Scope,
        now_ms: u64,
        input: Input<'_>,
    ) -> Result<Status, Error> {
        if origin != &self.origin {
            return Err(Error::Origin);
        }
        if let Status::Failed(reason) = self.status {
            // A reader can see EOF before the pool has reaped the child.
            if let (Failure::Eof, Input::Exited(code)) = (reason, input) {
                self.status = Status::Failed(Failure::Exited(code));
            }
            return Ok(self.status);
        }
        // A stale timestamp cannot mask revocation or a dead connection.
        let result = match input {
            Input::Revoked => Err(Failure::Revoked),
            Input::Exited(code) => Err(Failure::Exited(code)),
            Input::Eof => Err(Failure::Eof),
            _ if now_ms < self.last_ms => return Err(Error::State),
            _ if self.status == Status::Waiting && now_ms >= self.deadline_ms => {
                Err(Failure::Timeout)
            }
            Input::Tick | Input::Bytes([]) => Ok(self.status),
            Input::Bytes(bytes) => self.receive(bytes),
        };
        self.last_ms = self.last_ms.max(now_ms);
        self.status = result.unwrap_or_else(|reason| {
            let eof = self.stream.eof(origin);
            if matches!(reason, Failure::Eof | Failure::Exited(_)) && eof == Error::Truncated {
                Status::Failed(Failure::Truncated)
            } else {
                Status::Failed(reason)
            }
        });
        Ok(self.status)
    }

    fn receive(&mut self, bytes: &[u8]) -> Result<Status, Failure> {
        // An unsolicited prefix must never survive until a later handoff.
        if !self.initialize_taken.load(Ordering::Acquire) {
            return Err(Failure::Negotiation);
        }
        // This probe accepts exactly one reply. Reject any suffix, including
        // the start of another line, before returning a capability snapshot.
        let prefix = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        if self.status != Status::Waiting || prefix.contains(&b'\n') {
            return Err(Failure::Format);
        }
        let mut outcome = Ok(Status::Waiting);
        self.stream
            .feed(&self.origin, bytes, |reply| {
                outcome = reply
                    .map_err(classify)
                    .and_then(|bound| negotiated(&bound, &self.operation, &self.cwd));
            })
            .map_err(classify)?;
        outcome
    }

    /// Counts encoded frames, including an initialize that was never taken.
    pub fn sent(&self) -> &[Value] {
        self.stream.sent()
    }
}

fn classify(error: Error) -> Failure {
    match error {
        Error::Malformed | Error::Limit => Failure::Format,
        _ => Failure::Negotiation,
    }
}

fn negotiated(bound: &BoundFrame, operation: &Open, cwd: &str) -> Result<Status, Failure> {
    let frame = bound.frame();
    extensions::check_response(frame, operation, cwd).map_err(classify)?;
    let load_session = match bound.delivery().event {
        Event::Initialized { load_session } => load_session,
        Event::RemoteError if frame["error"]["code"] == -32602 => {
            return Err(Failure::InvalidParams)
        }
        _ => return Err(Failure::Negotiation),
    };
    let result = &frame["result"];
    let info = &result["agentInfo"];
    if info["name"] != "opencode" || info["version"] != RELEASE {
        return Err(Failure::Version);
    }
    if !result["agentCapabilities"].is_object()
        || matches!(operation, Open::Load { .. }) && !load_session
    {
        return Err(Failure::Capability);
    }
    Ok(Status::Ready { load_session })
}
