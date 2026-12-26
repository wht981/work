use super::{store, DResult, Failure, IncomingEvent};
use serde_json::{json, Value};

/// 信封映射表：按导出契约记录每种事件的身份字段和时间字段。`ViewChanged`
/// 为 `id`；chat/harness/project 三类无时间戳；其余为 `occurredAt`/`at`/
/// `recordedAt`。表外事件显式拒绝为 `unsupported`。
pub(crate) fn envelope_mapping(
    kind: &str,
) -> Option<(&'static str, &'static str, Option<&'static str>)> {
    let row = match kind {
        "ViewChanged" => ("events", "id", None),
        "ChatChanged" | "MessageSaved" | "CheckpointSaved" => ("chat", "eventId", None),
        "SessionAvailabilityChanged" | "HarnessCapabilitiesChanged" | "SessionBound" => {
            ("harness", "eventId", None)
        }
        "RunChanged"
        | "ReceiptRecorded"
        | "ExecutionGrantChanged"
        | "RunApprovalChanged"
        | "RunStopChanged"
        | "ToolReturnChanged" => ("execution", "eventId", Some("occurredAt")),
        "ProjectChanged" | "GoalCreated" | "TaskChanged" => ("project", "eventId", None),
        "TaskLinkChanged" => ("project", "eventId", Some("at")),
        "DirectorChanged" | "InvitationChanged" | "CoordinationChanged" | "ParticipantChanged" => {
            ("coordination", "eventId", Some("at"))
        }
        "SourceChanged"
        | "MaterialVersionObserved"
        | "ReferenceChanged"
        | "LocationChanged"
        | "GitObserved" => ("files", "eventId", Some("at")),
        "DeliveryChanged" | "EvidenceChanged" | "DecisionPointChanged" | "DecisionRecorded" => {
            ("delivery", "eventId", Some("recordedAt"))
        }
        _ => return None,
    };
    Some(row)
}

/// 内部归一化信封（fixture 同类适配，不冒充公共契约类型）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NormalizedEnvelope {
    pub archive: String,
    pub source: String,
    pub account: String,
    pub kind: String,
    pub event_id: String,
    pub revision: i64,
    pub timestamp: Option<String>,
    pub timestamp_field: Option<&'static str>,
    pub id_field: &'static str,
    pub payload: Value,
    pub content: String,
    pub epoch: Option<i64>,
}

pub(crate) fn normalize_event(event: &IncomingEvent) -> DResult<NormalizedEnvelope> {
    if !store::non_empty(&event.archive)
        || !store::non_empty(&event.source)
        || !store::non_empty(&event.account)
    {
        return Err(Failure::Unsupported("档案、来源或账户为空".to_string()));
    }
    let Some((domain, id_field, timestamp_field)) = envelope_mapping(&event.kind) else {
        return Err(Failure::Unsupported(format!("未知事件类型 {}", event.kind)));
    };
    if event.source != domain {
        return Err(Failure::Unsupported(format!(
            "事件来源 {} 与事件类型 {} 所属域 {} 不一致",
            event.source, event.kind, domain
        )));
    }
    let Some(id_value) = event.payload.get(id_field).and_then(Value::as_str) else {
        return Err(Failure::Unsupported(format!("事件缺少身份字段 {id_field}")));
    };
    if !store::non_empty(id_value) {
        return Err(Failure::Unsupported("事件身份为空".to_string()));
    }
    let revision = if event.kind == "CheckpointSaved" {
        // CheckpointSaved 契约字段为 draftRevision，不往契约外塞 revision。
        event
            .payload
            .get("draftRevision")
            .or_else(|| event.payload.get("revision"))
    } else {
        event.payload.get("revision")
    }
    .and_then(Value::as_i64)
    .filter(|r| *r >= 0)
    .ok_or_else(|| Failure::Unsupported("事件缺少合法 revision/draftRevision".to_string()))?;
    let timestamp = match timestamp_field {
        None => None,
        Some(field) => match event.payload.get(field) {
            None | Some(Value::Null) => None,
            Some(Value::String(value)) if store::non_empty(value) => Some(value.clone()),
            Some(_) => {
                return Err(Failure::Unsupported(format!(
                    "事件时间戳字段 {field} 类型非法"
                )))
            }
        },
    };
    let canonical = json!({
        "kind": event.kind,
        "eventId": id_value,
        "revision": revision,
        "timestamp": timestamp,
        "payload": event.payload,
    });
    let content = serde_json::to_string(&canonical)
        .map_err(|e| Failure::Unsupported(format!("事件内容序列化失败：{e}")))?;
    Ok(NormalizedEnvelope {
        archive: event.archive.clone(),
        source: event.source.clone(),
        account: event.account.clone(),
        kind: event.kind.clone(),
        event_id: id_value.to_string(),
        revision,
        timestamp,
        timestamp_field,
        id_field,
        payload: event.payload.clone(),
        content,
        epoch: event.epoch,
    })
}
