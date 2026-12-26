//! Offline Kimi Code observations. Only the trusted caller labels a connection.
//! A session update carries no evidence tying it to a particular Work attempt.
mod tools;

use crate::{
    rpc, Admission, Delivery, Error, Event, MockPipe, Models, Permission, Phase, Protocol, Scope,
};
use serde_json::Value;
pub use tools::ToolStatus;
use tools::Tools;

pub const CLIENT: &str = "kimi-code";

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

// Explicit session evidence in a prompt response or message extension
// must not contradict the session established by the protocol.
// The common JSON parser bounds frame size and nesting before this walk.
fn session_matches(value: &Value, session: &str) -> bool {
    match value {
        Value::Object(map) => map.iter().all(|(key, item)| match key.as_str() {
            "sessionId" | "session_id" => item.as_str() == Some(session),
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
    if !session_matches(frame, session) {
        return Err(Error::Mismatch);
    }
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
            tools: Tools::default(),
            prompt: Watch::Idle,
        })
    }

    pub fn open(&mut self) -> Result<(), Error> {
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
        let session = self.link.session.as_deref().ok_or(Error::State)?;
        if frame.get("method").is_some()
            || &frame["id"] != request
            || !session_matches(frame, session)
        {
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

    /// Consume the frame once, optionally delivering live agent text alongside
    /// the usual metadata. Text belongs to the session, even after end_turn.
    pub fn receive_with_text(
        &mut self,
        origin: &Scope,
        raw: &[u8],
        on_text: impl FnOnce(TextDelta<'_>),
    ) -> Result<Observation, Error> {
        // Never pre-filter permission frames. The common ledger must see all
        // conflicting IDs, including malformed requests and load-time replays.
        // The common receiver validates the envelope, including duplicate keys.
        // Project only when additional dialect fields are needed.
        let project = || serde_json::from_slice::<Value>(raw).map_err(|_| Error::Malformed);
        let delivery = match self.link.receive(origin, raw) {
            Ok(delivery) => delivery,
            Err(Error::State) if self.link.phase == Phase::Live => {
                return self.prompt_response(&project()?);
            }
            Err(Error::Duplicate) => {
                // A question may reuse the same id, tool id and reject option.
                // Its ambiguity is Kimi-specific, invisible to the common ledger.
                let frame = project()?;
                if !self.tools.same_replay(&frame) {
                    self.link.permissions.invalidate(frame["id"].clone());
                }
                return Err(Error::Duplicate);
            }
            Err(e) => {
                if !matches!(e, Error::Origin | Error::Unknown) {
                    self.tools.forget(&rpc::invalid_request_ids(raw));
                }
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
                let frame = project()?;
                let info = &frame["result"]["agentInfo"];
                if info["name"] != "Kimi Code CLI" || info["version"] != self.version {
                    self.disconnect();
                    return Err(Error::Mismatch);
                }
                self.load_session = load_session;
                Signal::Acp(event)
            }
            Event::Live { kind } => {
                let frame = project()?;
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
                let frame = project()?;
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
