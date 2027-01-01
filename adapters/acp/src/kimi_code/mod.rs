//! Offline Kimi Code observations. Only the trusted caller labels a connection.
//! A session update carries no evidence tying it to a particular Work attempt.
mod bridge;
mod negotiation;
mod tools;

use crate::{
    rpc, Admission, Delivery, Error, Event, MockPipe, Models, Permission, Phase, Protocol, Scope,
};
pub use bridge::{Bridge, Candidate};
pub use negotiation::{CommandStatus, Handshake, Launch, LaunchError, Pending, Probe};
use serde_json::Value;
pub use tools::ToolStatus;
use tools::Tools;

pub const CLIENT: &str = "kimi-code";
const PRODUCT: &str = "Kimi Code CLI";

/// Evidence from this live session, never a grant or a prompt result.
/// Capabilities come from negotiation, not from ordering version strings.
#[derive(Debug, PartialEq, Eq)]
pub struct Compatibility<'a> {
    pub scope: &'a Scope,
    pub session: &'a str,
    pub version: &'a str,
    pub load_session: bool,
    pub models: Option<&'a Models>,
}

/// Borrowed only during delivery. Do not retain content in diagnostic summaries.
pub struct TextDelta<'a> {
    pub scope: &'a Scope,
    pub session: &'a str,
    pub message_id: Option<&'a str>,
    pub text: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Observation {
    pub scope: Scope,
    pub session: Option<String>,
    pub signal: Signal,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Signal {
    /// Initialization, open, history replay, verified denial ticket or remote error.
    Acp(Event),
    /// Session-only, even while a prompt is pending or after end_turn.
    Session(Update),
    /// A matched synthetic prompt response. No Work receipt or retry authority.
    Prompt { request: Value, stop: Stop },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Update {
    AgentMessage { message_id: Option<String> },
    Tool { call: String, status: ToolStatus },
    Config,
    Other(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    Ended,
    AgentBusy,
    Unknown,
}

#[derive(Default)]
enum Watch {
    #[default]
    Idle,
    Waiting(Value),
    Closed,
}

// An alias can contradict a binding, never establish it.
// The common JSON parser bounds frame size and nesting before this walk.
fn session_matches(value: &Value, session: Option<&str>) -> bool {
    match value {
        Value::Object(map) => map.iter().all(|(key, item)| match key.as_str() {
            "sessionId" | "session_id" => session.is_some() && item.as_str() == session,
            _ => session_matches(item, session),
        }),
        Value::Array(items) => items.iter().all(|item| session_matches(item, session)),
        _ => true,
    }
}

fn agent_message(
    frame: &Value,
    scope: &Scope,
    session: &str,
    on_text: impl FnOnce(TextDelta<'_>),
) -> Result<Update, Error> {
    let body = &frame["params"]["update"];
    let message_id = body.get("messageId").map(rpc::text).transpose()?;
    let content = &body["content"];
    // Only the plain {type, text} fixture is understood. In particular, never
    // discard unknown audience restrictions to extract what looks like text.
    if content["type"] == "text" && content.as_object().is_some_and(|o| o.len() == 2) {
        if let Some(text) = content["text"].as_str().filter(|s| !s.is_empty()) {
            on_text(TextDelta {
                scope,
                session,
                message_id,
                text,
            });
        }
    }
    Ok(Update::AgentMessage {
        message_id: message_id.map(str::to_owned),
    })
}

/// A single mock connection, an exact caller-pinned release and one session.
/// No executable discovery, authentication, prompt submission or retry path.
pub struct Kimi {
    link: Protocol,
    version: String,
    load_session: bool,
    strict_handshake: bool,
    tools: Tools,
    prompt: Watch,
}

impl Kimi {
    pub fn start(
        admission: Admission,
        version: &str,
        inject: impl FnOnce() -> MockPipe,
    ) -> Result<Self, Error> {
        if let Admission::Granted { scope, .. } = &admission {
            if scope.client != CLIENT {
                return Err(Error::Origin);
            }
            if !rpc::id(version) {
                return Err(Error::Malformed);
            }
        }
        Ok(Self {
            link: Protocol::start(admission, inject)?,
            version: version.into(),
            load_session: false,
            strict_handshake: false,
            tools: Tools::default(),
            prompt: Watch::Idle,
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
        self.link.check_history(origin, session, grant)
    }

    pub fn open(&mut self) -> Result<(), Error> {
        if matches!(self.link.phase, Phase::Negotiated(true))
            && matches!(self.link.operation, crate::Open::Load { .. })
            && !self.load_session
        {
            return Err(Error::Unsupported);
        }
        self.link.open()
    }

    pub fn sent(&self) -> &[Value] {
        self.link.sent()
    }

    /// The peer's session-local selection, never an authorization.
    pub fn models(&self) -> Option<&Models> {
        self.link.models()
    }

    pub fn compatibility(&self) -> Option<Compatibility<'_>> {
        if self.link.phase != Phase::Live {
            return None;
        }
        Some(Compatibility {
            scope: &self.link.pipe.origin,
            session: self.link.session.as_deref()?,
            version: &self.version,
            load_session: self.load_session,
            models: self.models(),
        })
    }

    /// Optional out-of-band correlation for one *already issued* synthetic prompt.
    /// No outbound call. The enclosing core owns attempts and durable receipts.
    pub fn watch_prompt(
        &mut self,
        origin: &Scope,
        session: &str,
        request: Value,
    ) -> Result<(), Error> {
        if origin != &self.link.pipe.origin {
            return Err(Error::Origin);
        }
        if self.link.phase != Phase::Live || !matches!(self.prompt, Watch::Idle) {
            return Err(self.link.inactive());
        }
        if Some(session) != self.link.session.as_deref() {
            return Err(Error::Mismatch);
        }
        if !rpc::request_id(&request) || matches!(request.as_i64(), Some(1 | 2)) {
            return Err(Error::Malformed);
        }
        self.prompt = Watch::Waiting(request);
        Ok(())
    }

    /// Only observe a reply after the common parser and trusted origin gate.
    /// The common protocol itself has no pending outbound request in Live.
    fn prompt_response(&mut self, frame: &Value) -> Result<Observation, Error> {
        let Watch::Waiting(request) = &self.prompt else {
            return Err(Error::State);
        };
        if frame.get("method").is_some() || &frame["id"] != request {
            return Err(Error::Mismatch);
        }
        let stop = if frame["result"]["stopReason"] == "end_turn" {
            Stop::Ended
        } else if frame["error"]["code"].as_i64() == Some(-32603)
            && frame["error"]["data"]["code"] == "turn.agent_busy"
            && frame["error"]["message"].is_string()
        {
            Stop::AgentBusy
        } else {
            Stop::Unknown
        };
        let request = request.clone();
        self.prompt = Watch::Closed;
        self.tools.retire_pending();
        Ok(Observation {
            scope: self.link.pipe.origin.clone(),
            session: self.link.session.clone(),
            signal: Signal::Prompt { request, stop },
        })
    }

    pub fn receive(&mut self, origin: &Scope, raw: &[u8]) -> Result<Observation, Error> {
        self.receive_with_text(origin, raw, |_| {})
    }

    // On the pinned ACP baseline, receive can commit an open or a model
    // change before it returns. Check the same bytes before that mutation.
    fn inspect_frame(&mut self, origin: &Scope, raw: &[u8]) -> Result<Value, Error> {
        if origin != &self.link.pipe.origin {
            return Err(Error::Origin);
        }
        if self.link.phase == Phase::Lost {
            return Err(Error::Unknown);
        }
        let frame = rpc::parse(raw).inspect_err(|_| {
            // Malformed requests must still fence every identifiable id.
            let _ = self.link.receive(origin, raw);
            self.tools.forget(&rpc::invalid_request_ids(raw));
        })?;
        // Check permission aliases after the ledger has fenced conflicting ids.
        if frame.get("method").is_some() && frame.get("id").is_some() {
            return Ok(frame);
        }
        let session = match self.link.phase {
            Phase::Opening if self.link.session.is_none() => frame["result"]["sessionId"].as_str(),
            _ => self.link.session.as_deref(),
        };
        if !session_matches(&frame, session) {
            return Err(Error::Mismatch);
        }
        Ok(frame)
    }

    /// Consume the frame once, optionally delivering live agent text alongside
    /// the usual metadata. Text belongs to the session, even after end_turn.
    pub fn receive_with_text(
        &mut self,
        origin: &Scope,
        raw: &[u8],
        on_text: impl FnOnce(TextDelta<'_>),
    ) -> Result<Observation, Error> {
        let frame = self.inspect_frame(origin, raw)?;
        let delivery = match self.link.receive(origin, raw) {
            Ok(delivery) => delivery,
            Err(Error::State) if self.link.phase == Phase::Live => {
                return self.prompt_response(&frame);
            }
            Err(Error::Duplicate) => {
                // A question may reuse the same id, tool id and reject option.
                // Its ambiguity is Kimi-specific, invisible to the common ledger.
                if !self.tools.same_replay(&frame) {
                    self.link.permissions.invalidate(frame["id"].clone());
                }
                return Err(Error::Duplicate);
            }
            Err(e) => {
                self.tools.forget(&rpc::invalid_request_ids(raw));
                return Err(e);
            }
        };
        let Delivery {
            scope,
            session,
            event,
        } = delivery;
        let signal = match event {
            Event::Initialized { load_session } => {
                negotiation::verify_agent(&frame["result"], &self.version).inspect_err(|_| {
                    self.disconnect();
                })?;
                // Keep the legacy ACP summary, but do not turn an unrecognized
                // extension into permission to replay a session.
                self.load_session =
                    load_session && negotiation::verify_capabilities(&frame).is_ok();
                Signal::Acp(event)
            }
            Event::Live { kind } => {
                let body = &frame["params"]["update"];
                Signal::Session(match kind.as_str() {
                    "config_option_update" => Update::Config,
                    "agent_message_chunk" => agent_message(
                        &frame,
                        &scope,
                        session.as_deref().ok_or(Error::State)?,
                        on_text,
                    )?,
                    "tool_call" | "tool_call_update" => self.tools.observe(body)?,
                    _ => Update::Other(kind),
                })
            }
            Event::Permission(ticket) => {
                // Fence only this request. A stale alias on a different id
                // must not close a live tool that happens to share its name.
                if !session_matches(&frame, Some(&ticket.session)) {
                    self.link.permissions.invalidate(ticket.request);
                    return Err(Error::Mismatch);
                }
                if !self.tools.reserve(&ticket, &frame) {
                    self.link.permissions.invalidate(ticket.request);
                    return Err(Error::Unsupported);
                }
                Signal::Acp(Event::Permission(ticket))
            }
            other => Signal::Acp(other),
        };
        Ok(Observation {
            scope,
            session,
            signal,
        })
    }

    /// Only the original once-only reject option is available. Never answer a form.
    pub fn reject(&mut self, ticket: &Permission) -> Result<(), Error> {
        if self.link.phase != Phase::Live {
            return Err(self.link.inactive());
        }
        self.tools.reject(&mut self.link, ticket)
    }

    pub fn disconnect(&mut self) -> Error {
        self.prompt = Watch::Closed;
        self.tools.retire_pending();
        self.link.disconnect()
    }
}
