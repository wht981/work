mod basis;
mod recovery;
use super::access::{ambiguous, hidden, invalid, session_unavailable};
use super::read::session_to_public;
use super::store::{registry, sessions};
use super::{
    store, AvailabilitySignal, MODE_FORK, MODE_NEW, SESSION_BOUND, SESSION_CONFLICT,
    SESSION_UNAVAILABLE,
};
pub(super) use basis::Basis;
use handoff::api::harness::{Session, SessionAvailabilityChanged};
use handoff::api::ApiError;
use rusqlite::{OptionalExtension, TransactionBehavior};

impl<P, W> crate::Core<P, W> {
    /// Register one creation or fork intent (called by the execution
    /// domain when it commits a Run; unique intent per logical step).
    pub fn harness_register_intent(
        &mut self,
        chat_id: &str,
        harness_id: &str,
        mode: &str,
        source_session_id: Option<&str>,
        cutoff_id: Option<&str>,
        scope_id: &str,
        run_id: Option<&str>,
    ) -> Result<String, ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        if registry::env(&tx, harness_id)
            .map_err(|e| invalid(e.to_string()))?
            .is_none()
        {
            return Err(hidden());
        }
        match mode {
            MODE_NEW => {
                if source_session_id.is_some() || cutoff_id.is_some() {
                    return Err(invalid("new 意图不带源 Session 与截止点。"));
                }
            }
            MODE_FORK => {
                if source_session_id.is_none() || cutoff_id.is_none() {
                    return Err(invalid("fork 意图必须成对给出源 Session 与截止点。"));
                }
            }
            _ => return Err(invalid(format!("未知意图方式 {mode}。"))),
        }
        let row = sessions::IntentRow {
            id: store::next_id(&tx, "intent", "hintent").map_err(|e| invalid(e.to_string()))?,
            chat_id: chat_id.to_string(),
            harness_id: harness_id.to_string(),
            mode: mode.to_string(),
            source_session_id: source_session_id.map(str::to_string),
            cutoff_id: cutoff_id.map(str::to_string),
            scope_id: scope_id.to_string(),
            run_id: run_id.map(str::to_string),
            state: "pending".to_string(),
        };
        sessions::intent_insert(&tx, &row).map_err(|e| invalid(e.to_string()))?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(row.id)
    }

    /// Record an availability signal for a bound session, atomically with
    /// its SessionAvailabilityChanged event.
    pub fn harness_note_availability(
        &mut self,
        session_id: &str,
        signal: AvailabilitySignal,
        evidence_ok: bool,
    ) -> Result<Session, ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let Some(row) = sessions::session(&tx, session_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(hidden());
        };
        let next = match (signal, row.state.as_str()) {
            (AvailabilitySignal::Lost, SESSION_BOUND | SESSION_CONFLICT) => SESSION_UNAVAILABLE,
            (AvailabilitySignal::Lost, SESSION_UNAVAILABLE) => {
                return Ok(session_to_public(&row));
            }
            (AvailabilitySignal::Contradictory, SESSION_BOUND | SESSION_UNAVAILABLE) => {
                SESSION_CONFLICT
            }
            (AvailabilitySignal::Contradictory, SESSION_CONFLICT) => {
                return Ok(session_to_public(&row));
            }
            (AvailabilitySignal::Recovered, SESSION_UNAVAILABLE) if evidence_ok => SESSION_BOUND,
            (AvailabilitySignal::Recovered, SESSION_UNAVAILABLE) => {
                return Err(ambiguous("恢复归属需要同身份与同范围的可核实证据。"));
            }
            (AvailabilitySignal::Recovered, SESSION_CONFLICT) => {
                return Err(session_unavailable(
                    "归属冲突须人工核清后才能恢复，不能自动复原。",
                ));
            }
            (AvailabilitySignal::Recovered, SESSION_BOUND) => {
                return Ok(session_to_public(&row));
            }
            _ => return Err(invalid("未知的可用性状态迁移。")),
        };
        let session = change_availability(&tx, row, next)?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(session)
    }

    /// Record that a native thread's logical write lock is held (09/10
    /// territory; preview reports it as busy).
    pub fn harness_note_writer(
        &mut self,
        session_id: &str,
        request_id: &str,
    ) -> Result<(), ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let Some(row) = sessions::session(&tx, session_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(hidden());
        };
        let Some(key) = row.native_key else {
            return Err(invalid("未绑定 Session 没有写权键。"));
        };
        if request_id.trim().is_empty() {
            return Err(invalid("写入者标识不能为空。"));
        }
        let owner: Option<String> = tx
            .query_row(
                "SELECT request_id FROM harness_writer WHERE native_key=?1",
                [&key],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| invalid(e.to_string()))?;
        if let Some(owner) = owner {
            return if owner == request_id {
                Ok(())
            } else {
                Err(writer_busy())
            };
        }
        if row.state != SESSION_BOUND {
            return Err(session_unavailable("线程归属未核实，不能登记新写入者。"));
        }
        sessions::writer_set(&tx, &key, request_id).map_err(|e| invalid(e.to_string()))?;
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(())
    }

    pub fn harness_clear_writer(&mut self, session_id: &str) -> Result<(), ApiError> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| invalid(e.to_string()))?;
        store::ensure(&tx).map_err(|e| invalid(e.to_string()))?;
        let Some(row) = sessions::session(&tx, session_id).map_err(|e| invalid(e.to_string()))?
        else {
            return Err(hidden());
        };
        if let Some(key) = row.native_key {
            sessions::writer_clear(&tx, &key).map_err(|e| invalid(e.to_string()))?;
        }
        tx.commit().map_err(|e| invalid(e.to_string()))?;
        Ok(())
    }
}

fn change_availability(
    tx: &rusqlite::Transaction<'_>,
    mut row: sessions::SessionRow,
    next: &str,
) -> Result<Session, ApiError> {
    // Even a transition back to bound invalidates handles opened while lost.
    // The next port-equipped sweep releases them after this commit.
    super::subscriptions::stop_session(tx, &row.id)?;
    let revision = row.revision + 1;
    sessions::session_set_state(tx, &row.id, next, revision).map_err(|e| invalid(e.to_string()))?;
    let event = SessionAvailabilityChanged {
        event_id: store::next_id(tx, "event", "hevent").map_err(|e| invalid(e.to_string()))?,
        session_id: row.id.clone(),
        revision,
        state: next.to_string(),
    };
    store::event_insert(
        tx,
        &store::EventRow {
            event_id: event.event_id.clone(),
            revision,
            kind: "SessionAvailabilityChanged".to_string(),
            payload: serde_json::to_string(&event).map_err(|e| invalid(e.to_string()))?,
        },
    )
    .map_err(|e| invalid(e.to_string()))?;
    row.revision = revision;
    row.state = next.into();
    Ok(session_to_public(&row))
}

fn writer_busy() -> ApiError {
    ApiError::new(
        handoff::api::code::WRITE_LOCK_HELD,
        "原线程仍有写入者，不能接管。",
        None,
        &["核对原尝试"],
    )
}
