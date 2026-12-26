//! Decode registry facts without starting transactions or choosing an action.
use super::errors::internal;
use handoff::api::delivery::{
    Artifact, ArtifactVersion, Decision, DecisionPoint, Delivery, Evidence, Report,
};
use handoff::api::ApiError;
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn get_artifact(tx: &Transaction, id: &str) -> Result<Option<Artifact>, ApiError> {
    tx.query_row(
        "SELECT id, current_version, revision FROM dapi_artifacts WHERE id=?1",
        [id],
        |r| {
            Ok(Artifact {
                id: r.get(0)?,
                current_version: r.get(1)?,
                revision: r.get(2)?,
            })
        },
    )
    .optional()
    .map_err(internal)
}

pub(super) fn get_artifact_version(
    tx: &Transaction,
    id: &str,
) -> Result<Option<ArtifactVersion>, ApiError> {
    tx.query_row(
        "SELECT id, artifact_id, version, material_id, material_version_id
         FROM dapi_artifact_versions WHERE id=?1",
        [id],
        |r| {
            Ok(ArtifactVersion {
                id: r.get(0)?,
                artifact_id: r.get(1)?,
                version: r.get(2)?,
                material_id: r.get(3)?,
                material_version_id: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(internal)
}

pub(super) fn get_report(tx: &Transaction, id: &str) -> Result<Option<Report>, ApiError> {
    tx.query_row(
        "SELECT id, source_id, account_id, external_id, event_id,
                observed_at, recorded_at, text_ref, state, revision
         FROM dapi_reports WHERE id=?1",
        [id],
        |r| {
            Ok(Report {
                id: r.get(0)?,
                source_id: r.get(1)?,
                account_id: r.get(2)?,
                external_id: r.get(3)?,
                event_id: r.get(4)?,
                observed_at: r.get(5)?,
                recorded_at: r.get(6)?,
                text_ref: r.get(7)?,
                state: r.get(8)?,
                revision: r.get(9)?,
            })
        },
    )
    .optional()
    .map_err(internal)
}

pub(super) fn get_delivery(tx: &Transaction, id: &str) -> Result<Option<Delivery>, ApiError> {
    let row = tx
        .query_row(
            "SELECT id, version, revision, artifact_version_ids, report_ids,
                    recipient_id, criteria, task_ids, run_id, receipt_id,
                    supersedes_id, recorded_at
             FROM dapi_deliveries WHERE id=?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                    r.get::<_, Option<String>>(10)?,
                    r.get::<_, String>(11)?,
                ))
            },
        )
        .optional()
        .map_err(internal)?;
    row.map(
        |(id, version, revision, avs, reps, recipient, criteria, tasks, run, receipt, sup, at)| {
            Ok(Delivery {
                id,
                version,
                revision,
                artifact_version_ids: serde_json::from_str(&avs).map_err(internal)?,
                report_ids: serde_json::from_str(&reps).map_err(internal)?,
                recipient_id: recipient,
                criteria,
                task_ids: serde_json::from_str(&tasks).map_err(internal)?,
                run_id: run,
                receipt_id: receipt,
                supersedes_id: sup,
                recorded_at: at,
            })
        },
    )
    .transpose()
}

/// A decision point plus its registration-time frozen verification method.
/// `required_method` is core-internal: the public DecisionPoint record has
/// no such field, so it stays in storage and is enforced at decision time.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PointRow {
    pub(super) point: DecisionPoint,
    pub(super) required_method: Option<String>,
}

fn point_from_row(r: &rusqlite::Row) -> rusqlite::Result<PointRow> {
    Ok(PointRow {
        point: DecisionPoint {
            id: r.get(0)?,
            group_id: r.get(1)?,
            delivery_id: r.get(2)?,
            target_id: r.get(3)?,
            version: r.get(4)?,
            criterion: r.get(5)?,
            revision: r.get(7)?,
            state: r.get(8)?,
            decision_id: r.get(9)?,
        },
        required_method: r.get(6)?,
    })
}

pub(super) const POINT_COLS: &str =
    "id, group_id, delivery_id, target_id, version, criterion, required_method,
     revision, state, decision_id";

pub(super) fn get_point(tx: &Transaction, id: &str) -> Result<Option<PointRow>, ApiError> {
    tx.query_row(
        &format!("SELECT {POINT_COLS} FROM dapi_points WHERE id=?1"),
        [id],
        point_from_row,
    )
    .optional()
    .map_err(internal)
}

pub(super) fn points_of_delivery(
    tx: &Transaction,
    delivery_id: &str,
) -> Result<Vec<PointRow>, ApiError> {
    let mut stmt = tx
        .prepare(&format!(
            "SELECT {POINT_COLS} FROM dapi_points WHERE delivery_id=?1 ORDER BY id"
        ))
        .map_err(internal)?;
    let rows = stmt
        .query_map([delivery_id], point_from_row)
        .map_err(internal)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(internal)?;
    Ok(rows)
}

pub(super) fn get_decision(tx: &Transaction, id: &str) -> Result<Option<Decision>, ApiError> {
    let row = tx
        .query_row(
            "SELECT id, point_id, delivery_id, target_id, version, criterion,
                    actor_id, action, evidence_ids, reason, revision,
                    supersedes_id, recorded_at
             FROM dapi_decisions WHERE id=?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, i64>(10)?,
                    r.get::<_, Option<String>>(11)?,
                    r.get::<_, String>(12)?,
                ))
            },
        )
        .optional()
        .map_err(internal)?;
    row.map(
        |(
            id,
            point,
            delivery,
            target,
            version,
            criterion,
            actor,
            action,
            ev,
            reason,
            rev,
            sup,
            at,
        )| {
            Ok(Decision {
                id,
                point_id: point,
                delivery_id: delivery,
                target_id: target,
                version,
                criterion,
                actor_id: actor,
                action,
                evidence_ids: serde_json::from_str(&ev).map_err(internal)?,
                reason,
                revision: rev,
                supersedes_id: sup,
                recorded_at: at,
            })
        },
    )
    .transpose()
}

pub(super) fn decisions_of_point(
    tx: &Transaction,
    point_id: &str,
) -> Result<Vec<Decision>, ApiError> {
    let ids: Vec<String> = {
        let mut stmt = tx
            .prepare("SELECT id FROM dapi_decisions WHERE point_id=?1 ORDER BY rowid")
            .map_err(internal)?;
        let rows = stmt.query_map([point_id], |r| r.get(0)).map_err(internal)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(internal)?
    };
    ids.iter()
        .map(|id| get_decision(tx, id)?.ok_or_else(|| internal("decision lost")))
        .collect()
}

/// One evidence row: the public record plus the internal registry link.
/// The public Evidence never gains a deliveryId field (F11).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct EvidenceRow {
    pub(super) evidence: Evidence,
    pub(super) delivery_id: String,
}

fn evidence_from_row(r: &rusqlite::Row) -> rusqlite::Result<EvidenceRow> {
    Ok(EvidenceRow {
        evidence: Evidence {
            id: r.get(0)?,
            report_id: r.get(1)?,
            target_id: r.get(3)?,
            version: r.get(4)?,
            criterion: r.get(5)?,
            method: r.get(6)?,
            finding: r.get(7)?,
            supersedes_id: r.get(8)?,
            revision: r.get(9)?,
        },
        delivery_id: r.get(2)?,
    })
}

const EVIDENCE_COLS: &str = "id, report_id, delivery_id, target_id, version, criterion, method,
     finding, supersedes_id, revision";

pub(super) fn get_evidence(tx: &Transaction, id: &str) -> Result<Option<EvidenceRow>, ApiError> {
    tx.query_row(
        &format!("SELECT {EVIDENCE_COLS} FROM dapi_evidence WHERE id=?1"),
        [id],
        evidence_from_row,
    )
    .optional()
    .map_err(internal)
}

/// Valid evidence is not superseded by a correction.
pub(super) fn valid_evidence_of_delivery(
    tx: &Transaction,
    delivery_id: &str,
) -> Result<Vec<EvidenceRow>, ApiError> {
    let mut stmt = tx
        .prepare(&format!(
            "SELECT {EVIDENCE_COLS} FROM dapi_evidence
             WHERE delivery_id=?1
               AND id NOT IN (SELECT supersedes_id FROM dapi_evidence
                              WHERE supersedes_id IS NOT NULL)
             ORDER BY id"
        ))
        .map_err(internal)?;
    let rows = stmt
        .query_map([delivery_id], evidence_from_row)
        .map_err(internal)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(internal)?;
    Ok(rows)
}

pub(super) fn evidence_is_superseded(
    tx: &Transaction,
    evidence_id: &str,
) -> Result<bool, ApiError> {
    let count: i64 = tx
        .query_row(
            "SELECT count(*) FROM dapi_evidence WHERE supersedes_id=?1",
            [evidence_id],
            |r| r.get(0),
        )
        .map_err(internal)?;
    Ok(count > 0)
}

/// A delivery stops being the current record once a corrected delivery
/// supersedes it. Derived from the registry, so chains of any depth work
/// without extra schema.
pub(super) fn delivery_is_superseded(
    tx: &Transaction,
    delivery_id: &str,
) -> Result<bool, ApiError> {
    let count: i64 = tx
        .query_row(
            "SELECT count(*) FROM dapi_deliveries WHERE supersedes_id=?1",
            [delivery_id],
            |r| r.get(0),
        )
        .map_err(internal)?;
    Ok(count > 0)
}

/// The current confirmed version of a decision target: an artifact's
/// trusted `currentVersion`, or the delivery's own frozen version when the
/// delivery itself is the target (no artifacts).
pub(super) fn current_version_of(
    tx: &Transaction,
    target_id: &str,
) -> Result<Option<String>, ApiError> {
    if let Some(artifact) = get_artifact(tx, target_id)? {
        return Ok(artifact.current_version);
    }
    if let Some(delivery) = get_delivery(tx, target_id)? {
        return Ok(Some(delivery.version));
    }
    Ok(None)
}
