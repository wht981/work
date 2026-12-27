//! LF-delimited ACP in memory. The source comes only from the admitted pipe.
//! No process, socket, background reader, retry loop or outbound write.
mod prompt;

pub use crate::rpc::MAX_FRAME_BYTES;
use crate::{Admission, Delivery, Error, MockPipe, Models, Permission, Protocol, Scope};
pub(super) use prompt::Prompt;
use serde_json::Value;
use std::sync::{Arc, Weak};

/// Both projections come from one validation and one state transition. The
/// original JSON is for local dialect checks, not a second call to receive.
#[derive(Debug)]
pub struct BoundFrame {
    pub(super) delivery: Delivery,
    pub(super) frame: Value,
}

impl BoundFrame {
    pub fn delivery(&self) -> &Delivery {
        &self.delivery
    }

    pub fn frame(&self) -> &Value {
        &self.frame
    }

    pub fn into_parts(self) -> (Delivery, Value) {
        (self.delivery, self.frame)
    }
}

/// A single synthetic output, released only for its original route.
#[must_use]
pub struct Outbound {
    origin: Scope,
    bytes: Vec<u8>,
    channel: Weak<()>,
}

impl Outbound {
    pub fn into_bytes(self, target: &Scope) -> Result<Vec<u8>, Error> {
        if &self.origin != target {
            return Err(Error::Origin);
        }
        if self.channel.upgrade().is_none() {
            return Err(Error::Unknown);
        }
        Ok(self.bytes)
    }
}

/// Owns one decoder and protocol for the lifetime of one admitted channel.
/// Synchronous delivery leaves no queue of unconsumed inbound frames.
pub struct Stream {
    link: Protocol,
    partial: Vec<u8>,
    channel: Option<Arc<()>>,
}

impl Stream {
    pub fn start(
        admission: Admission,
        inject: impl FnOnce() -> MockPipe,
    ) -> Result<(Self, Outbound), Error> {
        let link = Protocol::start(admission, inject)?;
        let stream = Self {
            link,
            partial: Vec::new(),
            channel: Some(Arc::new(())),
        };
        let init = stream.output();
        Ok((stream, init))
    }

    /// Empty reads are not EOF. A bad source never touches the current prefix.
    /// Deliver each complete line in order, including recoverable RPC errors.
    /// Fatal framing errors stop this incarnation after any earlier deliveries.
    pub fn feed(
        &mut self,
        origin: &Scope,
        bytes: &[u8],
        mut emit: impl FnMut(Result<BoundFrame, Error>),
    ) -> Result<(), Error> {
        self.link.check_origin(origin)?;
        for part in bytes.split_inclusive(|&byte| byte == b'\n') {
            let line = part.strip_suffix(b"\n");
            let fragment = line.unwrap_or(part);
            if fragment.len() > MAX_FRAME_BYTES - self.partial.len() {
                self.close();
                return Err(Error::Limit);
            }
            self.partial.extend_from_slice(fragment);
            if line.is_none() {
                continue;
            }
            let result = self.link.receive_bound(origin, &self.partial);
            self.partial.clear();
            if let Err(Error::Malformed) = result {
                self.close();
                return Err(Error::Malformed);
            }
            emit(result);
        }
        Ok(())
    }

    /// A clean EOF is still no evidence of a pending request's outcome.
    pub fn eof(&mut self, origin: &Scope) -> Error {
        if let Err(error) = self.link.check_origin(origin) {
            return error;
        }
        let truncated = !self.partial.is_empty();
        self.close();
        if truncated {
            Error::Truncated
        } else {
            Error::Unknown
        }
    }

    fn close(&mut self) {
        self.channel = None;
        self.partial.clear();
        self.link.disconnect();
    }

    /// Do not reinterpret a partially read reply or permission across actions.
    fn at_boundary(&self) -> Result<(), Error> {
        if !self.partial.is_empty() {
            return Err(Error::State);
        }
        Ok(())
    }

    pub fn open(&mut self) -> Result<Outbound, Error> {
        self.at_boundary()?;
        self.link.open()?;
        Ok(self.output())
    }

    pub fn watch_prompt(
        &mut self,
        origin: &Scope,
        session: &str,
        request: Value,
    ) -> Result<(), Error> {
        self.at_boundary()?;
        self.link.watch_prompt(origin, session, request)
    }

    pub fn cancel(
        &mut self,
        origin: &Scope,
        session: &str,
        request: &Value,
    ) -> Result<Outbound, Error> {
        self.at_boundary()?;
        self.link.cancel(origin, session, request)?;
        Ok(self.output())
    }

    pub fn reject(&mut self, ticket: &Permission) -> Result<Outbound, Error> {
        self.at_boundary()?;
        self.link.reject(ticket)?;
        Ok(self.output())
    }

    pub fn cancel_permission(&mut self, ticket: &Permission) -> Result<Outbound, Error> {
        self.at_boundary()?;
        self.link.cancel_permission(ticket)?;
        Ok(self.output())
    }

    pub fn models(&self) -> Option<&Models> {
        self.link.models()
    }

    /// Read-only mock transcript. Only explicit actions append to it.
    pub fn sent(&self) -> &[Value] {
        self.link.sent()
    }

    fn output(&self) -> Outbound {
        let frame = self
            .sent()
            .last()
            .expect("successful action recorded one frame");
        let mut bytes = serde_json::to_vec(frame).expect("JSON value");
        bytes.push(b'\n');
        Outbound {
            origin: self.link.pipe.origin.clone(),
            bytes,
            channel: Arc::downgrade(self.channel.as_ref().expect("active channel")),
        }
    }
}
