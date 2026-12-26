use crate::{permissions::Answer, rpc, Error, Event, Permission, Phase, Protocol, Scope};
use serde_json::{json, Value};

/// One caller-observed prompt per offline connection. Closing the observation
/// cannot close the session or stop unrelated background updates.
pub(crate) enum Prompt {
    Idle,
    Pending { request: Value, cancelling: bool },
    Closed,
}

impl Prompt {
    pub(crate) fn cancelling(&self) -> bool {
        matches!(
            self,
            Self::Pending {
                cancelling: true,
                ..
            }
        )
    }
}

impl Protocol {
    fn check_target(&self, origin: &Scope, session: &str) -> Result<(), Error> {
        self.check_origin(origin)?;
        if self.phase != Phase::Live {
            return Err(self.inactive());
        }
        if self.session.as_deref() != Some(session) {
            return Err(Error::Mismatch);
        }
        Ok(())
    }

    /// Register a pre-existing synthetic prompt. There is no prompt write API.
    pub fn watch_prompt(
        &mut self,
        origin: &Scope,
        session: &str,
        request: Value,
    ) -> Result<(), Error> {
        self.check_target(origin, session)?;
        if !matches!(self.prompt, Prompt::Idle) || self.permissions.has_pending() {
            return Err(Error::State);
        }
        if !rpc::request_id(&request) || matches!(request.as_i64(), Some(1 | 2)) {
            return Err(Error::Malformed);
        }
        self.prompt = Prompt::Pending {
            request,
            cancelling: false,
        };
        Ok(())
    }

    /// The request id is a local guard. ACP cancellation itself is a notification.
    pub fn cancel(&mut self, origin: &Scope, session: &str, request: &Value) -> Result<(), Error> {
        self.check_target(origin, session)?;
        let Prompt::Pending {
            request: expected,
            cancelling,
        } = &mut self.prompt
        else {
            return Err(Error::State);
        };
        if request != expected {
            return Err(Error::Mismatch);
        }
        if *cancelling {
            return Err(Error::Duplicate);
        }
        *cancelling = true;
        self.pipe.frames.push(json!({
            "jsonrpc":"2.0", "method":"session/cancel", "params":{"sessionId":session}
        }));
        Ok(())
    }

    /// The caller explicitly answers each outstanding ticket. No automatic sends.
    pub fn cancel_permission(&mut self, ticket: &Permission) -> Result<(), Error> {
        if !self.prompt.cancelling() {
            return Err(self.inactive());
        }
        let reply = self.permissions.answer(ticket, Answer::Cancelled)?;
        self.pipe.frames.push(reply);
        Ok(())
    }

    pub(crate) fn prompt_response(&mut self, frame: &Value) -> Result<Event, Error> {
        let Prompt::Pending { request, .. } = &self.prompt else {
            return Err(Error::State);
        };
        if &frame["id"] != request {
            return Err(Error::Mismatch);
        }
        rpc::check_response_session(frame, self.session.as_deref())?;
        let event = if let Some(error) = frame.get("error") {
            rpc::check_error(error)?;
            Event::RemoteError
        } else {
            Event::Prompt {
                request: request.clone(),
                stop_reason: rpc::text(&frame["result"]["stopReason"])?.to_owned(),
            }
        };
        self.prompt = Prompt::Closed;
        self.permissions.retire_pending();
        Ok(event)
    }
}
