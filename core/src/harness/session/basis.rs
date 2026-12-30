//! Only fresh, explicit inspections may add evidence to a recorded result.
//! Subscriptions must already carry their evidence at creation.
use super::super::access::{invalid, stale};
pub(in crate::harness) use super::super::inspection::Basis;
use handoff::api::ApiError;

impl Basis {
    /// Replays and all subscription polls compare the original evidence.
    pub(in crate::harness) fn verify(
        &self,
        tx: &rusqlite::Transaction<'_>,
        request_id: &str,
        outcome: &str,
        allow_first: bool,
    ) -> Result<(), ApiError> {
        let mut record: serde_json::Value =
            serde_json::from_str(outcome).map_err(|_| invalid("读取登记损坏。"))?;
        let current = serde_json::to_value(self).map_err(|e| invalid(e.to_string()))?;
        match record.get("observationBasis") {
            Some(original) if *original == current => Ok(()),
            None if allow_first && record.get("ok").is_some() => {
                record["observationBasis"] = current;
                super::super::journal::dedup_finish(tx, request_id, &record.to_string())
            }
            _ => Err(stale("原会话、线程、读权或代次已变化，请重新核对。")),
        }
    }
}
