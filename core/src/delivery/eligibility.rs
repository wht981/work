//! Validate the submitted point and its own delivery before considering any
//! transition or supplied evidence. Check reports even for evidence-free actions.
use super::errors::{clarify, closed, internal, revision_conflict, stale, unavailable};
use super::rows::{
    current_version_of, delivery_is_superseded, get_delivery, get_point, get_report, PointRow,
};
use handoff::api::delivery::RecordDecision;
use handoff::api::ApiError;
use rusqlite::Transaction;

pub(super) fn current_point(
    tx: &Transaction,
    input: &RecordDecision,
    i: usize,
) -> Result<PointRow, ApiError> {
    let point_id = &input.point_ids[i];
    let row = get_point(tx, point_id)?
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

    require_delivery(tx, &point.delivery_id)?;
    // The point judges its frozen target version; once the target
    // moved on, only a new point on the new version is decidable.
    let current = current_version_of(tx, &point.target_id)?;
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

    Ok(row)
}

fn require_delivery(tx: &Transaction, delivery_id: &str) -> Result<(), ApiError> {
    // The delivery's own reports must still be verifiable; a missing
    // or withdrawn source stops every decision on its points.
    let delivery = get_delivery(tx, delivery_id)?.ok_or_else(|| internal("delivery lost"))?;
    if delivery_is_superseded(tx, delivery_id)? {
        // A corrected delivery supersedes the old one: its points keep
        // their recorded history but have no current actions, so both
        // ordinary decisions and corrections are rejected (README:70).
        return Err(closed(format!(
            "交付 {} 已被更正交付替代，旧版没有现行允许动作。",
            delivery_id
        )));
    }
    for report_id in &delivery.report_ids {
        let available = get_report(tx, report_id)?
            .map(|report| report.state == "available")
            .unwrap_or(false);
        if !available {
            return Err(unavailable(format!(
                "交付 {} 的报告 {report_id} 来源不可见。",
                delivery_id
            )));
        }
    }

    Ok(())
}
