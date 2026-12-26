use super::errors::{clarify, internal, invalid, source_conflict, unavailable};
use super::rows::{get_artifact, get_artifact_version, get_report};
use super::DeliveryApi;
use handoff::api::delivery::{Artifact, ArtifactVersion, Report};
use handoff::api::ApiError;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

const REPORT_STATES: &[&str] = &["available", "missing", "withdrawn"];

/// Idempotent DDL, executed inside one transaction. Mounted by #74 on the
/// shared Core connection; safe to run on every open.
const DDL: &str = "
CREATE TABLE IF NOT EXISTS dapi_meta (
  key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS dapi_requests (
  request_id TEXT PRIMARY KEY, action TEXT NOT NULL,
  body TEXT NOT NULL, result TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS dapi_artifacts (
  id TEXT PRIMARY KEY, current_version TEXT, revision INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS dapi_artifact_versions (
  id TEXT PRIMARY KEY, artifact_id TEXT NOT NULL, version TEXT NOT NULL,
  material_id TEXT, material_version_id TEXT,
  UNIQUE(artifact_id, version));
CREATE TABLE IF NOT EXISTS dapi_reports (
  id TEXT PRIMARY KEY, source_id TEXT NOT NULL, account_id TEXT NOT NULL,
  external_id TEXT NOT NULL, event_id TEXT NOT NULL,
  observed_at TEXT NOT NULL, recorded_at TEXT NOT NULL, text_ref TEXT,
  state TEXT NOT NULL, revision INTEGER NOT NULL,
  UNIQUE(source_id, account_id, external_id, event_id));
CREATE TABLE IF NOT EXISTS dapi_criterion_methods (
  target_id TEXT NOT NULL, criterion TEXT NOT NULL, method TEXT NOT NULL,
  PRIMARY KEY (target_id, criterion));
CREATE TABLE IF NOT EXISTS dapi_deliveries (
  id TEXT PRIMARY KEY, version TEXT NOT NULL, revision INTEGER NOT NULL,
  artifact_version_ids TEXT NOT NULL, report_ids TEXT NOT NULL,
  recipient_id TEXT NOT NULL, criteria TEXT NOT NULL, task_ids TEXT NOT NULL,
  run_id TEXT, receipt_id TEXT, supersedes_id TEXT, recorded_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS dapi_evidence (
  id TEXT PRIMARY KEY, report_id TEXT NOT NULL, delivery_id TEXT NOT NULL,
  target_id TEXT NOT NULL, version TEXT NOT NULL, criterion TEXT NOT NULL,
  method TEXT NOT NULL, finding TEXT NOT NULL,
  supersedes_id TEXT, revision INTEGER NOT NULL, recorded_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS dapi_points (
  id TEXT PRIMARY KEY, group_id TEXT NOT NULL, delivery_id TEXT NOT NULL,
  target_id TEXT NOT NULL, version TEXT NOT NULL, criterion TEXT NOT NULL,
  required_method TEXT, revision INTEGER NOT NULL, state TEXT NOT NULL,
  decision_id TEXT);
CREATE TABLE IF NOT EXISTS dapi_decisions (
  id TEXT PRIMARY KEY, point_id TEXT NOT NULL, delivery_id TEXT NOT NULL,
  target_id TEXT NOT NULL, version TEXT NOT NULL, criterion TEXT NOT NULL,
  actor_id TEXT NOT NULL, action TEXT NOT NULL, evidence_ids TEXT NOT NULL,
  reason TEXT NOT NULL, revision INTEGER NOT NULL, supersedes_id TEXT,
  recorded_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS dapi_events (
  event_id TEXT PRIMARY KEY, kind TEXT NOT NULL, payload TEXT NOT NULL,
  recorded_at TEXT NOT NULL);
";

impl DeliveryApi {
    /// Idempotent DDL inside one transaction. Safe on every open; #74 runs
    /// it on the shared Core connection when mounting the module.
    pub fn init(db: &mut Connection) -> Result<(), ApiError> {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        tx.execute_batch(DDL).map_err(internal)?;
        tx.commit().map_err(internal)?;
        Ok(())
    }

    // ---- trusted ingest entries (not contract actions) --------------------
    // Artifacts, artifact versions, reports and criterion method constraints
    // arrive from trusted directories (E/H/F); the contract defines no
    // action to register them. These entries dedup by natural identity and
    // isolate same-key different-content as `SourceConflict`.

    /// Register an artifact identity. Re-ingesting the same id is a no-op.
    pub fn ingest_artifact(&self, db: &mut Connection, id: &str) -> Result<Artifact, ApiError> {
        if id.trim().is_empty() {
            return Err(invalid("产物标识不能为空。"));
        }
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        if let Some(artifact) = get_artifact(&tx, id)? {
            tx.commit().map_err(internal)?;
            return Ok(artifact);
        }
        tx.execute("INSERT INTO dapi_artifacts VALUES(?1, NULL, 1)", [id])
            .map_err(internal)?;
        let artifact = get_artifact(&tx, id)?.ok_or_else(|| internal("artifact lost"))?;
        tx.commit().map_err(internal)?;
        Ok(artifact)
    }

    /// Register one immutable artifact version. Each `(artifactId, version)`
    /// maps to exactly one immutable version reference; same key with
    /// different content is `SourceConflict`. `materialId` and
    /// `materialVersionId` must appear as a pair.
    pub fn ingest_artifact_version(
        &self,
        db: &mut Connection,
        id: &str,
        artifact_id: &str,
        version: &str,
        material_id: Option<&str>,
        material_version_id: Option<&str>,
    ) -> Result<ArtifactVersion, ApiError> {
        if id.trim().is_empty() || artifact_id.trim().is_empty() || version.trim().is_empty() {
            return Err(invalid("产物版本标识、产物与版号均不能为空。"));
        }
        if material_id.is_some() != material_version_id.is_some() {
            return Err(clarify("materialId 与 materialVersionId 必须成对出现。"));
        }
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        if get_artifact(&tx, artifact_id)?.is_none() {
            return Err(unavailable(format!("产物 {artifact_id} 未登记。")));
        }
        let existing: Option<(String, Option<String>, Option<String>)> = tx
            .query_row(
                "SELECT id, material_id, material_version_id
                 FROM dapi_artifact_versions WHERE artifact_id=?1 AND version=?2",
                params![artifact_id, version],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(internal)?;
        if let Some((existing_id, m, mv)) = existing {
            if existing_id != id
                || m.as_deref() != material_id
                || mv.as_deref() != material_version_id
            {
                return Err(source_conflict(format!(
                    "({artifact_id}, {version}) 已对应另一不可变版本引用。"
                )));
            }
            let av = get_artifact_version(&tx, &existing_id)?
                .ok_or_else(|| internal("artifact version lost"))?;
            tx.commit().map_err(internal)?;
            return Ok(av);
        }
        if get_artifact_version(&tx, id)?.is_some() {
            return Err(source_conflict(format!("产物版本标识 {id} 已被占用。")));
        }
        tx.execute(
            "INSERT INTO dapi_artifact_versions VALUES(?1,?2,?3,?4,?5)",
            params![id, artifact_id, version, material_id, material_version_id],
        )
        .map_err(internal)?;
        let av = get_artifact_version(&tx, id)?.ok_or_else(|| internal("artifact version lost"))?;
        tx.commit().map_err(internal)?;
        Ok(av)
    }

    /// A trusted source confirms the artifact's current version. Unknown
    /// current version stops every write against the current version; the
    /// confirmed version must be a registered immutable version.
    pub fn confirm_current_version(
        &self,
        db: &mut Connection,
        artifact_id: &str,
        version: &str,
    ) -> Result<Artifact, ApiError> {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        let artifact = get_artifact(&tx, artifact_id)?
            .ok_or_else(|| unavailable(format!("产物 {artifact_id} 未登记。")))?;
        let known: Option<String> = tx
            .query_row(
                "SELECT id FROM dapi_artifact_versions
                 WHERE artifact_id=?1 AND version=?2",
                params![artifact_id, version],
                |r| r.get(0),
            )
            .optional()
            .map_err(internal)?;
        if known.is_none() {
            return Err(clarify(format!(
                "版本 {version} 不是 {artifact_id} 的已登记版本，无法确认为现版。"
            )));
        }
        if artifact.current_version.as_deref() == Some(version) {
            tx.commit().map_err(internal)?;
            return Ok(artifact);
        }
        tx.execute(
            "UPDATE dapi_artifacts SET current_version=?1, revision=revision+1 WHERE id=?2",
            params![version, artifact_id],
        )
        .map_err(internal)?;
        let artifact = get_artifact(&tx, artifact_id)?.ok_or_else(|| internal("artifact lost"))?;
        tx.commit().map_err(internal)?;
        Ok(artifact)
    }

    /// Ingest a report from a trusted directory. Identity is
    /// `(sourceId, accountId, externalId, eventId)`; the full immutable
    /// content (including observedAt and textRef, excluding the local
    /// recordedAt) must match, otherwise `SourceConflict` and the record is
    /// kept isolated. Replays never reactivate an unavailable source.
    pub fn ingest_report(&self, db: &mut Connection, report: &Report) -> Result<Report, ApiError> {
        if report.id.trim().is_empty()
            || report.source_id.trim().is_empty()
            || report.account_id.trim().is_empty()
            || report.external_id.trim().is_empty()
            || report.event_id.trim().is_empty()
        {
            return Err(clarify("报告身份字段不完整，保留待澄清。"));
        }
        if !REPORT_STATES.contains(&report.state.as_str()) {
            return Err(invalid(format!("未知报告状态 {}。", report.state)));
        }
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT id FROM dapi_reports
                 WHERE source_id=?1 AND account_id=?2 AND external_id=?3 AND event_id=?4",
                params![
                    report.source_id,
                    report.account_id,
                    report.external_id,
                    report.event_id
                ],
                |r| r.get(0),
            )
            .optional()
            .map_err(internal)?;
        if let Some(existing_id) = existing {
            let stored = get_report(&tx, &existing_id)?.ok_or_else(|| internal("report lost"))?;
            // Same identity plus same immutable content returns the original
            // reference; local recordedAt and the availability state never
            // take part in the comparison, and a replay never reactivates.
            if stored.observed_at != report.observed_at || stored.text_ref != report.text_ref {
                return Err(source_conflict(format!(
                    "同一来源事件身份出现不同内容（{}）。",
                    report.event_id
                )));
            }
            tx.commit().map_err(internal)?;
            return Ok(stored);
        }
        if get_report(&tx, &report.id)?.is_some() {
            return Err(source_conflict(format!(
                "报告标识 {} 已被占用。",
                report.id
            )));
        }
        tx.execute(
            "INSERT INTO dapi_reports VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,1)",
            params![
                report.id,
                report.source_id,
                report.account_id,
                report.external_id,
                report.event_id,
                report.observed_at,
                report.recorded_at,
                report.text_ref,
                report.state,
            ],
        )
        .map_err(internal)?;
        let stored = get_report(&tx, &report.id)?.ok_or_else(|| internal("report lost"))?;
        tx.commit().map_err(internal)?;
        Ok(stored)
    }

    /// Freeze the verification method a criterion requires for one target.
    /// Read at `RegisterDelivery` time and frozen onto each new decision
    /// point; a contradicting re-registration is `SourceConflict`.
    pub fn register_criterion_method(
        &self,
        db: &mut Connection,
        target_id: &str,
        criterion: &str,
        method: &str,
    ) -> Result<(), ApiError> {
        if target_id.trim().is_empty() || criterion.trim().is_empty() || method.trim().is_empty() {
            return Err(invalid("目标、标准与方法均不能为空。"));
        }
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT method FROM dapi_criterion_methods
                 WHERE target_id=?1 AND criterion=?2",
                params![target_id, criterion],
                |r| r.get(0),
            )
            .optional()
            .map_err(internal)?;
        match existing {
            Some(m) if m == method => {}
            Some(_) => {
                return Err(source_conflict(format!(
                    "标准 {criterion} 在目标 {target_id} 上已限定另一验证方法。"
                )));
            }
            None => {
                tx.execute(
                    "INSERT INTO dapi_criterion_methods VALUES(?1,?2,?3)",
                    params![target_id, criterion, method],
                )
                .map_err(internal)?;
            }
        }
        tx.commit().map_err(internal)?;
        Ok(())
    }
}
