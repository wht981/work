use super::{FrozenSend, ACTION};
use crate::chat::{err, persist_err, ChatResult};
use handoff::api::code;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// Keep the existing FrozenSend fields readable by receipt/reconcile and old
/// databases. Only an explicit retry records additional request parameters.
#[derive(Serialize, Deserialize)]
pub(super) struct AttemptInput {
    #[serde(flatten)]
    pub frozen: FrozenSend,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub bot: Option<crate::chat::catalog::BotPin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<Retry>,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Retry {
    original_request_id: String,
    grant_id: String,
    source_id: String,
}

impl Retry {
    pub(super) fn new(original: &str, grant: &str, source: &str) -> Self {
        Self {
            original_request_id: original.into(),
            grant_id: grant.into(),
            source_id: source.into(),
        }
    }

    /// A confirmation covers the exact saved message and its original
    /// destination. It never selects content from the current draft.
    pub(super) fn check(
        &self,
        db: &Connection,
        principal: &str,
        next: &FrozenSend,
    ) -> ChatResult<()> {
        let denied = || {
            err(
                code::NOT_PERMITTED,
                "无法确认原消息在相同目标上未发，保留原尝试。",
                Some(ACTION.into()),
                &["查原尝试"],
            )
        };
        let json: String = db
            .query_row(
                "SELECT frozen FROM chat_attempts
             WHERE request_id=?1 AND principal=?2 AND state='not_sent' AND writer=0
               AND chat_id=?3 AND message_id=?4 AND route_id=?5 AND selection=?6 AND generation=?7",
                params![
                    self.original_request_id,
                    principal,
                    next.chat_id,
                    next.message_id,
                    next.route_id,
                    next.selection,
                    next.generation
                ],
                |r| r.get(0),
            )
            .optional()
            .map_err(persist_err)?
            .ok_or_else(denied)?;
        let mut old: FrozenSend = serde_json::from_str(&json).map_err(persist_err)?;
        if old.request_id != self.original_request_id || old.source_id != self.source_id {
            return Err(denied());
        }
        old.request_id.clone_from(&next.request_id);
        if old != *next {
            return Err(denied());
        }
        Ok(())
    }
}
