//! Project reads these facts on its own connection, including inside a write transaction.
use super::{DeliveryApi, EvidenceDecisionRow, EvidenceDeliveryRow};
use rusqlite::{params, Connection, OptionalExtension};

impl DeliveryApi {
    /// Read-only helper for project `DeliveryEvidencePort`: runs plain SELECTs
    /// on the caller's current connection (no nested BEGIN, no second file).
    pub(crate) fn evidence_delivery(
        &self,
        db: &Connection,
        delivery_id: &str,
    ) -> rusqlite::Result<Option<EvidenceDeliveryRow>> {
        db.query_row(
            "SELECT d.revision, d.version, d.task_ids, d.criteria,
                    EXISTS(SELECT 1 FROM dapi_deliveries s WHERE s.supersedes_id=d.id)
             FROM dapi_deliveries d WHERE d.id=?1",
            [delivery_id],
            |r| {
                let raw_tasks: String = r.get(2)?;
                Ok(EvidenceDeliveryRow {
                    revision: r.get(0)?,
                    version: r.get(1)?,
                    task_ids: serde_json::from_str(&raw_tasks).unwrap_or_default(),
                    criteria: r.get(3)?,
                    superseded: r.get(4)?,
                })
            },
        )
        .optional()
    }

    pub(crate) fn evidence_points_for_criterion(
        &self,
        db: &Connection,
        delivery_id: &str,
        criterion: &str,
    ) -> rusqlite::Result<(i64, Vec<EvidenceDecisionRow>)> {
        let total: i64 = db.query_row(
            "SELECT count(*) FROM dapi_points WHERE delivery_id=?1 AND criterion=?2",
            params![delivery_id, criterion],
            |r| r.get(0),
        )?;
        let mut stmt = db.prepare(
            "SELECT p.id, p.revision, d.id, d.revision, p.criterion, d.delivery_id, d.version,
                    d.action, p.state,
                    EXISTS(SELECT 1 FROM dapi_decisions d2 WHERE d2.supersedes_id=d.id),
                    (p.decision_id = d.id)
             FROM dapi_points p
             JOIN dapi_decisions d ON d.id = p.decision_id
             WHERE p.delivery_id=?1 AND p.criterion=?2
             ORDER BY p.id",
        )?;
        let rows = stmt
            .query_map(params![delivery_id, criterion], |r| {
                Ok(EvidenceDecisionRow {
                    point_id: r.get(0)?,
                    point_revision: r.get(1)?,
                    decision_id: r.get(2)?,
                    decision_revision: r.get(3)?,
                    criterion: r.get(4)?,
                    delivery_id: r.get(5)?,
                    version: r.get(6)?,
                    action: r.get(7)?,
                    point_state: r.get(8)?,
                    superseded_decision: r.get(9)?,
                    is_current: r.get(10)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok((total, rows))
    }

    pub(crate) fn evidence_decision_by_id(
        &self,
        db: &Connection,
        decision_id: &str,
    ) -> rusqlite::Result<Option<EvidenceDecisionRow>> {
        db.query_row(
            "SELECT p.id, p.revision, d.id, d.revision, p.criterion, d.delivery_id, d.version,
                    d.action, p.state,
                    EXISTS(SELECT 1 FROM dapi_decisions d2 WHERE d2.supersedes_id=d.id),
                    (p.decision_id = d.id)
             FROM dapi_decisions d
             JOIN dapi_points p ON p.id = d.point_id
             WHERE d.id=?1",
            [decision_id],
            |r| {
                Ok(EvidenceDecisionRow {
                    point_id: r.get(0)?,
                    point_revision: r.get(1)?,
                    decision_id: r.get(2)?,
                    decision_revision: r.get(3)?,
                    criterion: r.get(4)?,
                    delivery_id: r.get(5)?,
                    version: r.get(6)?,
                    action: r.get(7)?,
                    point_state: r.get(8)?,
                    superseded_decision: r.get(9)?,
                    is_current: r.get(10)?,
                })
            },
        )
        .optional()
    }
}
