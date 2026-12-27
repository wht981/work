//! Allocate the shared pool in request order. Check all sources and orphans
//! before per-point method, positive finding and disagreement rules.
use super::errors::{explain_disagreement, internal, no_support, unavailable, wrong_evidence};
use super::rows::{
    delivery_is_superseded, evidence_is_superseded, get_delivery, get_evidence, get_report,
    EvidenceRow, PointRow,
};
use handoff::api::delivery::{DecisionPoint, Evidence, RecordDecision};
use handoff::api::ApiError;
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::collections::{BTreeMap, BTreeSet};

// Resolve each registered delivery once within the decision transaction.
// Only an explicit empty list represents a delivery without tasks.
fn task_scopes<'a>(
    tx: &Connection,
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
        scopes.insert(id, task_set(delivery.task_ids)?);
    }
    Ok(scopes)
}

pub(super) fn task_set(tasks: Vec<String>) -> Result<BTreeSet<String>, ApiError> {
    if tasks.iter().any(|task| task.trim().is_empty()) {
        return Err(unavailable("无法核实交付关联的任务。"));
    }
    Ok(tasks.into_iter().collect())
}

fn load_pool(tx: &Connection, ids: &[String]) -> Result<Vec<EvidenceRow>, ApiError> {
    let mut pool = Vec::new();
    for evidence_id in ids {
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
        // A delivery correction can leave both the SHA and the evidence row intact.
        if delivery_is_superseded(tx, &ev.delivery_id)? {
            return Err(no_support("依据所属交付已被更正交付替代。"));
        }

        pool.push(ev);
    }

    Ok(pool)
}

fn partition<'a>(
    tx: &Connection,
    pool: &'a [EvidenceRow],
    rows: &[PointRow],
) -> Result<Vec<Vec<&'a Evidence>>, ApiError> {
    let scopes = task_scopes(tx, pool, rows)?;
    let mut bases = vec![Vec::new(); rows.len()];
    for ev in pool {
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
    Ok(bases)
}

pub(super) fn allocate(
    tx: &Transaction,
    input: &RecordDecision,
    rows: &[PointRow],
) -> Result<Vec<Vec<String>>, ApiError> {
    let pool = load_pool(tx, &input.evidence_ids)?;
    let bases = partition(tx, &pool, rows)?;
    rows.iter()
        .zip(bases)
        .map(|(row, basis)| {
            require_support(tx, &input.action, &input.reason, row, &basis)?;
            Ok(basis.iter().map(|e| e.id.clone()).collect())
        })
        .collect()
}

/// Re-evaluate a single frozen basis on the caller's snapshot, without
/// constructing a decision request or opening a nested transaction.
pub(super) fn check_basis(
    db: &Connection,
    row: &PointRow,
    ids: &[String],
    action: &str,
    reason: &str,
) -> Result<(), ApiError> {
    let pool = load_pool(db, ids)?;
    let bases = partition(db, &pool, std::slice::from_ref(row))?;
    require_support(db, action, reason, row, &bases[0])
}

/// Suggestions cannot explain away contrary findings on the owner's behalf.
pub(super) fn review_basis(
    db: &Connection,
    row: &PointRow,
    ids: &[String],
) -> Result<(), ApiError> {
    let pool = load_pool(db, ids)?;
    let bases = partition(db, &pool, std::slice::from_ref(row))?;
    if pool.iter().any(|source| source.evidence.finding != "pass") {
        return Err(no_support("复验依据存在未通过项。"));
    }
    require_support(db, "accept", "", row, &bases[0])
}

fn require_support(
    tx: &Connection,
    action: &str,
    reason: &str,
    row: &PointRow,
    basis: &[&Evidence],
) -> Result<(), ApiError> {
    let point = &row.point;
    if matches!(action, "adopt" | "accept") && basis.is_empty() {
        return Err(no_support(format!(
            "判断点 {} 没有匹配的可查依据。",
            point.id
        )));
    }

    if action != "accept" {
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

    if has_opposite(tx, point)? && reason.trim().is_empty() {
        return Err(explain_disagreement(format!(
            "判断点 {} 存在相反结论的依据，验收必须说明取舍。",
            point.id
        )));
    }

    Ok(())
}

fn has_opposite(tx: &Connection, point: &DecisionPoint) -> Result<bool, ApiError> {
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
