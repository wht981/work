use crate::events::IncomingEvent;

/// Convert a stored project event to an `IncomingEvent` with verified domain
/// source `"project"` and top-level event name (`kind`), never `payload.kind`.
pub fn project_event_to_incoming(
    event: &crate::project::StoredEvent,
    archive: &str,
    account: &str,
) -> IncomingEvent {
    IncomingEvent::new(
        archive,
        "project",
        account,
        event.kind.clone(),
        event.payload.clone(),
    )
}

/// Convert a stored chat event row to its exact contract payload and domain source `"chat"`.
pub fn chat_event_to_incoming(
    row: &crate::chat::ChatEventRow,
    archive: &str,
    account: &str,
) -> IncomingEvent {
    let payload = match row.kind.as_str() {
        "CheckpointSaved" => serde_json::json!({
            "eventId": row.event_id,
            "chatId": row.chat_id,
            "checkpointId": row.checkpoint_id,
            "draftId": row.draft_id,
            "draftRevision": row.draft_revision,
        }),
        "MessageSaved" => serde_json::json!({
            "eventId": row.event_id,
            "chatId": row.chat_id,
            "messageId": row.message_id,
            "revision": row.revision,
        }),
        _ => serde_json::json!({
            "eventId": row.event_id,
            "chatId": row.chat_id,
            "revision": row.revision,
            "change": row.detail,
        }),
    };
    IncomingEvent::new(archive, "chat", account, row.kind.clone(), payload)
}

/// Convert a dispatch `ExecutionEvent` to `IncomingEvent` (`source = "execution"`).
pub fn execution_event_to_incoming(
    event: &crate::dispatch::ExecutionEvent,
    archive: &str,
    account: &str,
) -> IncomingEvent {
    let (kind, value) = match event {
        crate::dispatch::ExecutionEvent::RunChanged(e) => {
            ("RunChanged", serde_json::to_value(e).unwrap_or_default())
        }
        crate::dispatch::ExecutionEvent::ReceiptRecorded(e) => (
            "ReceiptRecorded",
            serde_json::to_value(e).unwrap_or_default(),
        ),
        crate::dispatch::ExecutionEvent::ExecutionGrantChanged(e) => (
            "ExecutionGrantChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
        crate::dispatch::ExecutionEvent::RunApprovalChanged(e) => (
            "RunApprovalChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
        crate::dispatch::ExecutionEvent::RunStopChanged(e) => (
            "RunStopChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
        crate::dispatch::ExecutionEvent::ToolReturnChanged(e) => (
            "ToolReturnChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
    };
    IncomingEvent::new(archive, "execution", account, kind, value)
}

/// Convert a coordination domain event enum to `IncomingEvent` (`source = "coordination"`,
/// `kind` = contract event name, not `ParticipantChanged.payload.kind`).
pub fn coordination_event_to_incoming(
    event: &crate::coordination::CoordinationEvent,
    archive: &str,
    account: &str,
) -> IncomingEvent {
    let (kind, value) = match event {
        crate::coordination::CoordinationEvent::ParticipantChanged(e) => (
            "ParticipantChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
        crate::coordination::CoordinationEvent::DirectorChanged(e) => (
            "DirectorChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
        crate::coordination::CoordinationEvent::CoordinationChanged(e) => (
            "CoordinationChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
        crate::coordination::CoordinationEvent::InvitationChanged(e) => (
            "InvitationChanged",
            serde_json::to_value(e).unwrap_or_default(),
        ),
    };
    IncomingEvent::new(archive, "coordination", account, kind, value)
}
