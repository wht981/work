//! A link belongs to the frozen point, even when that target has moved on.
//! Use one point predicate for admission and for revision invalidation.
use super::errors::{
    closed, correction_required, internal, revision_conflict, source_conflict, unavailable,
    wrong_evidence,
};
use super::journal::{advance_delivery, emit, next_id, point_changed};
use super::rows::{
    delivery_is_superseded, evidence_is_superseded, get_delivery, get_evidence, get_point,
    get_report, EvidenceRow,
};
use super::{Clock, DeliveryEvent, EvidenceClaim, EvidenceSource, LinkEvidenceOutcome};
use handoff::api::delivery::{Evidence, EvidenceChanged, LinkEvidence, Report};
use handoff::api::ApiError;
use rusqlite::{params, OptionalExtension, Transaction};

const POINT: &str = "delivery_id=?1 AND target_id=?2 AND version=?3 AND criterion=?4";

fn point_key(input: &LinkEvidence) -> [&str; 4] {
    [
        &input.delivery_id,
        &input.target_id,
        &input.version,
        &input.criterion,
    ]
}

pub(super) struct Binding<'a> {
    input: &'a LinkEvidence,
    report: Report,
}

impl<'a> Binding<'a> {
    pub(super) fn check(tx: &Transaction, input: &'a LinkEvidence) -> Result<Self, ApiError> {
        let delivery = get_delivery(tx, &input.delivery_id)?
            .ok_or_else(|| unavailable(format!("交付 {} 不存在。", input.delivery_id)))?;
        if delivery.revision != input.expected_revision {
            return Err(revision_conflict(format!(
                "交付 {} 的修订已为 {}。",
                input.delivery_id, delivery.revision
            )));
        }
        if delivery_is_superseded(tx, &input.delivery_id)? {
            return Err(closed("交付已被替代，停止新增或纠正依据。"));
        }
        let report = get_report(tx, &input.report_id)?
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
                &format!("SELECT count(*) FROM dapi_points WHERE {POINT}"),
                point_key(input),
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
            let old = get_evidence(tx, old_id)?
                .ok_or_else(|| correction_required(format!("被纠正依据 {old_id} 不存在。")))?;
            if old.delivery_id != input.delivery_id {
                return Err(correction_required("被纠正依据不属于该交付。"));
            }

            if evidence_is_superseded(tx, old_id)? {
                return Err(correction_required(format!(
                    "依据 {old_id} 已被更新的记录取代，不是当前有效依据。"
                )));
            }
        }

        Ok(Self { input, report })
    }

    pub(super) fn existing(&self, tx: &Transaction) -> Result<Option<Evidence>, ApiError> {
        // A new request id resubmitting the exact same immutable source
        // evidence is an idempotent association: return the existing row
        // without a second insert, revision bump, event or external read.
        // The same content previously replaced by a correction cannot be
        // resurrected under a new request id.
        if let Some(existing) = duplicate_evidence(tx, self.input)? {
            if evidence_is_superseded(tx, &existing.evidence.id)? {
                return Err(wrong_evidence(format!(
                    "依据 {} 已被纠正记录取代，不能以同一内容重新关联。",
                    existing.evidence.id
                )));
            }

            return Ok(Some(existing.evidence));
        }
        Ok(None)
    }

    pub(super) fn verify_and_insert(
        self,
        tx: &Transaction,
        clock: &dyn Clock,
        source: &dyn EvidenceSource,
    ) -> Result<LinkEvidenceOutcome, ApiError> {
        let Self { input, report } = self;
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
        let evidence_id = next_id(tx, "ev")?;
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
        advance_delivery(tx, &input.delivery_id)?;
        let affected = {
            let mut stmt = tx
                .prepare(&format!(
                    "UPDATE dapi_points SET revision=revision+1 WHERE {POINT} RETURNING id"
                ))
                .map_err(internal)?;
            let rows = stmt
                .query_map(point_key(input), |r| r.get::<_, String>(0))
                .map_err(internal)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(internal)?
        };
        let new_revision = input.expected_revision + 1;
        let mut events = Vec::new();
        events.push(emit(
            tx,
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
            let point = get_point(tx, point_id)?.ok_or_else(|| internal("point lost"))?;

            events.push(point_changed(tx, clock, &point.point, &at)?);
        }
        let evidence = get_evidence(tx, &evidence_id)?
            .ok_or_else(|| internal("evidence lost"))?
            .evidence;

        Ok(LinkEvidenceOutcome {
            evidence,
            affected_points: affected,
            events,
        })
    }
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
