//! On the planning commit only the generic selection and event inputs exist.
//! Rust gives inherent methods precedence over these extensions on V2/V4.
//! The old Core receives the events verbatim. Nothing here buffers, sorts,
//! deduplicates or infers a gap. Missing sequence support must fail J04.
use handoff::api::chat::SelectChatTarget;
use records::{
    chat::{ChatAuth, ChatResult, SelectChatTargetResult},
    compose::{ComposedChat, SessionPrincipal},
    events::{Failure, IncomingEvent, IngestOutcome},
    Core,
};

pub trait BaselineSelection {
    fn switch_model(
        &mut self,
        auth: &ChatAuth,
        req: &SelectChatTarget,
    ) -> ChatResult<SelectChatTargetResult>;
}
impl BaselineSelection for ComposedChat<'_, (), ()> {
    fn switch_model(
        &mut self,
        auth: &ChatAuth,
        req: &SelectChatTarget,
    ) -> ChatResult<SelectChatTargetResult> {
        self.select_chat_target(auth, req)
    }
}

pub struct Unsequenced;
impl Unsequenced {
    pub fn gap(&self) -> Option<u64> {
        panic!("baseline Core lacks the public V4 sequence and gap API")
    }
}
pub trait BaselineEvents {
    fn compose_message_stream(
        &self,
        _: &SessionPrincipal,
        _: i64,
        _: &str,
        _: u64,
    ) -> Result<Unsequenced, Failure> {
        Ok(Unsequenced)
    }
    fn compose_ingest_message(
        &self,
        s: &SessionPrincipal,
        now: i64,
        _: &mut Unsequenced,
        _: u64,
        event: IncomingEvent,
    ) -> Result<Vec<IngestOutcome>, Failure>;
}
impl BaselineEvents for Core {
    fn compose_ingest_message(
        &self,
        s: &SessionPrincipal,
        now: i64,
        _: &mut Unsequenced,
        _: u64,
        event: IncomingEvent,
    ) -> Result<Vec<IngestOutcome>, Failure> {
        self.compose_ingest_events(s, now, vec![event])
    }
}
