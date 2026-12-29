//! ACP v1 offline boundary. One trusted transport incarnation, one session.
//! No process, credential, tool execution, persistent permission or retry API.
#![forbid(unsafe_code)]
pub mod kimi_code;
mod models;
pub mod opencode;
mod permissions;
mod rpc;
pub mod transport;

pub use models::Models;
pub use permissions::Permission;
use permissions::{Answer, Requests};
use serde_json::{json, Value};
use transport::{BoundFrame, Prompt};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub client: String,
    pub account: String,
    pub profile: String,
    pub instance: String,
    pub generation: u64,
    pub connection: u64,
    pub chat: String,
}

impl Scope {
    fn valid(&self) -> bool {
        self.generation > 0
            && self.connection > 0
            && [
                &self.client,
                &self.account,
                &self.profile,
                &self.instance,
                &self.chat,
            ]
            .iter()
            .all(|s| rpc::id(s))
    }
}

/// Borrowed projection of a *current* read authorization from the trusted
/// core. A caller must pass None on withdrawal, expiry or absence. An open
/// admission or an agent capability cannot stand in for a read grant.
#[derive(Clone, Copy)]
pub struct HistoryGrant<'a> {
    pub scope: &'a Scope,
    pub session: &'a str,
}

/// Synthetic recording transport only. The caller labels the input out of band.
pub struct MockPipe {
    origin: Scope,
    frames: Vec<Value>,
}

impl MockPipe {
    pub fn new(origin: Scope) -> Self {
        Self {
            origin,
            frames: vec![],
        }
    }

    pub fn sent(&self) -> &[Value] {
        &self.frames
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Open {
    New,
    Load { session: String },
}

/// A test projection of the core's decision. Never inferred from peer messages.
pub enum Admission {
    ManualReport,
    Denied,
    Granted {
        scope: Scope,
        cwd: String,
        operation: Open,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unauthorized,
    Origin,
    State,
    Malformed,
    Unsupported,
    Mismatch,
    Duplicate,
    Limit,
    Truncated,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Initialized {
        load_session: bool,
    },
    Opened,
    Replay {
        kind: String,
    },
    Live {
        kind: String,
    },
    Permission(Box<Permission>),
    /// A response to the caller's one observed prompt, never a Work receipt.
    Prompt {
        request: Value,
        stop_reason: String,
    },
    RemoteError,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivery {
    pub scope: Scope,
    pub session: Option<String>,
    pub event: Event,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Initializing,
    Negotiated(bool),
    Opening,
    Live,
    Failed,
    Lost,
}

/// Each connection consumes its own pipe. Closing it is terminal.
pub struct Protocol {
    pipe: MockPipe,
    phase: Phase,
    cwd: String,
    operation: Open,
    session: Option<String>,
    models: Option<Models>,
    permissions: Requests,
    prompt: Prompt,
}

impl Protocol {
    pub fn start(admission: Admission, inject: impl FnOnce() -> MockPipe) -> Result<Self, Error> {
        let Admission::Granted {
            scope,
            cwd,
            operation,
        } = admission
        else {
            return Err(Error::Unauthorized);
        };
        if !scope.valid() {
            return Err(Error::Origin);
        }
        if cwd.len() > rpc::MAX_FRAME_BYTES {
            return Err(Error::Limit);
        }
        if !cwd.starts_with('/')
            || cwd.contains('\0')
            || matches!(&operation, Open::Load{session} if !rpc::id(session))
        {
            return Err(Error::Malformed);
        }
        let mut pipe = inject();
        if scope != pipe.origin {
            return Err(Error::Origin);
        }
        pipe.frames
            .push(json!({"jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"protocolVersion":1,"clientCapabilities":{}}}));
        Ok(Self {
            pipe,
            phase: Phase::Initializing,
            cwd,
            operation,
            session: None,
            models: None,
            permissions: Requests::default(),
            prompt: Prompt::Idle,
        })
    }

    pub fn sent(&self) -> &[Value] {
        self.pipe.sent()
    }

    pub fn models(&self) -> Option<&Models> {
        self.models.as_ref()
    }

    // Immutable by design. Neither ACP dialect has a verified side-effect-free
    // page method. loadSession can replay content while opening a session;
    // resume and unrecognized readHistory hints provide no stronger evidence.
    fn check_history(
        &self,
        origin: &Scope,
        session: &str,
        grant: Option<HistoryGrant<'_>>,
    ) -> Result<(), Error> {
        self.check_origin(origin)?;
        let grant = grant.ok_or(Error::Unauthorized)?;
        if grant.scope != origin || grant.session != session {
            return Err(Error::Unauthorized);
        }
        if !rpc::id(session) {
            return Err(Error::Malformed);
        }
        let target = match self.phase {
            Phase::Negotiated(_) => match &self.operation {
                Open::Load { session } => Some(session.as_str()),
                Open::New => None,
            },
            Phase::Opening | Phase::Live => self.session.as_deref(),
            _ => return Err(self.inactive()),
        };
        if target.is_some_and(|expected| expected != session) {
            return Err(Error::Mismatch);
        }
        Err(Error::Unsupported)
    }

    /// The caller explicitly continues the exact operation fixed before initialize.
    pub fn open(&mut self) -> Result<(), Error> {
        let Phase::Negotiated(load_session) = self.phase else {
            return Err(self.inactive());
        };
        let mut params = json!({"cwd":self.cwd,"mcpServers":[]});
        let method = match &self.operation {
            Open::New => "session/new",
            Open::Load { session } if load_session => {
                params["sessionId"] = json!(session);
                "session/load"
            }
            Open::Load { .. } => return Err(Error::Unsupported),
        };
        let frame = json!({"jsonrpc":"2.0","id":2,"method":method,"params":params});
        // JSON escaping can expand an otherwise bounded path.
        if serde_json::to_vec(&frame).expect("JSON value").len() > rpc::MAX_FRAME_BYTES {
            return Err(Error::Limit);
        }
        if let Open::Load { session } = &self.operation {
            self.session = Some(session.clone());
        }
        self.phase = Phase::Opening;
        self.pipe.frames.push(frame);
        Ok(())
    }

    pub fn receive(&mut self, origin: &Scope, raw: &[u8]) -> Result<Delivery, Error> {
        self.receive_bound(origin, raw).map(|bound| bound.delivery)
    }

    fn check_origin(&self, origin: &Scope) -> Result<(), Error> {
        if origin != &self.pipe.origin {
            return Err(Error::Origin);
        }
        if self.phase == Phase::Lost {
            return Err(Error::Unknown);
        }
        Ok(())
    }

    /// Validate and apply a whole frame once, preserving its contents for the dialect.
    pub fn receive_bound(&mut self, origin: &Scope, raw: &[u8]) -> Result<BoundFrame, Error> {
        self.check_origin(origin)?;
        let frame = rpc::parse(raw).inspect_err(|_| {
            // Reserve identifiable request ids even if envelope validation fails.
            // This must happen only after the trusted transport check above.
            for request in rpc::invalid_request_ids(raw) {
                self.permissions.invalidate(request);
            }
        })?;
        let event = match frame.get("method") {
            Some(_) if frame.get("id").is_some() => {
                let live = if self.phase == Phase::Live && !matches!(self.prompt, Prompt::Closed) {
                    self.session.as_deref()
                } else {
                    None
                };
                Event::Permission(Box::new(self.permissions.register(origin, live, &frame)?))
            }
            Some(m) if m == "session/update" => self.update(&frame)?,
            Some(_) => return Err(Error::Unsupported),
            None => self.response(&frame)?,
        };
        let delivery = Delivery {
            scope: origin.clone(),
            session: self.session.clone(),
            event,
        };
        Ok(BoundFrame { delivery, frame })
    }

    fn require_session(&self, frame: &Value) -> Result<(), Error> {
        let session = frame["params"]["sessionId"]
            .as_str()
            .ok_or(Error::Mismatch)?;
        if Some(session) != self.session.as_deref() {
            return Err(Error::Mismatch);
        }
        rpc::check_session_hints(frame, Some(session))
    }

    fn update(&mut self, frame: &Value) -> Result<Event, Error> {
        self.require_session(frame)?;
        let update = &frame["params"]["update"];
        let kind = rpc::text(&update["sessionUpdate"])?.to_owned();
        match self.phase {
            Phase::Opening if matches!(self.operation, Open::Load { .. }) => {
                Ok(Event::Replay { kind })
            }
            Phase::Live => {
                if kind == "config_option_update" {
                    self.models = models::discover(update);
                }
                Ok(Event::Live { kind })
            }
            _ => Err(self.inactive()),
        }
    }

    fn response(&mut self, frame: &Value) -> Result<Event, Error> {
        let expected = match self.phase {
            Phase::Initializing => 1,
            Phase::Opening => 2,
            Phase::Live => return self.prompt_response(frame),
            _ => return Err(self.inactive()),
        };
        if frame["id"].as_u64() != Some(expected) {
            return Err(Error::Mismatch);
        }
        let result = &frame["result"];
        let session = if self.phase == Phase::Opening && self.operation == Open::New {
            result["sessionId"].as_str()
        } else {
            self.session.as_deref()
        };
        rpc::check_session_hints(frame, session)?;
        if let Some(err) = frame.get("error") {
            rpc::check_error(err)?;
            self.phase = Phase::Failed;
            return Ok(Event::RemoteError);
        }
        if !result.is_object() {
            return Err(Error::Malformed);
        }
        if self.phase == Phase::Initializing {
            if result["protocolVersion"].as_u64() != Some(1) {
                self.phase = Phase::Failed;
                return Err(Error::Unsupported);
            }
            let caps = &result["agentCapabilities"];
            if result.get("agentCapabilities").is_some() && !caps.is_object() {
                return Err(Error::Malformed);
            }
            let load_session = match caps.get("loadSession") {
                None => false,
                Some(v) => v.as_bool().ok_or(Error::Malformed)?,
            };
            self.phase = Phase::Negotiated(load_session);
            Ok(Event::Initialized { load_session })
        } else {
            if self.operation == Open::New {
                self.session = Some(rpc::text(&result["sessionId"])?.to_owned());
            }
            self.models = models::discover(result);
            self.phase = Phase::Live;
            Ok(Event::Opened)
        }
    }

    /// No grant path in the offline draft. Reject only a particular pending request.
    pub fn reject(&mut self, request: &Permission) -> Result<(), Error> {
        if self.phase != Phase::Live || self.prompt.cancelling() {
            return Err(self.inactive());
        }
        let reply = self.permissions.answer(request, Answer::RejectOnce)?;
        self.pipe.frames.push(reply);
        Ok(())
    }

    fn inactive(&self) -> Error {
        if self.phase == Phase::Lost {
            Error::Unknown
        } else {
            Error::State
        }
    }

    /// A possibly delivered request has no implied outcome. Never retry on loss.
    pub fn disconnect(&mut self) -> Error {
        self.phase = Phase::Lost;
        self.prompt = Prompt::Closed;
        self.models = None;
        self.permissions = Requests::default();
        Error::Unknown
    }
}
