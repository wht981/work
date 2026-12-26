use super::decision::is_open;
use super::errors::{clarify, closed, internal, invalid, revision_conflict, unavailable};
use super::journal::{advance_delivery, emit, next_id, point_changed, Request};
use super::rows::{delivery_is_superseded, get_delivery, get_point, PointRow};
use super::{dedup_ids, Access, Clock, DeliveryApi, DeliveryEvent, RegroupOutcome};
use handoff::api::delivery::{DeliveryChanged, RegroupDecisionPoints};
use handoff::api::ApiError;
use rusqlite::{params, Connection, Transaction};

impl DeliveryApi {
    pub fn regroup_decision_points(
        &self,
        db: &mut Connection,
        access: &Access,
        clock: &dyn Clock,
        input: &RegroupDecisionPoints,
    ) -> Result<RegroupOutcome, ApiError> {
        access.write.require("分组")?;
        let request = Request::freeze(
            &input.request_id,
            "RegroupDecisionPoints",
            &access.actor_id,
            input,
        )?;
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

        request.run(db, |tx| {
            let rows = members(tx, input)?;
            let at = clock.now();
            let new_group = if input.operation == "merge" {
                Some(next_id(tx, "grp")?)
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
                let point = get_point(tx, &row.point.id)?.ok_or_else(|| internal("point lost"))?;

                events.push(point_changed(tx, clock, &point.point, &at)?);
                points.push(point.point);
            }
            // Grouping changes what the delivery view shows; each affected
            // delivery advances its revision and J gets one DeliveryChanged.
            let mut delivery_ids: Vec<String> =
                rows.iter().map(|r| r.point.delivery_id.clone()).collect();
            delivery_ids.sort();
            delivery_ids.dedup();
            for delivery_id in &delivery_ids {
                advance_delivery(tx, delivery_id)?;
                let delivery =
                    get_delivery(tx, delivery_id)?.ok_or_else(|| internal("delivery lost"))?;
                events.push(emit(
                    tx,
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

            Ok(RegroupOutcome { points, events })
        })
    }
}

fn members(tx: &Transaction, input: &RegroupDecisionPoints) -> Result<Vec<PointRow>, ApiError> {
    let mut rows = Vec::new();
    for (i, point_id) in input.point_ids.iter().enumerate() {
        let row = get_point(tx, point_id)?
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
        if !is_open(&row.point.state) {
            return Err(closed(format!("判断点 {point_id} 已结项，不能分组。")));
        }
        if delivery_is_superseded(tx, &row.point.delivery_id)? {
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

    Ok(rows)
}
