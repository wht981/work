//! Delivery domain core (P2-K, issue #72): artifacts, reports, deliveries,
//! evidence, decision points and decisions behind the public v0.1 actions of
//! `handoff::api::delivery`. Public record/action types are reused from
//! `handoff::api`; every failure is a `handoff::api::ApiError` carrying a
//! canonical wire code. The PascalCase candidate names from
//! design/api/domains/delivery are documented at each constructor and in
//! README.md (mapping reviewed in #63 `errorMapping`).
//!
//! Three different `version` meanings (gap "version-three-meanings") are kept
//! apart throughout: `Delivery.version` freezes one whole delivery manifest,
//! `ArtifactVersion.version` is one artifact's own version string, and a
//! decision point's `version` is the frozen target version it judges (an
//! artifact version, or the delivery version when the delivery has no
//! artifacts). `Run.targetVersion` belongs to the execution domain and is
//! never read here.
//!
//! Storage lives in `dapi_*` tables on the shared Core SQLite connection.
//! `DeliveryApi::init` runs idempotent DDL inside a single transaction; the
//! integrator (#74) mounts this module on the existing connection, so no
//! second database file or handle is opened here.

use handoff::api::delivery::{
    Artifact, ArtifactVersion, Decision, DecisionPoint, Delivery, DeliveryChanged, Evidence,
    EvidenceChanged, LinkEvidence, MarkReportUnavailable, ReadDeliveries, RecordDecision,
    RegisterDelivery, RegroupDecisionPoints, Report,
};
use handoff::api::{code, ApiError};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

// ---------------------------------------------------------------------------
// Errors: canonical codes with the reviewed delivery candidate names.
// ---------------------------------------------------------------------------

fn err(code: &str, reason: impl Into<String>, allowed: &[&str]) -> ApiError {
    ApiError::new(code, reason, None, allowed)
}

fn internal(e: impl std::fmt::Display) -> ApiError {
    err(
        code::TEMPORARILY_UNAVAILABLE,
        format!("核心存储当前不可核实：{e}"),
        &["稍后重读", "保留现场"],
    )
}

/// Candidate `Denied` / `Expired` / `Revoked`.
fn denied(reason: impl Into<String>) -> ApiError {
    err(
        code::NOT_PERMITTED,
        reason,
        &["申请授权", "仅保留可核实读取"],
    )
}
fn expired(reason: impl Into<String>) -> ApiError {
    err(
        code::AUTHORIZATION_EXPIRED,
        reason,
        &["重新核实并另获批准", "不恢复旧批准"],
    )
}
fn withdrawn(reason: impl Into<String>) -> ApiError {
    err(
        code::AUTHORIZATION_WITHDRAWN,
        reason,
        &["停止相关读写", "仅保留可合法显示的事实"],
    )
}
/// Candidate `CorrectionRequired`: a correction lacks its prerequisites.
fn correction_required(reason: impl Into<String>) -> ApiError {
    err(
        code::INVALID,
        reason,
        &["指明被纠正的当前有效决定", "给出非空理由"],
    )
}
/// Candidate `NoSupport`: no positive supporting evidence for the criterion,
/// or the frozen verification method does not match.
fn no_support(reason: impl Into<String>) -> ApiError {
    err(code::INVALID, reason, &["补充匹配的正向依据", "保留输入"])
}
/// Candidate `ExplainDisagreement`: opposite findings exist and the取舍 is
/// not explained.
fn explain_disagreement(reason: impl Into<String>) -> ApiError {
    err(code::INVALID, reason, &["说明对相反依据的取舍", "保留输入"])
}
/// Candidate `Closed`: the action is not allowed in the current state,
/// including repeated returns and any normal action on a terminal point.
fn closed(reason: impl Into<String>) -> ApiError {
    err(code::INVALID, reason, &["只读原结论", "显式纠正并给出理由"])
}
/// Candidate `Clarify`: the version or reference is not unique or not yet
/// confirmed by a trusted source.
fn clarify(reason: impl Into<String>) -> ApiError {
    err(
        code::TARGET_MISMATCH,
        reason,
        &["澄清后重选", "重读当前目标"],
    )
}
/// Candidate `SourceConflict`: same identity, different content.
fn source_conflict(reason: impl Into<String>) -> ApiError {
    err(code::TARGET_MISMATCH, reason, &["核实来源后再登记"])
}
/// Candidate `RevisionConflict`: an expected revision is stale.
fn revision_conflict(reason: impl Into<String>) -> ApiError {
    err(
        code::REVISION_MISMATCH,
        reason,
        &["重读后基于新修订重试", "保留本地输入"],
    )
}
/// Candidate `Stale`: a frozen target or delivery version is no longer
/// current, or a row target/version was forged.
fn stale(reason: impl Into<String>) -> ApiError {
    err(
        code::REVISION_MISMATCH,
        reason,
        &["重读当前版本", "对新版本独立建点"],
    )
}
/// Candidate `WrongEvidence`: the evidence does not match the target,
/// version or criterion it is offered for.
fn wrong_evidence(reason: impl Into<String>) -> ApiError {
    err(
        code::REVISION_MISMATCH,
        reason,
        &["按目标版本和标准选择依据", "老版依据归档到匹配老版记录"],
    )
}
/// Candidate `Unavailable`: a referenced record or source is unknown or no
/// longer available.
fn unavailable(reason: impl Into<String>) -> ApiError {
    err(
        code::TEMPORARILY_UNAVAILABLE,
        reason,
        &["稍后重读", "保留输入"],
    )
}
/// Candidate `RequestConflict`: same request id with different content.
fn request_conflict(reason: impl Into<String>) -> ApiError {
    err(
        code::REQUEST_MISMATCH,
        reason,
        &["沿用原标识与原内容", "换新标识另获批准"],
    )
}
fn invalid(reason: impl Into<String>) -> ApiError {
    err(code::INVALID, reason, &["按契约修正输入", "保留未提交输入"])
}

// ---------------------------------------------------------------------------
// Access, identity, clock and the narrow external evidence port.
// ---------------------------------------------------------------------------

/// One permission grant's lifecycle. External effect counts must stay zero
/// for anything but `Live`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grant {
    Live,
    Expired,
    Revoked,
}

impl Grant {
    fn require(self, what: &str) -> Result<(), ApiError> {
        match self {
            Grant::Live => Ok(()),
            Grant::Expired => Err(expired(format!("{what}授权已过期。"))),
            Grant::Revoked => Err(withdrawn(format!("{what}授权已被撤回。"))),
        }
    }
}

/// The permissions and identity one call carries. Read, write and external
/// source reading are separate grants; only the local owner may record
/// decisions — Director, models, report authors and the UI can never sign.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Access {
    pub read: Grant,
    pub write: Grant,
    pub external_read: Grant,
    pub actor_id: String,
}

impl Access {
    pub fn owner(actor_id: &str) -> Self {
        Self {
            read: Grant::Live,
            write: Grant::Live,
            external_read: Grant::Live,
            actor_id: actor_id.to_string(),
        }
    }
}

/// Absolute timestamps with timezone; injected so tests stay deterministic.
pub trait Clock {
    fn now(&self) -> String;
}

/// UTC clock backed by `std::time` (no extra crates).
pub struct SystemClock;

impl SystemClock {
    fn iso_utc(secs: u64) -> String {
        let days = (secs / 86_400) as i64;
        let rem = secs % 86_400;
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let mut y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        if m <= 2 {
            y += 1;
        }
        format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
            rem / 3600,
            (rem / 60) % 60,
            rem % 60
        )
    }
}

impl Clock for SystemClock {
    fn now(&self) -> String {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self::iso_utc(secs)
    }
}

/// The claim one evidence record asserts, verified against the trusted
/// source before linking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvidenceClaim {
    pub target_id: String,
    pub version: String,
    pub criterion: String,
    pub method: String,
    pub finding: String,
}

/// Narrow read port to the trusted evidence source (H). The core calls it at
/// most once per `LinkEvidence`, only while the external-read grant is live;
/// a missing, expired or revoked grant means zero external reads.
pub trait EvidenceSource {
    /// Confirm the claim against the report's original text and source.
    /// `Ok(false)` means the source contradicts the claim.
    fn verify(&self, report: &Report, claim: &EvidenceClaim) -> Result<bool, ApiError>;
}

/// A source that confirms nothing: every claim reads as unverifiable.
pub struct NoSource;

impl EvidenceSource for NoSource {
    fn verify(&self, _report: &Report, _claim: &EvidenceClaim) -> Result<bool, ApiError> {
        Ok(false)
    }
}

// ---------------------------------------------------------------------------
// Events.
// ---------------------------------------------------------------------------

/// Local change events for J (#73). Revisions follow the domain rule:
/// `DeliveryChanged`/`EvidenceChanged` carry the delivery revision,
/// `DecisionPointChanged`/`DecisionRecorded` carry the point revision, and
/// `DecisionRecorded.version` is the point's frozen target version while
/// `DeliveryChanged.version` is the whole delivery version.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum DeliveryEvent {
    DeliveryChanged(DeliveryChanged),
    EvidenceChanged(EvidenceChanged),
    DecisionPointChanged(handoff::api::delivery::DecisionPointChanged),
    DecisionRecorded(handoff::api::delivery::DecisionRecorded),
}

// ---------------------------------------------------------------------------
// Action outcomes (persisted for request-id replay).
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegisterDeliveryOutcome {
    pub delivery: Delivery,
    pub points: Vec<DecisionPoint>,
    pub events: Vec<DeliveryEvent>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LinkEvidenceOutcome {
    pub evidence: Evidence,
    pub affected_points: Vec<String>,
    pub events: Vec<DeliveryEvent>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MarkReportOutcome {
    pub report: Report,
    pub affected_deliveries: Vec<String>,
    pub events: Vec<DeliveryEvent>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegroupOutcome {
    pub points: Vec<DecisionPoint>,
    pub events: Vec<DeliveryEvent>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecordDecisionOutcome {
    pub decisions: Vec<Decision>,
    pub points: Vec<DecisionPoint>,
    pub events: Vec<DeliveryEvent>,
}

// ---------------------------------------------------------------------------
// Read views.
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PointView {
    pub point: DecisionPoint,
    pub current_decision: Option<Decision>,
    /// Normal actions the caller may propose now; empty for stale targets,
    /// superseded deliveries, terminal points and callers without owner
    /// write rights.
    pub allowed: Vec<String>,
    /// Distinct findings of valid available evidence for this point's
    /// target, version and criterion; `["unknown"]` when nothing verifiable.
    pub findings: Vec<String>,
    /// The point's frozen version is no longer the target's current version.
    pub historical: bool,
    /// The point's delivery was superseded by a corrected delivery; its
    /// judgments stay readable as history but it has no current actions
    /// (delivery README:70).
    pub superseded: bool,
    /// A source needed to read this point is missing or withdrawn.
    pub missing: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeliveryView {
    pub delivery: Delivery,
    pub points: Vec<PointView>,
    /// Valid (not superseded) evidence linked to this delivery. The
    /// Evidence↔Delivery association lives in this registry view and the
    /// `LinkEvidence` journal, never in a field on Evidence itself (F11).
    pub evidence: Vec<Evidence>,
    pub history: Option<Vec<Decision>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeliverySnapshot {
    pub deliveries: Vec<DeliveryView>,
    pub next_after: Option<String>,
}

// ---------------------------------------------------------------------------
// Decision point state machine (delivery README state table).
// ---------------------------------------------------------------------------

const STATE_PENDING: &str = "pending";
const STATE_DEFERRED: &str = "deferred";
const STATE_ADOPTED: &str = "adopted";
const STATE_RETURNED: &str = "returned";
const STATE_ACCEPTED: &str = "accepted";

const FLOW: &[(&str, &[(&str, &str)])] = &[
    (
        STATE_PENDING,
        &[
            ("defer", STATE_DEFERRED),
            ("return", STATE_RETURNED),
            ("adopt", STATE_ADOPTED),
            ("accept", STATE_ACCEPTED),
        ],
    ),
    (
        STATE_DEFERRED,
        &[("resume", STATE_PENDING), ("return", STATE_RETURNED)],
    ),
    (
        STATE_ADOPTED,
        &[("accept", STATE_ACCEPTED), ("return", STATE_RETURNED)],
    ),
];

const ACTIONS: &[&str] = &["defer", "return", "adopt", "accept", "resume"];

fn flow_next(state: &str, action: &str) -> Option<&'static str> {
    FLOW.iter()
        .find(|(s, _)| *s == state)?
        .1
        .iter()
        .find(|(a, _)| *a == action)
        .map(|(_, n)| *n)
}

fn allowed_actions(state: &str) -> Vec<String> {
    FLOW.iter()
        .find(|(s, _)| *s == state)
        .map(|(_, edges)| edges.iter().map(|(a, _)| a.to_string()).collect())
        .unwrap_or_default()
}

const FINDINGS: &[&str] = &["pass", "fail", "unknown"];
const REPORT_STATES: &[&str] = &["available", "missing", "withdrawn"];

// ---------------------------------------------------------------------------
// Storage.
// ---------------------------------------------------------------------------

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

pub(crate) struct EvidenceDeliveryRow {
    pub revision: i64,
    pub version: String,
    pub task_ids: Vec<String>,
    pub criteria: String,
    pub superseded: bool,
}

pub(crate) struct EvidenceDecisionRow {
    pub point_id: String,
    pub point_revision: i64,
    pub decision_id: String,
    pub decision_revision: i64,
    pub criterion: String,
    pub delivery_id: String,
    pub version: String,
    pub action: String,
    pub point_state: String,
    pub superseded_decision: bool,
    pub is_current: bool,
}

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

/// The delivery domain core. Stateless; all facts live in the shared Core
/// SQLite connection passed to each call. `owner_id` is the local owner —
/// the only actor allowed to record decisions.
pub struct DeliveryApi {
    pub owner_id: String,
}

fn next_id(tx: &Transaction, prefix: &str) -> Result<String, ApiError> {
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

fn freeze_body<T: Serialize>(action: &str, actor: &str, input: &T) -> Result<String, ApiError> {
    serde_json::to_string(&serde_json::json!({
        "action": action,
        "actor": actor,
        "input": input,
    }))
    .map_err(internal)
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

fn dedup_store(
    tx: &Transaction,
    request_id: &str,
    action: &str,
    body: &str,
    result: &str,
) -> Result<(), ApiError> {
    tx.execute(
        "INSERT INTO dapi_requests VALUES(?1,?2,?3,?4)",
        params![request_id, action, body, result],
    )
    .map_err(internal)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Row loading.
// ---------------------------------------------------------------------------

fn get_artifact(tx: &Transaction, id: &str) -> Result<Option<Artifact>, ApiError> {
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

fn get_artifact_version(tx: &Transaction, id: &str) -> Result<Option<ArtifactVersion>, ApiError> {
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

fn get_report(tx: &Transaction, id: &str) -> Result<Option<Report>, ApiError> {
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

fn get_delivery(tx: &Transaction, id: &str) -> Result<Option<Delivery>, ApiError> {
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
struct PointRow {
    point: DecisionPoint,
    required_method: Option<String>,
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

const POINT_COLS: &str =
    "id, group_id, delivery_id, target_id, version, criterion, required_method,
     revision, state, decision_id";

fn get_point(tx: &Transaction, id: &str) -> Result<Option<PointRow>, ApiError> {
    tx.query_row(
        &format!("SELECT {POINT_COLS} FROM dapi_points WHERE id=?1"),
        [id],
        point_from_row,
    )
    .optional()
    .map_err(internal)
}

fn points_of_delivery(tx: &Transaction, delivery_id: &str) -> Result<Vec<PointRow>, ApiError> {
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

fn get_decision(tx: &Transaction, id: &str) -> Result<Option<Decision>, ApiError> {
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

fn decisions_of_point(tx: &Transaction, point_id: &str) -> Result<Vec<Decision>, ApiError> {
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
struct EvidenceRow {
    evidence: Evidence,
    delivery_id: String,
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

fn get_evidence(tx: &Transaction, id: &str) -> Result<Option<EvidenceRow>, ApiError> {
    tx.query_row(
        &format!("SELECT {EVIDENCE_COLS} FROM dapi_evidence WHERE id=?1"),
        [id],
        evidence_from_row,
    )
    .optional()
    .map_err(internal)
}

/// Valid evidence is not superseded by a correction.
fn valid_evidence_of_delivery(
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

/// Find an already stored evidence row with the same immutable content
/// (delivery, report, target, version, criterion, method, finding and
/// supersedes link). A new request id must not create a second row for the
/// same source claim (README:53, README:88).
fn duplicate_evidence(
    tx: &Transaction,
    input: &LinkEvidence,
) -> Result<Option<EvidenceRow>, ApiError> {
    let existing: Option<String> = tx
        .query_row(
            "SELECT id FROM dapi_evidence
             WHERE delivery_id=?1 AND report_id=?2 AND target_id=?3
               AND version=?4 AND criterion=?5 AND method=?6 AND finding=?7
               AND supersedes_id IS ?8
             ORDER BY rowid LIMIT 1",
            params![
                input.delivery_id,
                input.report_id,
                input.target_id,
                input.version,
                input.criterion,
                input.method,
                input.finding,
                input.supersedes_id.as_deref(),
            ],
            |r| r.get(0),
        )
        .optional()
        .map_err(internal)?;
    match existing {
        Some(id) => get_evidence(tx, &id),
        None => Ok(None),
    }
}

fn evidence_is_superseded(tx: &Transaction, evidence_id: &str) -> Result<bool, ApiError> {
    let count: i64 = tx
        .query_row(
            "SELECT count(*) FROM dapi_evidence WHERE supersedes_id=?1",
            [evidence_id],
            |r| r.get(0),
        )
        .map_err(internal)?;
    Ok(count > 0)
}

/// Allocate an event id, stamp it onto the event, persist the event and
/// return the stamped copy for the action outcome.
fn emit(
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

/// A delivery stops being the current record once a corrected delivery
/// supersedes it. Derived from the registry, so chains of any depth work
/// without extra schema.
fn delivery_is_superseded(tx: &Transaction, delivery_id: &str) -> Result<bool, ApiError> {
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
fn current_version_of(tx: &Transaction, target_id: &str) -> Result<Option<String>, ApiError> {
    if let Some(artifact) = get_artifact(tx, target_id)? {
        return Ok(artifact.current_version);
    }
    if let Some(delivery) = get_delivery(tx, target_id)? {
        return Ok(Some(delivery.version));
    }
    Ok(None)
}

fn dedup_ids(ids: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        if !out.contains(id) {
            out.push(id.clone());
        }
    }
    out
}

/// Deterministic manifest version for zero or multi-artifact deliveries
/// (single-artifact deliveries adopt the artifact version instead).
fn manifest_version(delivery_parts: &[String]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in delivery_parts {
        for b in part.as_bytes() {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("m:{hash:016x}")
}

fn fnv64_hex(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Canonical fingerprint of every filter that shapes `ReadDeliveries`. The
/// cursor binds this so a later page cannot silently switch filters (README:78).
fn filter_fingerprint(input: &ReadDeliveries) -> String {
    let delivery_ids = match &input.delivery_ids {
        None => serde_json::Value::Null,
        Some(ids) => {
            let mut normalized = dedup_ids(ids);
            normalized.sort();
            serde_json::Value::from(normalized)
        }
    };
    let canonical = serde_json::json!({
        "deliveryIds": delivery_ids,
        "taskId": input.task_id,
        "includeHistory": input.include_history,
    });
    fnv64_hex(canonical.to_string().as_bytes())
}

const CURSOR_VERSION: &str = "dc1";

fn cursor_mac(snapshot: &str, filter: &str, last_id: &str) -> String {
    fnv64_hex(format!("{CURSOR_VERSION}|{snapshot}|{filter}|{last_id}").as_bytes())
}

fn encode_cursor(snapshot: &str, filter: &str, last_id: &str) -> String {
    let last_hex: String = last_id.bytes().map(|b| format!("{b:02x}")).collect();
    format!(
        "{CURSOR_VERSION}.{filter}.{snapshot}.{last_hex}.{}",
        cursor_mac(snapshot, filter, last_id)
    )
}

fn decode_hex(s: &str) -> Option<String> {
    if s.is_empty() || s.len() % 2 != 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        bytes.push(u8::from_str_radix(&s[i..i + 2], 16).ok()?);
    }
    String::from_utf8(bytes).ok()
}

/// Parse an opaque pagination cursor and enforce its filter and snapshot
/// binding. Malformed, tampered, re-filtered or expired cursors are rejected
/// (`invalid`) without exposing any rows; the caller re-reads from the start.
fn decode_cursor(token: &str, filter: &str, snapshot: &str) -> Result<String, ApiError> {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 5 || parts[0] != CURSOR_VERSION {
        return Err(invalid("分页游标无法解析，请从头重读。"));
    }
    let last_id = decode_hex(parts[3]).ok_or_else(|| invalid("分页游标无法解析，请从头重读。"))?;
    if cursor_mac(parts[2], parts[1], &last_id) != parts[4] {
        return Err(invalid("分页游标校验失败，请从头重读。"));
    }
    if parts[1] != filter {
        return Err(invalid("分页筛选条件与游标不一致，请从头重取。"));
    }
    if parts[2] != snapshot {
        return Err(invalid("分页快照已失效，请从头重读。"));
    }
    Ok(last_id)
}

/// Fingerprint of the whole delivery read snapshot in one read transaction.
/// Any relevant write (delivery/point/evidence/report/artifact change) moves
/// it, which invalidates outstanding cursors per README:78 "快照失效从头重取".
fn read_snapshot_hash(tx: &Transaction) -> Result<String, ApiError> {
    let mut state = String::new();
    {
        let mut stmt = tx
            .prepare("SELECT id, current_version, revision FROM dapi_artifacts ORDER BY id")
            .map_err(internal)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(format!(
                    "a|{}|{:?}|{}",
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, i64>(2)?
                ))
            })
            .map_err(internal)?;
        for row in rows {
            state.push_str(&row.map_err(internal)?);
            state.push('\n');
        }
    }
    {
        let mut stmt = tx
            .prepare("SELECT id, state, revision FROM dapi_reports ORDER BY id")
            .map_err(internal)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(format!(
                    "r|{}|{}|{}",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?
                ))
            })
            .map_err(internal)?;
        for row in rows {
            state.push_str(&row.map_err(internal)?);
            state.push('\n');
        }
    }
    {
        let mut stmt = tx
            .prepare("SELECT id, version, revision, supersedes_id FROM dapi_deliveries ORDER BY id")
            .map_err(internal)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(format!(
                    "d|{}|{}|{}|{:?}",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<String>>(3)?
                ))
            })
            .map_err(internal)?;
        for row in rows {
            state.push_str(&row.map_err(internal)?);
            state.push('\n');
        }
    }
    {
        let mut stmt = tx
            .prepare(&format!("SELECT {POINT_COLS} FROM dapi_points ORDER BY id"))
            .map_err(internal)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(format!(
                    "p|{}|{}|{}|{}|{}|{}|{:?}|{}|{}|{:?}",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, Option<String>>(9)?
                ))
            })
            .map_err(internal)?;
        for row in rows {
            state.push_str(&row.map_err(internal)?);
            state.push('\n');
        }
    }
    {
        let mut stmt = tx
            .prepare(
                "SELECT id, point_id, delivery_id, action, evidence_ids, reason,
                        revision, supersedes_id
                 FROM dapi_decisions ORDER BY id",
            )
            .map_err(internal)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(format!(
                    "j|{}|{}|{}|{}|{}|{}|{}|{:?}",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, Option<String>>(7)?
                ))
            })
            .map_err(internal)?;
        for row in rows {
            state.push_str(&row.map_err(internal)?);
            state.push('\n');
        }
    }
    {
        let mut stmt = tx
            .prepare(
                "SELECT id, delivery_id, report_id, target_id, version, criterion,
                        method, finding, supersedes_id
                 FROM dapi_evidence ORDER BY id",
            )
            .map_err(internal)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(format!(
                    "e|{}|{}|{}|{}|{}|{}|{}|{}|{:?}",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, Option<String>>(8)?
                ))
            })
            .map_err(internal)?;
        for row in rows {
            state.push_str(&row.map_err(internal)?);
            state.push('\n');
        }
    }
    Ok(fnv64_hex(state.as_bytes()))
}

// ---------------------------------------------------------------------------
// The API.
// ---------------------------------------------------------------------------

impl DeliveryApi {
    pub fn new(owner_id: &str) -> Self {
        Self {
            owner_id: owner_id.to_string(),
        }
    }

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

    fn criterion_method(
        tx: &Transaction,
        target_id: &str,
        criterion: &str,
    ) -> Result<Option<String>, ApiError> {
        tx.query_row(
            "SELECT method FROM dapi_criterion_methods
             WHERE target_id=?1 AND criterion=?2",
            params![target_id, criterion],
            |r| r.get(0),
        )
        .optional()
        .map_err(internal)
    }

    // ---- ReadDeliveries ----------------------------------------------------

    pub fn read_deliveries(
        &self,
        db: &Connection,
        access: &Access,
        input: &ReadDeliveries,
    ) -> Result<DeliverySnapshot, ApiError> {
        access.read.require("读取")?;
        if !(1..=100).contains(&input.limit) {
            return Err(invalid("limit 必须在 1–100 之间。"));
        }
        let tx = db.unchecked_transaction().map_err(internal)?;
        let snapshot = read_snapshot_hash(&tx)?;
        let filter = filter_fingerprint(input);
        let after_id = match &input.after {
            Some(token) => Some(decode_cursor(token, &filter, &snapshot)?),
            None => None,
        };
        let mut ids: Vec<String> = {
            let mut stmt = tx
                .prepare("SELECT id FROM dapi_deliveries ORDER BY recorded_at DESC, rowid DESC")
                .map_err(internal)?;
            let rows = stmt.query_map([], |r| r.get(0)).map_err(internal)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(internal)?
        };
        if let Some(wanted) = &input.delivery_ids {
            ids.retain(|id| wanted.contains(id));
        }
        if let Some(task_id) = &input.task_id {
            let mut keep = Vec::new();
            for id in &ids {
                let delivery = get_delivery(&tx, id)?.ok_or_else(|| internal("delivery lost"))?;
                if delivery.task_ids.contains(task_id) {
                    keep.push(id.clone());
                }
            }
            ids = keep;
        }
        if let Some(after) = &after_id {
            match ids.iter().position(|id| id == after) {
                Some(pos) => ids = ids.split_off(pos + 1),
                // An expired or foreign cursor never guesses a position.
                None => return Err(invalid("分页游标已失效，请从头重读。")),
            }
        }
        let total = ids.len();
        ids.truncate(input.limit as usize);
        let next_after = if total > ids.len() {
            ids.last()
                .map(|last| encode_cursor(&snapshot, &filter, last))
        } else {
            None
        };
        let can_decide = access.write == Grant::Live && access.actor_id == self.owner_id;
        let mut deliveries = Vec::new();
        for id in &ids {
            let delivery = get_delivery(&tx, id)?.ok_or_else(|| internal("delivery lost"))?;
            let delivery_superseded = delivery_is_superseded(&tx, id)?;
            let mut reports_missing = false;
            for report_id in &delivery.report_ids {
                match get_report(&tx, report_id)? {
                    Some(report) if report.state == "available" => {}
                    _ => reports_missing = true,
                }
            }
            let evidence = valid_evidence_of_delivery(&tx, id)?;
            let mut views = Vec::new();
            for row in points_of_delivery(&tx, id)? {
                let point = row.point.clone();
                let current_decision = match &point.decision_id {
                    Some(decision_id) => get_decision(&tx, decision_id)?,
                    None => None,
                };
                let current = current_version_of(&tx, &point.target_id)?;
                let historical = current.as_deref() != Some(point.version.as_str());
                let allowed = if can_decide && !historical && !delivery_superseded {
                    allowed_actions(&point.state)
                } else {
                    Vec::new()
                };
                let mut findings: Vec<String> = Vec::new();
                let mut basis_missing = reports_missing;
                for ev in &evidence {
                    if ev.evidence.target_id == point.target_id
                        && ev.evidence.version == point.version
                        && ev.evidence.criterion == point.criterion
                    {
                        match get_report(&tx, &ev.evidence.report_id)? {
                            Some(report) if report.state == "available" => {
                                if !findings.contains(&ev.evidence.finding) {
                                    findings.push(ev.evidence.finding.clone());
                                }
                            }
                            _ => basis_missing = true,
                        }
                    }
                }
                findings.sort();
                if findings.is_empty() {
                    findings.push("unknown".to_string());
                }
                views.push(PointView {
                    point,
                    current_decision,
                    allowed,
                    findings,
                    historical,
                    superseded: delivery_superseded,
                    missing: basis_missing,
                });
            }
            let history = if input.include_history {
                let mut all = Vec::new();
                for row in points_of_delivery(&tx, id)? {
                    all.extend(decisions_of_point(&tx, &row.point.id)?);
                }
                Some(all)
            } else {
                None
            };
            deliveries.push(DeliveryView {
                delivery,
                points: views,
                evidence: evidence.into_iter().map(|e| e.evidence).collect(),
                history,
            });
        }
        tx.commit().map_err(internal)?;
        Ok(DeliverySnapshot {
            deliveries,
            next_after,
        })
    }

    // ---- RegisterDelivery --------------------------------------------------

    pub fn register_delivery(
        &self,
        db: &mut Connection,
        access: &Access,
        clock: &dyn Clock,
        input: &RegisterDelivery,
    ) -> Result<RegisterDeliveryOutcome, ApiError> {
        access.write.require("登记")?;
        let body = freeze_body("RegisterDelivery", &access.actor_id, input)?;
        if input.report_ids.is_empty() {
            return Err(invalid("交付至少需要一份已核实报告。"));
        }
        if input.recipient_id.trim().is_empty() || input.criteria.trim().is_empty() {
            return Err(invalid("收件人与交还条件均不能为空。"));
        }
        if input.supersedes_id.is_some() && input.expected_revision.is_none() {
            return Err(invalid("替代交付必须同时给出旧交付的预期修订。"));
        }
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        if let Some(result) = dedup_lookup(&tx, &input.request_id, &body)? {
            let outcome: RegisterDeliveryOutcome =
                serde_json::from_str(&result).map_err(internal)?;
            tx.commit().map_err(internal)?;
            return Ok(outcome);
        }
        let outcome = self.register_delivery_inner(&tx, clock, input)?;
        dedup_store(
            &tx,
            &input.request_id,
            "RegisterDelivery",
            &body,
            &serde_json::to_string(&outcome).map_err(internal)?,
        )?;
        tx.commit().map_err(internal)?;
        Ok(outcome)
    }

    fn register_delivery_inner(
        &self,
        tx: &Transaction,
        clock: &dyn Clock,
        input: &RegisterDelivery,
    ) -> Result<RegisterDeliveryOutcome, ApiError> {
        let report_ids = dedup_ids(&input.report_ids);
        for report_id in &report_ids {
            match get_report(tx, report_id)? {
                Some(report) if report.state == "available" => {}
                Some(_) => {
                    return Err(unavailable(format!("报告 {report_id} 的来源不可见。")));
                }
                None => return Err(unavailable(format!("报告 {report_id} 未收录。"))),
            }
        }
        let av_ids = dedup_ids(&input.artifact_version_ids);
        let mut targets: Vec<(String, String)> = Vec::new();
        for av_id in &av_ids {
            let av = get_artifact_version(tx, av_id)?
                .ok_or_else(|| unavailable(format!("产物版本 {av_id} 未登记。")))?;
            let artifact =
                get_artifact(tx, &av.artifact_id)?.ok_or_else(|| internal("artifact lost"))?;
            if artifact.current_version.is_none() {
                return Err(clarify(format!(
                    "产物 {} 的现版未经受信来源确认，停止针对现版的写入。",
                    av.artifact_id
                )));
            }
            targets.push((av.artifact_id.clone(), av.version.clone()));
        }
        if let Some(old_id) = &input.supersedes_id {
            let old = get_delivery(tx, old_id)?
                .ok_or_else(|| unavailable(format!("被替代交付 {old_id} 不存在。")))?;
            if Some(old.revision) != input.expected_revision {
                return Err(revision_conflict(format!(
                    "被替代交付 {old_id} 的修订已为 {}。",
                    old.revision
                )));
            }
        }
        // Delivery.version: the single artifact's own version, else a frozen
        // manifest version computed from the whole hand-picked content.
        let version = if targets.len() == 1 {
            targets[0].1.clone()
        } else {
            let mut parts: Vec<String> = Vec::new();
            parts.extend(av_ids.iter().cloned());
            parts.extend(report_ids.iter().cloned());
            parts.push(input.recipient_id.clone());
            parts.push(input.criteria.clone());
            manifest_version(&parts)
        };
        let delivery_id = next_id(tx, "del")?;
        let at = clock.now();
        tx.execute(
            "INSERT INTO dapi_deliveries VALUES(?1,?2,1,?3,?4,?5,?6,?7,NULL,NULL,?8,?9)",
            params![
                delivery_id,
                version,
                serde_json::to_string(&av_ids).map_err(internal)?,
                serde_json::to_string(&report_ids).map_err(internal)?,
                input.recipient_id,
                input.criteria,
                serde_json::to_string(&dedup_ids(&input.task_ids)).map_err(internal)?,
                input.supersedes_id,
                at,
            ],
        )
        .map_err(internal)?;
        // One decision point per target version; without artifacts the
        // delivery itself is the target. One registration never duplicates
        // points, and same-registration points share one group.
        let group_id = next_id(tx, "grp")?;
        let targets = if targets.is_empty() {
            vec![(delivery_id.clone(), version.clone())]
        } else {
            targets
        };
        let mut points = Vec::new();
        let mut events = Vec::new();
        for (target_id, target_version) in &targets {
            let point_id = next_id(tx, "point")?;
            let required = Self::criterion_method(tx, target_id, &input.criteria)?;
            tx.execute(
                "INSERT INTO dapi_points VALUES(?1,?2,?3,?4,?5,?6,?7,1,'pending',NULL)",
                params![
                    point_id,
                    group_id,
                    delivery_id,
                    target_id,
                    target_version,
                    input.criteria,
                    required,
                ],
            )
            .map_err(internal)?;
            let point = get_point(tx, &point_id)?.ok_or_else(|| internal("point lost"))?;
            points.push(point.point);
        }
        events.push(emit(
            tx,
            clock,
            &DeliveryEvent::DeliveryChanged(DeliveryChanged {
                event_id: String::new(),
                delivery_id: delivery_id.clone(),
                version: version.clone(),
                revision: 1,
                recorded_at: at.clone(),
            }),
        )?);
        for point in &points {
            events.push(emit(
                tx,
                clock,
                &DeliveryEvent::DecisionPointChanged(
                    handoff::api::delivery::DecisionPointChanged {
                        event_id: String::new(),
                        point_id: point.id.clone(),
                        delivery_id: delivery_id.clone(),
                        revision: 1,
                        recorded_at: at.clone(),
                    },
                ),
            )?);
        }
        let delivery = get_delivery(tx, &delivery_id)?.ok_or_else(|| internal("delivery lost"))?;
        Ok(RegisterDeliveryOutcome {
            delivery,
            points,
            events,
        })
    }

    // ---- LinkEvidence --------------------------------------------------------

    pub fn link_evidence(
        &self,
        db: &mut Connection,
        access: &Access,
        clock: &dyn Clock,
        source: &dyn EvidenceSource,
        input: &LinkEvidence,
    ) -> Result<LinkEvidenceOutcome, ApiError> {
        access.write.require("关联")?;
        let body = freeze_body("LinkEvidence", &access.actor_id, input)?;
        if !FINDINGS.contains(&input.finding.as_str()) {
            return Err(invalid(format!("未知结论 {}。", input.finding)));
        }
        if input.criterion.trim().is_empty() || input.method.trim().is_empty() {
            return Err(invalid("标准与验证方法均不能为空。"));
        }
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        if let Some(result) = dedup_lookup(&tx, &input.request_id, &body)? {
            let outcome: LinkEvidenceOutcome = serde_json::from_str(&result).map_err(internal)?;
            tx.commit().map_err(internal)?;
            return Ok(outcome);
        }
        let delivery = get_delivery(&tx, &input.delivery_id)?
            .ok_or_else(|| unavailable(format!("交付 {} 不存在。", input.delivery_id)))?;
        if delivery.revision != input.expected_revision {
            return Err(revision_conflict(format!(
                "交付 {} 的修订已为 {}。",
                input.delivery_id, delivery.revision
            )));
        }
        if delivery_is_superseded(&tx, &input.delivery_id)? {
            return Err(closed("交付已被替代，停止新增或纠正依据。"));
        }
        let report = get_report(&tx, &input.report_id)?
            .ok_or_else(|| unavailable(format!("报告 {} 未收录。", input.report_id)))?;
        if report.state != "available" {
            return Err(unavailable(format!(
                "报告 {} 的来源不可见。",
                input.report_id
            )));
        }
        // The evidence must bind to this delivery's own target, frozen
        // version and criterion; a late old-version report archives only
        // onto the matching old record (candidate `WrongEvidence`).
        let matches: i64 = tx
            .query_row(
                "SELECT count(*) FROM dapi_points
                 WHERE delivery_id=?1 AND target_id=?2 AND version=?3 AND criterion=?4",
                params![
                    input.delivery_id,
                    input.target_id,
                    input.version,
                    input.criterion
                ],
                |r| r.get(0),
            )
            .map_err(internal)?;
        if matches == 0 {
            return Err(wrong_evidence(format!(
                "交付 {} 没有 ({}, {}, {}) 对应的记录，依据不能归到该交付。",
                input.delivery_id, input.target_id, input.version, input.criterion
            )));
        }
        // Corrections replace an association, never the original report, and
        // always need a non-blank reason.
        if let Some(old_id) = &input.supersedes_id {
            let reason = input.reason.as_deref().unwrap_or_default();
            if reason.trim().is_empty() {
                return Err(correction_required("纠正依据必须给出非空理由。"));
            }
            let old = get_evidence(&tx, old_id)?
                .ok_or_else(|| correction_required(format!("被纠正依据 {old_id} 不存在。")))?;
            if old.delivery_id != input.delivery_id {
                return Err(correction_required("被纠正依据不属于该交付。"));
            }
            let superseded: Option<String> = tx
                .query_row(
                    "SELECT id FROM dapi_evidence WHERE supersedes_id=?1",
                    [old_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(internal)?;
            if superseded.is_some() {
                return Err(correction_required(format!(
                    "依据 {old_id} 已被更新的记录取代，不是当前有效依据。"
                )));
            }
        }
        // External source verification: at most one read, only while the
        // external-read grant is live. Denied or lapsed grants read zero.
        access.external_read.require("外部证据读取")?;
        // A new request id resubmitting the exact same immutable source
        // evidence is an idempotent association: return the existing row
        // without a second insert, revision bump, event or external read.
        // The same content previously replaced by a correction cannot be
        // resurrected under a new request id.
        if let Some(existing) = duplicate_evidence(&tx, input)? {
            if evidence_is_superseded(&tx, &existing.evidence.id)? {
                return Err(wrong_evidence(format!(
                    "依据 {} 已被纠正记录取代，不能以同一内容重新关联。",
                    existing.evidence.id
                )));
            }
            let outcome = LinkEvidenceOutcome {
                evidence: existing.evidence,
                affected_points: Vec::new(),
                events: Vec::new(),
            };
            dedup_store(
                &tx,
                &input.request_id,
                "LinkEvidence",
                &body,
                &serde_json::to_string(&outcome).map_err(internal)?,
            )?;
            tx.commit().map_err(internal)?;
            return Ok(outcome);
        }
        let claim = EvidenceClaim {
            target_id: input.target_id.clone(),
            version: input.version.clone(),
            criterion: input.criterion.clone(),
            method: input.method.clone(),
            finding: input.finding.clone(),
        };
        if !source.verify(&report, &claim)? {
            return Err(source_conflict(
                "受信来源的原文与该依据断言不一致，已隔离待核实。",
            ));
        }
        let evidence_id = next_id(&tx, "ev")?;
        let at = clock.now();
        tx.execute(
            "INSERT INTO dapi_evidence VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,1,?10)",
            params![
                evidence_id,
                input.report_id,
                input.delivery_id,
                input.target_id,
                input.version,
                input.criterion,
                input.method,
                input.finding,
                input.supersedes_id,
                at,
            ],
        )
        .map_err(internal)?;
        // Evidence changes advance the delivery revision and the revisions
        // of the matching points, so stale windows cannot decide on unseen
        // evidence.
        tx.execute(
            "UPDATE dapi_deliveries SET revision=revision+1 WHERE id=?1",
            [&input.delivery_id],
        )
        .map_err(internal)?;
        let affected: Vec<String> = {
            let mut stmt = tx
                .prepare(
                    "UPDATE dapi_points SET revision=revision+1
                     WHERE delivery_id=?1 AND target_id=?2 AND version=?3 AND criterion=?4
                     RETURNING id",
                )
                .map_err(internal)?;
            let rows = stmt
                .query_map(
                    params![
                        input.delivery_id,
                        input.target_id,
                        input.version,
                        input.criterion
                    ],
                    |r| r.get(0),
                )
                .map_err(internal)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(internal)?
        };
        let new_revision = delivery.revision + 1;
        let mut events = Vec::new();
        events.push(emit(
            &tx,
            clock,
            &DeliveryEvent::EvidenceChanged(EvidenceChanged {
                event_id: String::new(),
                delivery_id: input.delivery_id.clone(),
                report_id: input.report_id.clone(),
                evidence_id: Some(evidence_id.clone()),
                revision: new_revision,
                recorded_at: at.clone(),
            }),
        )?);
        for point_id in &affected {
            let point = get_point(&tx, point_id)?.ok_or_else(|| internal("point lost"))?;
            events.push(emit(
                &tx,
                clock,
                &DeliveryEvent::DecisionPointChanged(
                    handoff::api::delivery::DecisionPointChanged {
                        event_id: String::new(),
                        point_id: point_id.clone(),
                        delivery_id: input.delivery_id.clone(),
                        revision: point.point.revision,
                        recorded_at: at.clone(),
                    },
                ),
            )?);
        }
        let evidence = get_evidence(&tx, &evidence_id)?
            .ok_or_else(|| internal("evidence lost"))?
            .evidence;
        let outcome = LinkEvidenceOutcome {
            evidence,
            affected_points: affected,
            events,
        };
        dedup_store(
            &tx,
            &input.request_id,
            "LinkEvidence",
            &body,
            &serde_json::to_string(&outcome).map_err(internal)?,
        )?;
        tx.commit().map_err(internal)?;
        Ok(outcome)
    }

    // ---- MarkReportUnavailable ----------------------------------------------

    pub fn mark_report_unavailable(
        &self,
        db: &mut Connection,
        access: &Access,
        clock: &dyn Clock,
        input: &MarkReportUnavailable,
    ) -> Result<MarkReportOutcome, ApiError> {
        access.write.require("标记")?;
        let body = freeze_body("MarkReportUnavailable", &access.actor_id, input)?;
        if input.state != "missing" && input.state != "withdrawn" {
            return Err(invalid("只允许标记缺失或撤回。"));
        }
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        if let Some(result) = dedup_lookup(&tx, &input.request_id, &body)? {
            let outcome: MarkReportOutcome = serde_json::from_str(&result).map_err(internal)?;
            tx.commit().map_err(internal)?;
            return Ok(outcome);
        }
        let report = get_report(&tx, &input.report_id)?
            .ok_or_else(|| unavailable(format!("报告 {} 未收录。", input.report_id)))?;
        if report.revision != input.expected_revision {
            return Err(revision_conflict(format!(
                "报告 {} 的修订已为 {}。",
                input.report_id, report.revision
            )));
        }
        // Marking an already-unavailable report to the same state is an
        // idempotent no-op: no revision bump, no repeated events, no new
        // propagation. Switching between `missing` and `withdrawn` is a
        // real state change (both are allowed targets per README:81).
        if report.state == input.state {
            let outcome = MarkReportOutcome {
                report,
                affected_deliveries: Vec::new(),
                events: Vec::new(),
            };
            dedup_store(
                &tx,
                &input.request_id,
                "MarkReportUnavailable",
                &body,
                &serde_json::to_string(&outcome).map_err(internal)?,
            )?;
            tx.commit().map_err(internal)?;
            return Ok(outcome);
        }
        tx.execute(
            "UPDATE dapi_reports SET state=?1, revision=revision+1 WHERE id=?2",
            params![input.state, input.report_id],
        )
        .map_err(internal)?;
        // Affected deliveries: the ones referencing the report directly or
        // holding evidence drawn from it. Each gets one EvidenceChanged; the
        // matching points and points whose current decision rests on this
        // report advance their revisions. Recorded decisions stay readable.
        let mut affected: Vec<String> = {
            let mut stmt = tx
                .prepare("SELECT DISTINCT delivery_id FROM dapi_evidence WHERE report_id=?1")
                .map_err(internal)?;
            let rows = stmt
                .query_map([&input.report_id], |r| r.get(0))
                .map_err(internal)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(internal)?
        };
        {
            let mut stmt = tx
                .prepare("SELECT id, report_ids FROM dapi_deliveries")
                .map_err(internal)?;
            let mapped = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(internal)?;
            let rows: Vec<(String, String)> =
                mapped.collect::<Result<Vec<_>, _>>().map_err(internal)?;
            for (id, report_ids) in rows {
                let ids: Vec<String> = serde_json::from_str(&report_ids).map_err(internal)?;
                if ids.contains(&input.report_id) && !affected.contains(&id) {
                    affected.push(id);
                }
            }
        }
        affected.sort();
        let at = clock.now();
        let mut events = Vec::new();
        for delivery_id in &affected {
            tx.execute(
                "UPDATE dapi_deliveries SET revision=revision+1 WHERE id=?1",
                [delivery_id],
            )
            .map_err(internal)?;
            let delivery =
                get_delivery(&tx, delivery_id)?.ok_or_else(|| internal("delivery lost"))?;
            // Points touched by this report: matching evidence links, or a
            // current decision whose basis used this report.
            let mut touched: Vec<String> = {
                let mut stmt = tx
                    .prepare(
                        "SELECT DISTINCT p.id FROM dapi_points p
                         JOIN dapi_evidence e
                           ON e.delivery_id=p.delivery_id
                          AND e.target_id=p.target_id
                          AND e.version=p.version
                          AND e.criterion=p.criterion
                         WHERE p.delivery_id=?1 AND e.report_id=?2",
                    )
                    .map_err(internal)?;
                let rows = stmt
                    .query_map(params![delivery_id, input.report_id], |r| r.get(0))
                    .map_err(internal)?;
                rows.collect::<Result<Vec<_>, _>>().map_err(internal)?
            };
            for row in points_of_delivery(&tx, delivery_id)? {
                if touched.contains(&row.point.id) {
                    continue;
                }
                if let Some(decision_id) = &row.point.decision_id {
                    if let Some(decision) = get_decision(&tx, decision_id)? {
                        let mut uses = false;
                        for ev_id in &decision.evidence_ids {
                            if let Some(ev) = get_evidence(&tx, ev_id)? {
                                if ev.evidence.report_id == input.report_id {
                                    uses = true;
                                }
                            }
                        }
                        if uses {
                            touched.push(row.point.id.clone());
                        }
                    }
                }
            }
            touched.sort();
            for point_id in &touched {
                tx.execute(
                    "UPDATE dapi_points SET revision=revision+1 WHERE id=?1",
                    [point_id],
                )
                .map_err(internal)?;
                let point = get_point(&tx, point_id)?.ok_or_else(|| internal("point lost"))?;
                events.push(emit(
                    &tx,
                    clock,
                    &DeliveryEvent::DecisionPointChanged(
                        handoff::api::delivery::DecisionPointChanged {
                            event_id: String::new(),
                            point_id: point_id.clone(),
                            delivery_id: delivery_id.clone(),
                            revision: point.point.revision,
                            recorded_at: at.clone(),
                        },
                    ),
                )?);
            }
            events.push(emit(
                &tx,
                clock,
                &DeliveryEvent::EvidenceChanged(EvidenceChanged {
                    event_id: String::new(),
                    delivery_id: delivery_id.clone(),
                    report_id: input.report_id.clone(),
                    evidence_id: None,
                    revision: delivery.revision,
                    recorded_at: at.clone(),
                }),
            )?);
        }
        let report = get_report(&tx, &input.report_id)?.ok_or_else(|| internal("report lost"))?;
        let outcome = MarkReportOutcome {
            report,
            affected_deliveries: affected,
            events,
        };
        dedup_store(
            &tx,
            &input.request_id,
            "MarkReportUnavailable",
            &body,
            &serde_json::to_string(&outcome).map_err(internal)?,
        )?;
        tx.commit().map_err(internal)?;
        Ok(outcome)
    }

    // ---- RegroupDecisionPoints ------------------------------------------------

    pub fn regroup_decision_points(
        &self,
        db: &mut Connection,
        access: &Access,
        clock: &dyn Clock,
        input: &RegroupDecisionPoints,
    ) -> Result<RegroupOutcome, ApiError> {
        access.write.require("分组")?;
        let body = freeze_body("RegroupDecisionPoints", &access.actor_id, input)?;
        if input.operation != "merge" && input.operation != "split" {
            return Err(invalid(format!("未知分组操作 {}。", input.operation)));
        }
        let ids = dedup_ids(&input.point_ids);
        if ids.len() < 2 || ids.len() != input.point_ids.len() {
            return Err(clarify("分组需要至少两个不同的判断点。"));
        }
        if input.expected_revisions.len() != input.point_ids.len() {
            return Err(invalid("预期修订必须与判断点一一对应。"));
        }
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        if let Some(result) = dedup_lookup(&tx, &input.request_id, &body)? {
            let outcome: RegroupOutcome = serde_json::from_str(&result).map_err(internal)?;
            tx.commit().map_err(internal)?;
            return Ok(outcome);
        }
        let mut rows = Vec::new();
        for (i, point_id) in input.point_ids.iter().enumerate() {
            let row = get_point(&tx, point_id)?
                .ok_or_else(|| unavailable(format!("判断点 {point_id} 不存在。")))?;
            if row.point.revision != input.expected_revisions[i] {
                return Err(revision_conflict(format!(
                    "判断点 {point_id} 的修订已为 {}。",
                    row.point.revision
                )));
            }
            // README:82 only excludes closed/terminal points (`已结项`);
            // `adopted` is still open (待验收的已采纳项, README:68) and can
            // be regrouped. `returned` and `accepted` are terminal.
            if !matches!(
                row.point.state.as_str(),
                STATE_PENDING | STATE_DEFERRED | STATE_ADOPTED
            ) {
                return Err(closed(format!("判断点 {point_id} 已结项，不能分组。")));
            }
            if delivery_is_superseded(&tx, &row.point.delivery_id)? {
                return Err(closed(format!(
                    "判断点 {point_id} 属于已替代交付，不能重分组。"
                )));
            }
            rows.push(row);
        }
        let criterion = rows[0].point.criterion.clone();
        if rows.iter().any(|r| r.point.criterion != criterion) {
            return Err(clarify("合并要求各点标准一致。"));
        }
        if input.operation == "split" {
            let group = rows[0].point.group_id.clone();
            if rows.iter().any(|r| r.point.group_id != group) {
                return Err(clarify("拆分只能指定同一组的成员。"));
            }
        }
        let at = clock.now();
        let new_group = if input.operation == "merge" {
            Some(next_id(&tx, "grp")?)
        } else {
            None
        };
        let mut events = Vec::new();
        let mut points = Vec::new();
        for row in &rows {
            let group = match &new_group {
                Some(group) => group.clone(),
                None => row.point.id.clone(),
            };
            tx.execute(
                "UPDATE dapi_points SET group_id=?1, revision=revision+1 WHERE id=?2",
                params![group, row.point.id],
            )
            .map_err(internal)?;
            let point = get_point(&tx, &row.point.id)?.ok_or_else(|| internal("point lost"))?;
            events.push(emit(
                &tx,
                clock,
                &DeliveryEvent::DecisionPointChanged(
                    handoff::api::delivery::DecisionPointChanged {
                        event_id: String::new(),
                        point_id: point.point.id.clone(),
                        delivery_id: point.point.delivery_id.clone(),
                        revision: point.point.revision,
                        recorded_at: at.clone(),
                    },
                ),
            )?);
            points.push(point.point);
        }
        // Grouping changes what the delivery view shows; each affected
        // delivery advances its revision and J gets one DeliveryChanged.
        let mut delivery_ids: Vec<String> =
            rows.iter().map(|r| r.point.delivery_id.clone()).collect();
        delivery_ids.sort();
        delivery_ids.dedup();
        for delivery_id in &delivery_ids {
            tx.execute(
                "UPDATE dapi_deliveries SET revision=revision+1 WHERE id=?1",
                [delivery_id],
            )
            .map_err(internal)?;
            let delivery =
                get_delivery(&tx, delivery_id)?.ok_or_else(|| internal("delivery lost"))?;
            events.push(emit(
                &tx,
                clock,
                &DeliveryEvent::DeliveryChanged(DeliveryChanged {
                    event_id: String::new(),
                    delivery_id: delivery_id.clone(),
                    version: delivery.version.clone(),
                    revision: delivery.revision,
                    recorded_at: at.clone(),
                }),
            )?);
        }
        let outcome = RegroupOutcome { points, events };
        dedup_store(
            &tx,
            &input.request_id,
            "RegroupDecisionPoints",
            &body,
            &serde_json::to_string(&outcome).map_err(internal)?,
        )?;
        tx.commit().map_err(internal)?;
        Ok(outcome)
    }

    // ---- RecordDecision -------------------------------------------------------

    /// Batch decisions over decision points: every row is verified and
    /// applied inside one immediate transaction, so any rejection leaves
    /// zero partial writes. Rows pair `pointIds / expectedRevisions /
    /// deliveryIds / targetIds / versions` by index; one batch carries one
    /// criterion, one action and one reason. Corrections add same-order
    /// `supersedesIds` and always require a non-blank reason.
    pub fn record_decision(
        &self,
        db: &mut Connection,
        access: &Access,
        clock: &dyn Clock,
        input: &RecordDecision,
    ) -> Result<RecordDecisionOutcome, ApiError> {
        access.write.require("决定")?;
        // Decisions and corrections are the owner's explicit acts only.
        if access.actor_id != self.owner_id {
            return Err(denied("判断与纠正限本人显式操作。"));
        }
        let body = freeze_body("RecordDecision", &access.actor_id, input)?;
        let n = input.point_ids.len();
        if n == 0
            || input.expected_revisions.len() != n
            || input.delivery_ids.len() != n
            || input.target_ids.len() != n
            || input.versions.len() != n
        {
            return Err(invalid("各点、修订、交付、目标与版本必须非空且等长配对。"));
        }
        if dedup_ids(&input.point_ids).len() != n {
            return Err(clarify("同一批不能重复包含同一判断点。"));
        }
        if !ACTIONS.contains(&input.action.as_str()) {
            return Err(invalid(format!("未知决定动作 {}。", input.action)));
        }
        if input.criterion.trim().is_empty() {
            return Err(invalid("标准不能为空。"));
        }
        let correction = input.supersedes_ids.is_some();
        if correction {
            let supersedes = input.supersedes_ids.as_deref().unwrap_or_default();
            if supersedes.len() != n {
                return Err(correction_required("supersedesIds 必须与各点同序等长。"));
            }
            if input.reason.trim().is_empty() {
                return Err(correction_required("一切纠正都必须给出非空理由。"));
            }
            if !["return", "accept", "adopt"].contains(&input.action.as_str()) {
                return Err(correction_required("纠正只能显式重判为采纳、退回或验收。"));
            }
        }
        if input.action == "resume" && !input.reason.is_empty() {
            return Err(invalid("恢复理由必须为空。"));
        }
        if input.action == "return" && input.reason.trim().is_empty() {
            return Err(invalid("退回必须给出具体理由。"));
        }
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        if let Some(result) = dedup_lookup(&tx, &input.request_id, &body)? {
            let outcome: RecordDecisionOutcome = serde_json::from_str(&result).map_err(internal)?;
            tx.commit().map_err(internal)?;
            return Ok(outcome);
        }

        // Verify every row against current facts.
        let mut rows = Vec::new();
        for i in 0..n {
            let point_id = &input.point_ids[i];
            let row = get_point(&tx, point_id)?
                .ok_or_else(|| unavailable(format!("判断点 {point_id} 不存在。")))?;
            let point = &row.point;
            if point.revision != input.expected_revisions[i] {
                return Err(revision_conflict(format!(
                    "判断点 {point_id} 的修订已为 {}，请先重读。",
                    point.revision
                )));
            }
            if point.delivery_id != input.delivery_ids[i]
                || point.target_id != input.target_ids[i]
                || point.version != input.versions[i]
            {
                return Err(stale(format!(
                    "判断点 {point_id} 的交付、目标或版本与提交不符。"
                )));
            }
            if point.criterion != input.criterion {
                return Err(clarify(format!(
                    "判断点 {point_id} 的标准为 {}，与本批 {} 不一致。",
                    point.criterion, input.criterion
                )));
            }
            // The delivery's own reports must still be verifiable; a missing
            // or withdrawn source stops every decision on its points.
            let delivery =
                get_delivery(&tx, &point.delivery_id)?.ok_or_else(|| internal("delivery lost"))?;
            if delivery_is_superseded(&tx, &point.delivery_id)? {
                // A corrected delivery supersedes the old one: its points keep
                // their recorded history but have no current actions, so both
                // ordinary decisions and corrections are rejected (README:70).
                return Err(closed(format!(
                    "交付 {} 已被更正交付替代，旧版没有现行允许动作。",
                    point.delivery_id
                )));
            }
            for report_id in &delivery.report_ids {
                let available = get_report(&tx, report_id)?
                    .map(|report| report.state == "available")
                    .unwrap_or(false);
                if !available {
                    return Err(unavailable(format!(
                        "交付 {} 的报告 {report_id} 来源不可见。",
                        point.delivery_id
                    )));
                }
            }
            // The point judges its frozen target version; once the target
            // moved on, only a new point on the new version is decidable.
            let current = current_version_of(&tx, &point.target_id)?;
            match current {
                None => {
                    return Err(clarify(format!(
                        "目标 {} 的现版未知，停止针对现版的写入。",
                        point.target_id
                    )));
                }
                Some(current) if current != point.version => {
                    return Err(stale(format!(
                        "目标 {} 的现版已是 {current}，旧版 {} 没有现行允许动作。",
                        point.target_id, point.version
                    )));
                }
                _ => {}
            }
            if ![
                STATE_PENDING,
                STATE_DEFERRED,
                STATE_ADOPTED,
                STATE_RETURNED,
                STATE_ACCEPTED,
            ]
            .contains(&point.state.as_str())
            {
                // Candidate `Unsupported`: an unrecognized stored state.
                return Err(invalid(format!("判断点 {point_id} 状态不可支持。")));
            }
            rows.push(row);
        }

        // Corrections: each supersedes reference must be the point's current
        // effective decision, and the point must hold a re-judgeable state.
        if correction {
            let supersedes = input.supersedes_ids.as_deref().unwrap_or_default();
            for (i, row) in rows.iter().enumerate() {
                let state = rows[i].point.state.as_str();
                if ![STATE_ADOPTED, STATE_RETURNED, STATE_ACCEPTED].contains(&state) {
                    return Err(correction_required(format!(
                        "判断点 {} 当前没有可纠正的有效决定。",
                        row.point.id
                    )));
                }
                if row.point.decision_id.as_deref() != Some(supersedes[i].as_str()) {
                    return Err(correction_required(format!(
                        "{} 不是判断点 {} 的当前有效决定。",
                        supersedes[i], row.point.id
                    )));
                }
            }
        } else {
            for row in &rows {
                let state = row.point.state.as_str();
                if state == STATE_ACCEPTED || state == STATE_RETURNED {
                    return Err(closed(format!(
                        "判断点 {} 已是终态，只读原结论；确需纠正请显式给出被纠正记录。",
                        row.point.id
                    )));
                }
                if flow_next(state, &input.action).is_none() {
                    return Err(closed(format!(
                        "状态 {state} 不允许动作 {}。",
                        input.action
                    )));
                }
            }
        }

        // Allocate the shared evidence pool per applicable row; orphan
        // evidence (wrong target, version or criterion for every row) is
        // `WrongEvidence`. Unknown or unavailable sources are `Unavailable`.
        let mut bases: Vec<Vec<String>> = vec![Vec::new(); n];
        let mut used: Vec<String> = Vec::new();
        for evidence_id in &input.evidence_ids {
            let ev = get_evidence(&tx, evidence_id)?
                .ok_or_else(|| unavailable(format!("依据 {evidence_id} 不存在。")))?;
            let report = get_report(&tx, &ev.evidence.report_id)?
                .ok_or_else(|| unavailable(format!("依据 {evidence_id} 的报告缺失。")))?;
            if report.state != "available" {
                return Err(unavailable(format!("依据 {evidence_id} 的来源不可见。")));
            }
            // A superseded association is replaced by its correction and can
            // no longer support any decision.
            let replaced: Option<String> = tx
                .query_row(
                    "SELECT id FROM dapi_evidence WHERE supersedes_id=?1",
                    [evidence_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(internal)?;
            if replaced.is_some() {
                return Err(wrong_evidence(format!(
                    "依据 {evidence_id} 已被纠正记录取代。"
                )));
            }
            let mut matched = false;
            for (i, row) in rows.iter().enumerate() {
                let point = &row.point;
                if ev.evidence.target_id == point.target_id
                    && ev.evidence.version == point.version
                    && ev.evidence.criterion == point.criterion
                {
                    bases[i].push(evidence_id.clone());
                    matched = true;
                }
            }
            if matched {
                used.push(evidence_id.clone());
            }
        }
        if used.len() != input.evidence_ids.len() {
            return Err(wrong_evidence(
                "存在与任何判断点的目标、版本或标准都不匹配的依据。",
            ));
        }

        // Per-row guards.
        for (i, row) in rows.iter().enumerate() {
            let point = &row.point;
            let basis = &bases[i];
            if matches!(input.action.as_str(), "adopt" | "accept") && basis.is_empty() {
                return Err(no_support(format!(
                    "判断点 {} 没有匹配的可查依据。",
                    point.id
                )));
            }
            if input.action == "accept" {
                // The frozen method constrains acceptance: evidence verified
                // by another method cannot pass this point.
                if let Some(required) = &row.required_method {
                    if basis.iter().any(|ev_id| {
                        get_evidence(&tx, ev_id)
                            .map(|ev| ev.map(|e| e.evidence.method != *required).unwrap_or(false))
                            .unwrap_or(false)
                    }) {
                        return Err(no_support(format!(
                            "判断点 {} 的验证方法冻结为 {required}，依据方法不匹配。",
                            point.id
                        )));
                    }
                }
                let mut positive = false;
                for ev_id in basis {
                    if let Some(ev) = get_evidence(&tx, ev_id)? {
                        let method_ok = row
                            .required_method
                            .as_ref()
                            .map(|required| ev.evidence.method == *required)
                            .unwrap_or(true);
                        if ev.evidence.finding == "pass" && method_ok {
                            positive = true;
                        }
                    }
                }
                if !positive {
                    return Err(no_support(format!(
                        "判断点 {} 缺少支持该标准的正向依据。",
                        point.id
                    )));
                }
                // Opposite findings stay visible side by side; acceptance
                // over them needs an explicit explanation of the取舍.
                let opposite: Option<String> = tx
                    .query_row(
                        "SELECT e.id FROM dapi_evidence e
                         JOIN dapi_reports r ON r.id=e.report_id
                         WHERE e.delivery_id=?1 AND e.target_id=?2 AND e.version=?3
                           AND e.criterion=?4 AND e.finding='fail'
                           AND r.state='available'
                           AND e.id NOT IN (SELECT supersedes_id FROM dapi_evidence
                                            WHERE supersedes_id IS NOT NULL)
                         LIMIT 1",
                        params![
                            point.delivery_id,
                            point.target_id,
                            point.version,
                            point.criterion
                        ],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(internal)?;
                if opposite.is_some() && input.reason.trim().is_empty() {
                    return Err(explain_disagreement(format!(
                        "判断点 {} 存在相反结论的依据，验收必须说明取舍。",
                        point.id
                    )));
                }
            }
        }

        // Correction must change the conclusion or the basis; a returned
        // point can never be returned again.
        if correction {
            let supersedes = input.supersedes_ids.as_deref().unwrap_or_default();
            for (i, _row) in rows.iter().enumerate() {
                let old =
                    get_decision(&tx, &supersedes[i])?.ok_or_else(|| internal("decision lost"))?;
                if old.action == input.action {
                    let mut old_basis = old.evidence_ids.clone();
                    let mut new_basis = bases[i].clone();
                    old_basis.sort();
                    new_basis.sort();
                    if input.action == "return" {
                        return Err(closed("已退回的判断点不能再次退回。"));
                    }
                    if old_basis == new_basis {
                        return Err(closed("纠正必须改变结论或依据。"));
                    }
                }
            }
        }

        // Apply: one decision per row, point revision and state advance,
        // events share the same transaction.
        let at = clock.now();
        let mut decisions = Vec::new();
        let mut points = Vec::new();
        let mut events = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let point = &row.point;
            // Corrections re-judge from the point's pre-conclusion state.
            let from = if correction {
                STATE_PENDING
            } else {
                point.state.as_str()
            };
            let next = flow_next(from, &input.action)
                .ok_or_else(|| closed(format!("状态 {from} 不允许动作 {}。", input.action)))?;
            let decision_id = next_id(&tx, "dec")?;
            let new_revision = point.revision + 1;
            let supersedes_id = input.supersedes_ids.as_ref().map(|ids| ids[i].clone());
            let keep_conclusion = matches!(input.action.as_str(), "return" | "adopt" | "accept");
            tx.execute(
                "INSERT INTO dapi_decisions VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                params![
                    decision_id,
                    point.id,
                    point.delivery_id,
                    point.target_id,
                    point.version,
                    point.criterion,
                    access.actor_id,
                    input.action,
                    serde_json::to_string(&bases[i]).map_err(internal)?,
                    input.reason,
                    new_revision,
                    supersedes_id,
                    at,
                ],
            )
            .map_err(internal)?;
            tx.execute(
                "UPDATE dapi_points SET revision=?1, state=?2, decision_id=?3 WHERE id=?4",
                params![
                    new_revision,
                    next,
                    if keep_conclusion {
                        Some(decision_id.clone())
                    } else {
                        None
                    },
                    point.id,
                ],
            )
            .map_err(internal)?;
            let decision =
                get_decision(&tx, &decision_id)?.ok_or_else(|| internal("decision lost"))?;
            let updated = get_point(&tx, &point.id)?.ok_or_else(|| internal("point lost"))?;
            events.push(emit(
                &tx,
                clock,
                &DeliveryEvent::DecisionRecorded(handoff::api::delivery::DecisionRecorded {
                    event_id: String::new(),
                    decision_id: decision_id.clone(),
                    point_id: point.id.clone(),
                    delivery_id: point.delivery_id.clone(),
                    version: point.version.clone(),
                    revision: new_revision,
                    recorded_at: at.clone(),
                }),
            )?);
            decisions.push(decision);
            points.push(updated.point);
        }
        let outcome = RecordDecisionOutcome {
            decisions,
            points,
            events,
        };
        dedup_store(
            &tx,
            &input.request_id,
            "RecordDecision",
            &body,
            &serde_json::to_string(&outcome).map_err(internal)?,
        )?;
        tx.commit().map_err(internal)?;
        Ok(outcome)
    }
}
