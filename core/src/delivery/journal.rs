//! A frozen request owns the only replay/commit path for all five write actions.
//! Local grants and input validation precede run. Domain work borrows the same transaction.
use super::errors::{internal, request_conflict};
use super::{Clock, DeliveryEvent};
use handoff::api::delivery::{
    DecisionPoint, DecisionPointChanged, DeliveryChanged, EvidenceChanged,
};
use handoff::api::ApiError;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{de::DeserializeOwned, Serialize};

pub(super) struct Request<'a> {
    id: &'a str,
    action: &'static str,
    body: String,
}

impl<'a> Request<'a> {
    pub(super) fn freeze(
        id: &'a str,
        action: &'static str,
        actor: &str,
        input: &impl Serialize,
    ) -> Result<Self, ApiError> {
        let body = serde_json::to_string(&serde_json::json!({
            "action": action,
            "actor": actor,
            "input": input,
        }))
        .map_err(internal)?;
        Ok(Self { id, action, body })
    }

    pub(super) fn run<T: Serialize + DeserializeOwned>(
        self,
        db: &mut Connection,
        apply: impl FnOnce(&Transaction) -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        let outcome = if let Some(stored) = dedup_lookup(&tx, self.id, &self.body)? {
            serde_json::from_str(&stored).map_err(internal)?
        } else {
            let fresh = apply(&tx)?;
            let result = serde_json::to_string(&fresh).map_err(internal)?;
            tx.execute(
                "INSERT INTO dapi_requests VALUES(?1,?2,?3,?4)",
                params![self.id, self.action, self.body, result],
            )
            .map_err(internal)?;
            fresh
        };
        tx.commit().map_err(internal)?;
        Ok(outcome)
    }
}

/// Request-id dedup. `Ok(Some(result))` replays the stored outcome;
/// same id with different content is a `RequestConflict`.
fn dedup_lookup(
    tx: &Transaction,
    request_id: &str,
    body: &str,
) -> Result<Option<String>, ApiError> {
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT body, result FROM dapi_requests WHERE request_id=?1",
            [request_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(internal)?;
    match row {
        None => Ok(None),
        Some((stored, result)) if stored == body => Ok(Some(result)),
        Some(_) => Err(request_conflict(format!(
            "请求 {request_id} 已按不同内容提交。"
        ))),
    }
}

pub(super) fn next_id(tx: &Transaction, prefix: &str) -> Result<String, ApiError> {
    tx.execute("INSERT OR IGNORE INTO dapi_meta VALUES('seq', '0')", [])
        .map_err(internal)?;
    let seq: i64 = tx
        .query_row("SELECT value FROM dapi_meta WHERE key='seq'", [], |r| {
            r.get::<_, String>(0).map(|s| s.parse().unwrap_or(0))
        })
        .map_err(internal)?;
    let next = seq + 1;
    tx.execute(
        "UPDATE dapi_meta SET value=?1 WHERE key='seq'",
        [next.to_string()],
    )
    .map_err(internal)?;
    Ok(format!("{prefix}-{next}"))
}

pub(super) fn advance_delivery(tx: &Transaction, id: &str) -> Result<(), ApiError> {
    tx.execute(
        "UPDATE dapi_deliveries SET revision=revision+1 WHERE id=?1",
        [id],
    )
    .map_err(internal)?;
    Ok(())
}

pub(super) fn point_changed(
    tx: &Transaction,
    clock: &dyn Clock,
    point: &DecisionPoint,
    at: &str,
) -> Result<DeliveryEvent, ApiError> {
    emit(
        tx,
        clock,
        &DeliveryEvent::DecisionPointChanged(DecisionPointChanged {
            event_id: String::new(),
            point_id: point.id.clone(),
            delivery_id: point.delivery_id.clone(),
            revision: point.revision,
            recorded_at: at.to_string(),
        }),
    )
}

/// Allocate an event id, stamp it onto the event, persist the event and
/// return the stamped copy for the action outcome.
pub(super) fn emit(
    tx: &Transaction,
    clock: &dyn Clock,
    event: &DeliveryEvent,
) -> Result<DeliveryEvent, ApiError> {
    let id = next_id(tx, "evt")?;
    let at = clock.now();
    let (kind, stamped, payload) = match event {
        DeliveryEvent::DeliveryChanged(e) => {
            let inner = DeliveryChanged {
                event_id: id.clone(),
                ..e.clone()
            };
            (
                "DeliveryChanged",
                DeliveryEvent::DeliveryChanged(inner.clone()),
                serde_json::to_string(&inner).map_err(internal)?,
            )
        }
        DeliveryEvent::EvidenceChanged(e) => {
            let inner = EvidenceChanged {
                event_id: id.clone(),
                ..e.clone()
            };
            (
                "EvidenceChanged",
                DeliveryEvent::EvidenceChanged(inner.clone()),
                serde_json::to_string(&inner).map_err(internal)?,
            )
        }
        DeliveryEvent::DecisionPointChanged(e) => {
            let inner = handoff::api::delivery::DecisionPointChanged {
                event_id: id.clone(),
                ..e.clone()
            };
            (
                "DecisionPointChanged",
                DeliveryEvent::DecisionPointChanged(inner.clone()),
                serde_json::to_string(&inner).map_err(internal)?,
            )
        }
        DeliveryEvent::DecisionRecorded(e) => {
            let inner = handoff::api::delivery::DecisionRecorded {
                event_id: id.clone(),
                ..e.clone()
            };
            (
                "DecisionRecorded",
                DeliveryEvent::DecisionRecorded(inner.clone()),
                serde_json::to_string(&inner).map_err(internal)?,
            )
        }
    };
    // The dapi_events payload is exactly the contract event object (no
    // extra type tag); the kind lives in the dedicated table column.
    tx.execute(
        "INSERT INTO dapi_events VALUES(?1,?2,?3,?4)",
        params![id, kind, payload, at],
    )
    .map_err(internal)?;
    Ok(stamped)
}
