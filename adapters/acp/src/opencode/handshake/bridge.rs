//! Continue one negotiated Stream. The pool owns I/O and supplies the clock,
//! scope and evidence of any business write. No prompt or retry is encoded here.
use super::{Failure, Handshake, Initialize, Input, Launch, Status};
use crate::opencode::{
    extensions,
    timing::{AttemptRef, Snapshot, Terminal, Timing, WriteEvidence},
    Notice,
};
use crate::{rpc, transport::BoundFrame, Admission, Error, Event, MockPipe, Open, Scope};
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Current connection status. A loss does not erase earlier timing marks.
    pub status: Status,
    pub timing: Snapshot,
}

pub struct Bridge {
    link: Handshake,
    timing: Timing,
    config: String,
}

impl Bridge {
    /// Use the verified configuration reference from the same installation
    /// as launch. Neither a successful initialize nor open grants write access.
    pub fn start(
        admission: Admission,
        launch: Launch<'_>,
        config: &str,
        now_ms: u64,
        handshake_ms: u64,
        first_update_ms: u64,
        inject: impl FnOnce() -> MockPipe,
    ) -> Result<(Self, Initialize), Failure> {
        if !rpc::id(config) || first_update_ms == 0 {
            return Err(Failure::Arguments);
        }
        let (link, init) = Handshake::start(admission, launch, now_ms, handshake_ms, inject)?;
        let timing = Timing::for_scope(
            &link.origin,
            Duration::from_millis(now_ms),
            Duration::from_millis(first_update_ms),
        )
        .map_err(Failure::Admission)?;
        Ok((
            Self {
                link,
                timing,
                config: config.into(),
            },
            init,
        ))
    }

    /// Release only the admitted open operation, once, for its original route.
    pub fn open(&mut self, origin: &Scope) -> Result<Vec<u8>, Error> {
        if origin != &self.link.origin {
            return Err(Error::Origin);
        }
        self.link.stream.open()?.into_bytes(origin)
    }

    /// Observe one external write. The stream must be at a frame boundary.
    pub fn record_write(
        &mut self,
        now_ms: u64,
        key: &AttemptRef,
        evidence: WriteEvidence,
    ) -> Result<(), Error> {
        if !matches!(self.link.status, Status::Ready { .. }) {
            return Err(Error::State);
        }
        if key.config != self.config {
            return Err(Error::Mismatch);
        }
        self.timing
            .bind(Duration::from_millis(now_ms), key, evidence, || {
                self.link
                    .stream
                    .watch_prompt(&key.scope, &key.session, key.request.clone())
            })?;
        self.link.last_ms = now_ms;
        Ok(())
    }

    /// Pass None for setup bytes. After record_write the trusted caller must
    /// associate every fragment with the frozen attempt, including updates
    /// without RPC ids. Loss and revocation always apply to the whole channel.
    pub fn observe(
        &mut self,
        origin: &Scope,
        now_ms: u64,
        input: Input<'_>,
        attempt: Option<&AttemptRef>,
        emit: impl FnMut(Result<Notice, Error>),
    ) -> Result<Diagnostic, Error> {
        let before = self.link.status;
        if origin != &self.link.origin {
            return Err(Error::Origin);
        }
        // Fence the very first fragment too. A mislabelled prefix must not
        // become part of a later valid initialize, or advance its deadline.
        if matches!(input, Input::Bytes(_)) && self.timing.binding() != attempt {
            return Err(Error::Mismatch);
        }
        match (before, input) {
            (Status::Ready { .. }, Input::Bytes(bytes)) if !bytes.is_empty() => {
                self.link.observe(origin, now_ms, Input::Tick)?;
                self.feed(bytes, attempt, emit);
            }
            (_, other) => {
                let status = self.link.observe(origin, now_ms, other)?;
                if before == Status::Waiting && matches!(status, Status::Ready { .. }) {
                    self.timing.negotiated(Duration::from_millis(now_ms))?;
                }
            }
        }
        Ok(Diagnostic {
            status: self.link.status,
            timing: self
                .timing
                .snapshot(Duration::from_millis(self.link.last_ms))?,
        })
    }

    fn feed(
        &mut self,
        bytes: &[u8],
        attempt: Option<&AttemptRef>,
        mut emit: impl FnMut(Result<Notice, Error>),
    ) {
        let link = &mut self.link;
        let now = Duration::from_millis(link.last_ms);
        let mut failure = None;
        // Public ACP validates once, before its callback. If dialect checks
        // then fail, discard that connection and never expose its models,
        // tickets or any suffix as observations of the parent.
        let result = link.stream.feed(&link.origin, bytes, |delivery| {
            if failure.is_some() {
                return;
            }
            let bound = match delivery {
                Ok(bound) => bound,
                Err(error) => return emit(Err(error)),
            };
            let routed = route(bound, &link.operation, &link.cwd, attempt).and_then(|notice| {
                record(&mut self.timing, now, attempt, &notice)?;
                Ok(notice)
            });
            match &routed {
                Err(_) => failure = Some(Failure::Format),
                Ok(n) if n.event == Event::RemoteError && attempt.is_none() => {
                    failure = Some(Failure::Negotiation);
                }
                _ => {}
            }
            emit(routed);
        });
        if let Err(error) = result {
            emit(Err(error));
            failure = Some(Failure::Format);
        }
        if let Some(reason) = failure {
            link.stream.eof(&link.origin);
            link.status = Status::Failed(reason);
        }
    }

    /// Encoded setup frames only. Never log this transcript.
    pub fn sent(&self) -> &[Value] {
        self.link.sent()
    }
}

fn route(
    bound: BoundFrame,
    operation: &Open,
    cwd: &str,
    attempt: Option<&AttemptRef>,
) -> Result<Notice, Error> {
    let (delivery, frame) = bound.into_parts();
    if frame.get("method").is_none() {
        if let Some(key) = attempt {
            extensions::check_hints(&frame, Some(&key.session), cwd)?;
        } else {
            extensions::check_response(&frame, operation, cwd)?;
        }
    }
    let details = extensions::read(&frame)?;
    Ok(Notice::routed(delivery, &frame, details, operation, cwd))
}

fn record(
    timing: &mut Timing,
    now: Duration,
    attempt: Option<&AttemptRef>,
    notice: &Notice,
) -> Result<(), Error> {
    if notice.event == Event::Opened {
        return timing.setup(now, notice);
    }
    let Some(key) = attempt else { return Ok(()) };
    if notice.parent.is_some() {
        return Ok(());
    }
    match &notice.event {
        Event::Live { .. } => match timing.update(now, key, notice) {
            // Session maintenance, and updates after a terminal or a proven
            // zero-byte write, are not evidence about this prompt.
            Err(Error::Unsupported | Error::State) => Ok(()),
            result => result,
        },
        Event::Prompt { stop_reason, .. } => {
            let candidate = match stop_reason.as_str() {
                "end_turn" => Terminal::EndTurn,
                "cancelled" => Terminal::Cancelled,
                _ => return Err(Error::Unsupported),
            };
            timing.terminal(now, key, candidate)
        }
        Event::RemoteError => timing.terminal(now, key, Terminal::Failed),
        _ => Ok(()),
    }
}
