//! Passive observation of one synthetic prompt. Only the trusted caller can
//! associate an ACP update or a decoded terminal with the original write.
//! No transport, wall clock, model selection or authority to submit here.
use super::{Client, Error, Event, Notice, Scope};
use crate::{rpc, Phase};
use serde_json::Value;
use std::time::Duration;

/// Out-of-band binding from the caller. Never log it or derive it from the
/// current chat. Preserve the type of the JSON-RPC request id.
#[derive(Clone, PartialEq, Eq)]
pub struct AttemptRef {
    pub scope: Scope,
    pub session: String,
    pub config: String,
    pub attempt: String,
    pub request: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteEvidence {
    NoBytesWritten,
    Uncertain,
    Written,
}

/// A correlated protocol result is still subject to the core's receipt checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terminal {
    EndTurn,
    Cancelled,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Pending,
    NotSent,
    Unknown,
    Candidate(Terminal),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unresolved {
    AwaitingHandshake,
    AwaitingSession,
    AwaitingWrite,
    UncertainWrite,
    AwaitingFirstUpdate,
    FirstUpdateTimeout,
    AwaitingTerminal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Started,
    Handshake,
    Opened,
    Submitted,
    FirstUpdate,
    Terminal,
}

/// All times are offsets from the start of negotiation. No identifiers,
/// payloads, directory, provider errors or clock epoch leave the observer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub elapsed: Duration,
    pub handshake: Option<Duration>,
    pub opened: Option<Duration>,
    pub submitted: Option<Duration>,
    pub first_update: Option<Duration>,
    pub terminal: Option<Duration>,
    pub first_update_timed_out: bool,
    pub outcome: Outcome,
}

impl Snapshot {
    fn marks(&self) -> impl DoubleEndedIterator<Item = (Stage, Duration)> {
        [
            (Stage::Handshake, self.handshake),
            (Stage::Opened, self.opened),
            (Stage::Submitted, self.submitted),
            (Stage::FirstUpdate, self.first_update),
            (Stage::Terminal, self.terminal),
        ]
        .into_iter()
        .filter_map(|(stage, at)| at.map(|time| (stage, time)))
    }

    /// Time between consecutive proven stages. Do not invent missing stages.
    pub fn durations(&self) -> impl Iterator<Item = (Stage, Duration)> {
        self.marks().scan(Duration::ZERO, |previous, (stage, at)| {
            let delta = at.saturating_sub(*previous);
            *previous = at;
            Some((stage, delta))
        })
    }

    pub fn last_stage(&self) -> Stage {
        self.marks()
            .next_back()
            .map_or(Stage::Started, |(stage, _)| stage)
    }

    pub fn since_last(&self) -> Duration {
        self.marks()
            .next_back()
            .map_or(self.elapsed, |(_, at)| self.elapsed.saturating_sub(at))
    }

    pub fn unresolved(&self) -> Option<Unresolved> {
        if matches!(self.outcome, Outcome::Candidate(_) | Outcome::NotSent) {
            return None;
        }
        Some(match self.last_stage() {
            Stage::Started => Unresolved::AwaitingHandshake,
            Stage::Handshake => Unresolved::AwaitingSession,
            Stage::Opened if self.outcome == Outcome::Unknown => Unresolved::UncertainWrite,
            Stage::Opened => Unresolved::AwaitingWrite,
            Stage::Submitted if self.first_update_timed_out => Unresolved::FirstUpdateTimeout,
            Stage::Submitted => Unresolved::AwaitingFirstUpdate,
            Stage::FirstUpdate => Unresolved::AwaitingTerminal,
            Stage::Terminal => return None,
        })
    }
}

pub struct Timing {
    start: Duration,
    budget: Duration,
    origin: Scope,
    session: Option<String>,
    binding: Option<AttemptRef>,
    facts: Snapshot,
}

impl Timing {
    /// Supply monotonic ticks from the same virtual clock to every method.
    pub fn new(client: &Client, start: Duration, budget: Duration) -> Result<Self, Error> {
        if client.protocol.phase != Phase::Initializing {
            return Err(Error::State);
        }
        Self::for_scope(&client.protocol.pipe.origin, start, budget)
    }

    pub(super) fn for_scope(
        origin: &Scope,
        start: Duration,
        budget: Duration,
    ) -> Result<Self, Error> {
        if budget.is_zero() {
            return Err(Error::Malformed);
        }
        Ok(Self {
            start,
            budget,
            origin: origin.clone(),
            session: None,
            binding: None,
            facts: Snapshot {
                elapsed: Duration::ZERO,
                handshake: None,
                opened: None,
                submitted: None,
                first_update: None,
                terminal: None,
                first_update_timed_out: false,
                outcome: Outcome::Pending,
            },
        })
    }

    fn elapsed(&self, now: Duration) -> Result<Duration, Error> {
        let elapsed = now.checked_sub(self.start).ok_or(Error::State)?;
        if elapsed < self.facts.elapsed {
            return Err(Error::State);
        }
        Ok(elapsed)
    }

    fn advance(&mut self, now: Duration) -> Result<Duration, Error> {
        self.facts.elapsed = self.elapsed(now)?;
        Ok(self.facts.elapsed)
    }

    pub(super) fn negotiated(&mut self, now: Duration) -> Result<(), Error> {
        if self.facts.last_stage() != Stage::Started {
            return Err(Error::State);
        }
        self.facts.handshake = Some(self.advance(now)?);
        Ok(())
    }

    /// Only successfully negotiated and opened notices prove these phases.
    pub fn setup(&mut self, now: Duration, notice: &Notice) -> Result<(), Error> {
        if notice.scope != self.origin {
            return Err(Error::Origin);
        }
        if notice.parent.is_some() {
            return Err(Error::Mismatch);
        }
        match (&notice.event, &notice.session, self.facts.last_stage()) {
            (Event::Initialized { .. }, None, _) => return self.negotiated(now),
            (Event::Opened, Some(id), Stage::Handshake) if rpc::id(id) => {
                self.facts.opened = Some(self.advance(now)?);
                self.session = Some(id.clone());
            }
            _ => return Err(Error::State),
        }
        Ok(())
    }

    /// Record an external observation exactly once, even when the write was
    /// uncertain. Missing evidence must never be interpreted as zero writes.
    pub fn record_write(
        &mut self,
        now: Duration,
        key: &AttemptRef,
        evidence: WriteEvidence,
    ) -> Result<(), Error> {
        self.bind(now, key, evidence, || Ok(()))
    }

    pub(super) fn binding(&self) -> Option<&AttemptRef> {
        self.binding.as_ref()
    }

    /// Do not commit a write observation if the stream cannot watch the
    /// request (e.g. an incomplete line). No fallible timing step follows it.
    pub(super) fn bind(
        &mut self,
        now: Duration,
        key: &AttemptRef,
        evidence: WriteEvidence,
        watch: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        if self.binding.is_some() {
            return Err(Error::Duplicate);
        }
        if key.scope != self.origin {
            return Err(Error::Origin);
        }
        if self.session.as_ref() != Some(&key.session) {
            return Err(Error::Mismatch);
        }
        if !rpc::request_id(&key.request)
            || key.request == 1
            || key.request == 2
            || !rpc::id(&key.attempt)
            || !rpc::id(&key.config)
        {
            return Err(Error::Malformed);
        }
        let elapsed = self.elapsed(now)?;
        if evidence != WriteEvidence::NoBytesWritten {
            watch()?;
        }
        self.facts.elapsed = elapsed;
        self.binding = Some(key.clone());
        self.facts.outcome = match evidence {
            WriteEvidence::NoBytesWritten => Outcome::NotSent,
            WriteEvidence::Uncertain => Outcome::Unknown,
            WriteEvidence::Written => {
                self.facts.submitted = Some(elapsed);
                Outcome::Unknown
            }
        };
        Ok(())
    }

    fn check_pending(&self, key: &AttemptRef) -> Result<(), Error> {
        if key.scope != self.origin {
            return Err(Error::Origin);
        }
        if self.facts.outcome != Outcome::Unknown {
            return Err(Error::State);
        }
        if self.binding.as_ref() != Some(key) {
            return Err(Error::Mismatch);
        }
        Ok(())
    }

    /// Feed only notices returned by Client::receive with a trusted prompt
    /// binding. Session maintenance and permission requests do not prove output.
    pub fn update(
        &mut self,
        now: Duration,
        key: &AttemptRef,
        notice: &Notice,
    ) -> Result<(), Error> {
        self.check_pending(key)?;
        if notice.scope != self.origin {
            return Err(Error::Origin);
        }
        if notice.parent.is_some() || notice.session != self.session {
            return Err(Error::Mismatch);
        }
        let Event::Live { kind } = &notice.event else {
            return Err(Error::State);
        };
        if !matches!(
            kind.as_str(),
            "agent_message_chunk"
                | "agent_thought_chunk"
                | "tool_call"
                | "tool_call_update"
                | "plan"
        ) {
            return Err(Error::Unsupported);
        }
        let elapsed = self.advance(now)?;
        self.facts.first_update.get_or_insert(elapsed);
        Ok(())
    }

    pub fn terminal(
        &mut self,
        now: Duration,
        key: &AttemptRef,
        candidate: Terminal,
    ) -> Result<(), Error> {
        self.check_pending(key)?;
        self.facts.terminal = Some(self.advance(now)?);
        self.facts.outcome = Outcome::Candidate(candidate);
        Ok(())
    }

    pub fn snapshot(&mut self, now: Duration) -> Result<Snapshot, Error> {
        let elapsed = self.advance(now)?;
        let f = &mut self.facts;
        if let Some(sent) = f.submitted {
            // A late update cannot erase a missed deadline, even if there was
            // no poll at the deadline. A prompt can also end without an update.
            let until = f.first_update.or(f.terminal).unwrap_or(elapsed);
            f.first_update_timed_out = until - sent >= self.budget;
        }
        Ok(*f)
    }
}
