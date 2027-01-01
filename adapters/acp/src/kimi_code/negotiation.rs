//! One offline command observation and one ACP initialize exchange.
//! No command execution, fallback, authentication or session creation.
use super::{Kimi, CLIENT, PRODUCT};
use crate::{rpc, transport::BoundFrame, Admission, Error, Event, MockPipe, Phase, Scope};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    Subcommand,
    LegacyFlag,
}

/// Outcome for exactly the observed argument vector, independent of --version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandStatus {
    Supported,
    Unsupported,
    LoginRequired,
}

/// The caller binds a candidate installation to its scope out of band.
/// Product identity is a separate observation, never the executable basename.
pub struct Probe<'a> {
    pub origin: &'a Scope,
    pub product: &'a str,
    pub version: Option<&'a str>,
    pub args: &'a [&'a str],
    pub status: CommandStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchError {
    DesktopOnly,
    Missing,
    Incompatible,
    LoginRequired,
    Protocol(Error),
}

impl Probe<'_> {
    fn identify(&self, scope: &Scope, pinned: &str) -> Result<Launch, LaunchError> {
        if self.origin != scope {
            return Err(LaunchError::Protocol(Error::Origin));
        }
        if self.product != PRODUCT || self.version != Some(pinned) {
            return Err(LaunchError::Incompatible);
        }
        let variant = match self.args {
            ["acp"] => Launch::Subcommand,
            ["--acp"] => Launch::LegacyFlag,
            _ => return Err(LaunchError::Incompatible),
        };
        match self.status {
            CommandStatus::Supported => Ok(variant),
            CommandStatus::Unsupported => Err(LaunchError::Incompatible),
            CommandStatus::LoginRequired => Err(LaunchError::LoginRequired),
        }
    }
}

/// Only initialization is possible. Failed negotiation consumes this connection.
pub struct Pending {
    kimi: Kimi,
}

/// A live connection's protocol evidence, independent of session state.
#[derive(Debug, PartialEq, Eq)]
pub struct Handshake<'a> {
    pub scope: &'a Scope,
    pub version: &'a str,
    pub load_session: bool,
}

impl Kimi {
    /// Only a checked probe and its strict initialize response establish
    /// this evidence. Legacy receive can reach the same ACP phases without either.
    pub fn negotiated(&self) -> Option<Handshake<'_>> {
        if !self.strict_handshake {
            return None;
        }
        match self.link.phase {
            Phase::Negotiated(_) | Phase::Opening | Phase::Live => Some(Handshake {
                scope: &self.link.pipe.origin,
                version: &self.version,
                load_session: self.load_session,
            }),
            _ => None,
        }
    }

    /// None from the local record provider means no installed candidate.
    /// A granted open authorizes neither a real process nor an account lookup.
    pub fn probe<'a>(
        admission: Admission,
        pinned: &str,
        inspect: impl FnOnce() -> Option<Probe<'a>>,
        inject: impl FnOnce(Launch) -> MockPipe,
    ) -> Result<Pending, LaunchError> {
        let variant = identify(&admission, pinned, || inspect().ok_or(LaunchError::Missing))?;
        Kimi::start(admission, pinned, || inject(variant))
            .map(|kimi| Pending { kimi })
            .map_err(LaunchError::Protocol)
    }
}

pub(super) fn identify<'a>(
    admission: &Admission,
    pinned: &str,
    inspect: impl FnOnce() -> Result<Probe<'a>, LaunchError>,
) -> Result<Launch, LaunchError> {
    let Admission::Granted { scope, .. } = admission else {
        return Err(LaunchError::Protocol(Error::Unauthorized));
    };
    if scope.client != CLIENT || !scope.valid() {
        return Err(LaunchError::Protocol(Error::Origin));
    }
    if !rpc::id(pinned) {
        return Err(LaunchError::Incompatible);
    }
    inspect()?.identify(scope, pinned)
}

impl Pending {
    pub fn sent(&self) -> &[Value] {
        self.kimi.sent()
    }

    /// Success proves protocol readiness only. A list of authentication
    /// mechanisms says nothing about the current login or model availability.
    pub fn negotiate(mut self, origin: &Scope, raw: &[u8]) -> Result<Kimi, LaunchError> {
        let bound = self
            .kimi
            .link
            .receive_bound(origin, raw)
            .map_err(LaunchError::Protocol)?;
        self.kimi.load_session = handshake(&bound, &self.kimi.version)?;
        self.kimi.strict_handshake = true;
        Ok(self.kimi)
    }
}

pub(super) fn remote_error(frame: &Value) -> LaunchError {
    if frame["error"]["code"].as_i64() == Some(-32000) {
        LaunchError::LoginRequired
    } else {
        LaunchError::Protocol(Error::Unknown)
    }
}

pub(super) fn handshake(bound: &BoundFrame, pinned: &str) -> Result<bool, LaunchError> {
    match bound.delivery.event {
        Event::Initialized { load_session } => {
            verify_agent(&bound.frame["result"], pinned).map_err(LaunchError::Protocol)?;
            verify_capabilities(&bound.frame)?;
            Ok(load_session)
        }
        Event::RemoteError => Err(remote_error(&bound.frame)),
        _ => Err(LaunchError::Protocol(Error::State)),
    }
}

pub(super) fn verify_agent(result: &Value, pinned: &str) -> Result<(), Error> {
    let info = &result["agentInfo"];
    if info["name"] != PRODUCT || info["version"] != pinned {
        return Err(Error::Mismatch);
    }
    Ok(())
}

// The public parser handles framing, duplicates, protocol version and the
// loadSession boolean. This stricter path accepts only the observed fields.
// Neither end may smuggle in new permission or capability declarations.
pub(super) fn only(value: &Value, allowed: &[&str]) -> Result<(), LaunchError> {
    let fields = value
        .as_object()
        .ok_or(LaunchError::Protocol(Error::Malformed))?;
    if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(LaunchError::Protocol(Error::Unsupported));
    }
    Ok(())
}

pub(super) fn verify_capabilities(frame: &Value) -> Result<(), LaunchError> {
    only(frame, &["jsonrpc", "id", "result"])?;
    let result = &frame["result"];
    only(
        result,
        &[
            "protocolVersion",
            "agentInfo",
            "agentCapabilities",
            "authMethods",
        ],
    )?;
    only(&result["agentInfo"], &["name", "version"])?;
    if let Some(caps) = result.get("agentCapabilities") {
        only(caps, &["loadSession"])?;
    }
    if let Some(methods) = result.get("authMethods") {
        let methods = methods
            .as_array()
            .ok_or(LaunchError::Protocol(Error::Malformed))?;
        for method in methods {
            only(method, &["id", "name", "description"])?;
            rpc::text(&method["id"]).map_err(LaunchError::Protocol)?;
            rpc::text(&method["name"]).map_err(LaunchError::Protocol)?;
            if method.get("description").is_some_and(|d| !d.is_string()) {
                return Err(LaunchError::Protocol(Error::Malformed));
            }
        }
    }
    Ok(())
}
