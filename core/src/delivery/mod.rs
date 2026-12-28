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

mod binding;
mod catalog;
mod decision;
mod eligibility;
mod errors;
mod grouping;
mod journal;
mod project_evidence;
mod read;
mod recheck;
mod registration;
mod reports;
mod rows;
mod support;

#[cfg(test)]
mod tests;

use errors::{expired, invalid, withdrawn};
use handoff::api::delivery::{
    Decision, DecisionPoint, Delivery, DeliveryChanged, Evidence, EvidenceChanged, LinkEvidence,
    Report,
};
use handoff::api::ApiError;
use journal::Request;
pub use recheck::{PeerReview, ReviewChecklist, ReviewInput, ReviewKey, ReviewState, Verdict};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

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

/// The delivery domain core. Stateless; all facts live in the shared Core
/// SQLite connection passed to each call. `owner_id` is the local owner —
/// the only actor allowed to record decisions.
pub struct DeliveryApi {
    pub owner_id: String,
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

const FINDINGS: &[&str] = &["pass", "fail", "unknown"];

impl DeliveryApi {
    pub fn new(owner_id: &str) -> Self {
        Self {
            owner_id: owner_id.to_string(),
        }
    }

    pub fn link_evidence(
        &self,
        db: &mut Connection,
        access: &Access,
        clock: &dyn Clock,
        source: &dyn EvidenceSource,
        input: &LinkEvidence,
    ) -> Result<LinkEvidenceOutcome, ApiError> {
        access.write.require("关联")?;
        let request = Request::freeze(&input.request_id, "LinkEvidence", &access.actor_id, input)?;
        if !FINDINGS.contains(&input.finding.as_str()) {
            return Err(invalid(format!("未知结论 {}。", input.finding)));
        }
        if input.criterion.trim().is_empty() || input.method.trim().is_empty() {
            return Err(invalid("标准与验证方法均不能为空。"));
        }

        request.run(db, |tx| {
            let binding = binding::Binding::check(tx, input)?;
            // Even an identical association under a new id requires a live read grant.
            access.external_read.require("外部证据读取")?;
            if let Some(existing) = binding.existing(tx)? {
                return Ok(LinkEvidenceOutcome {
                    evidence: existing,
                    affected_points: Vec::new(),
                    events: Vec::new(),
                });
            }
            binding.verify_and_insert(tx, clock, source)
        })
    }
}
