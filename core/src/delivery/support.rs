//! Allocate the shared pool in request order. Check all sources and orphans
//! before per-point method, positive finding and disagreement rules.
use super::errors::{explain_disagreement, internal, no_support, unavailable, wrong_evidence};
use super::rows::{
    evidence_is_superseded, get_delivery, get_evidence, get_report, EvidenceRow, PointRow,
};
use handoff::api::delivery::{DecisionPoint, Evidence, RecordDecision};
use handoff::api::ApiError;
use rusqlite::{params, OptionalExtension, Transaction};
use std::collections::{BTreeMap, BTreeSet};

// Resolve each registered delivery once within the decision transaction.
// Only an explicit empty list represents a delivery without tasks.
fn task_scopes<'a>(
    tx: &Transaction,
    pool: &'a [EvidenceRow],
    rows: &'a [PointRow],
) -> Result<BTreeMap<&'a str, BTreeSet<String>>, ApiError> {
    let mut scopes = BTreeMap::new();
    if pool.is_empty() {
        return Ok(scopes);
    }
    let sources = pool.iter().map(|ev| ev.delivery_id.as_str());
    let targets = rows.iter().map(|row| row.point.delivery_id.as_str());
    for id in sources.chain(targets) {
        if scopes.contains_key(id) {
            continue;
        }
        let delivery =
            get_delivery(tx, id)?.ok_or_else(|| unavailable("无法核实依据或判断点所属交付。"))?;
        if delivery.task_ids.iter().any(|task| task.trim().is_empty()) {
            return Err(unavailable("无法核实交付关联的任务。"));
        }
        scopes.insert(id, delivery.task_ids.into_iter().collect());
    }
    Ok(scopes)
}

pub(super) fn allocate(
    tx: &Transaction,
    input: &RecordDecision,
    rows: &[PointRow],
) -> Result<Vec<Vec<String>>, ApiError> {
    let mut pool = Vec::new();
    for evidence_id in &input.evidence_ids {
        let ev = get_evidence(tx, evidence_id)?
            .ok_or_else(|| unavailable(format!("依据 {evidence_id} 不存在。")))?;
        let report = get_report(tx, &ev.evidence.report_id)?
            .ok_or_else(|| unavailable(format!("依据 {evidence_id} 的报告缺失。")))?;
        if report.state != "available" {
            return Err(unavailable(format!("依据 {evidence_id} 的来源不可见。")));
        }
        // A superseded association is replaced by its correction and can
        // no longer support any decision.
        if evidence_is_superseded(tx, evidence_id)? {
            return Err(wrong_evidence(format!(
                "依据 {evidence_id} 已被纠正记录取代。"
            )));
        }

        pool.push(ev);
    }

    let scopes = task_scopes(tx, &pool, rows)?;
    let mut bases = vec![Vec::new(); rows.len()];
    for ev in &pool {
        let evidence = &ev.evidence;
        let source = &scopes[ev.delivery_id.as_str()];
        let mut matched = false;
        for (row, basis) in rows.iter().zip(&mut bases) {
            if evidence.target_id == row.point.target_id
                && evidence.version == row.point.version
                && evidence.criterion == row.point.criterion
                && source == &scopes[row.point.delivery_id.as_str()]
            {
                basis.push(evidence);
                matched = true;
            }
        }
        if !matched {
            return Err(wrong_evidence(
                "存在与任何判断点的任务集合、目标、版本或标准都不匹配的依据。",
            ));
        }
    }
    rows.iter()
        .zip(bases)
        .map(|(row, basis)| {
            require_support(tx, input, row, &basis)?;
            Ok(basis.iter().map(|e| e.id.clone()).collect())
        })
        .collect()
}

fn require_support(
    tx: &Transaction,
    input: &RecordDecision,
    row: &PointRow,
    basis: &[&Evidence],
) -> Result<(), ApiError> {
    let point = &row.point;
    if matches!(input.action.as_str(), "adopt" | "accept") && basis.is_empty() {
        return Err(no_support(format!(
            "判断点 {} 没有匹配的可查依据。",
            point.id
        )));
    }

    if input.action != "accept" {
        return Ok(());
    }
    if let Some(required) = &row.required_method {
        if basis.iter().any(|e| e.method != *required) {
            return Err(no_support(format!(
                "判断点 {} 的验证方法冻结为 {required}，依据方法不匹配。",
                point.id
            )));
        }
    }

    if !basis.iter().any(|e| e.finding == "pass") {
        return Err(no_support(format!(
            "判断点 {} 缺少支持该标准的正向依据。",
            point.id
        )));
    }

    if has_opposite(tx, point)? && input.reason.trim().is_empty() {
        return Err(explain_disagreement(format!(
            "判断点 {} 存在相反结论的依据，验收必须说明取舍。",
            point.id
        )));
    }

    Ok(())
}

fn has_opposite(tx: &Transaction, point: &DecisionPoint) -> Result<bool, ApiError> {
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

    Ok(opposite.is_some())
}
