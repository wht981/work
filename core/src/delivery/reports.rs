//! Source loss changes visibility and revisions, retaining recorded decisions.
use super::errors::{internal, invalid, revision_conflict, unavailable};
use super::journal::{advance_delivery, emit, point_changed, Request};
use super::rows::{
    get_decision, get_delivery, get_evidence, get_point, get_report, points_of_delivery,
};
use super::{Access, Clock, DeliveryApi, DeliveryEvent, MarkReportOutcome};
use handoff::api::delivery::{EvidenceChanged, MarkReportUnavailable};
use handoff::api::ApiError;
use rusqlite::{params, Connection, Transaction};

impl DeliveryApi {
    pub fn mark_report_unavailable(
        &self,
        db: &mut Connection,
        access: &Access,
        clock: &dyn Clock,
        input: &MarkReportUnavailable,
    ) -> Result<MarkReportOutcome, ApiError> {
        access.write.require("标记")?;
        let request = Request::freeze(
            &input.request_id,
            "MarkReportUnavailable",
            &access.actor_id,
            input,
        )?;
        if input.state != "missing" && input.state != "withdrawn" {
            return Err(invalid("只允许标记缺失或撤回。"));
        }

        request.run(db, |tx| {
            let report = get_report(tx, &input.report_id)?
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
                return Ok(MarkReportOutcome {
                    report,
                    affected_deliveries: Vec::new(),
                    events: Vec::new(),
                });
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
            let affected = affected_deliveries(tx, &input.report_id)?;
            let at = clock.now();
            let mut events = Vec::new();
            for delivery_id in &affected {
                advance_delivery(tx, delivery_id)?;
                let delivery =
                    get_delivery(tx, delivery_id)?.ok_or_else(|| internal("delivery lost"))?;

                let touched = touched_points(tx, delivery_id, &input.report_id)?;
                for point_id in &touched {
                    tx.execute(
                        "UPDATE dapi_points SET revision=revision+1 WHERE id=?1",
                        [point_id],
                    )
                    .map_err(internal)?;
                    let point = get_point(tx, point_id)?.ok_or_else(|| internal("point lost"))?;

                    events.push(point_changed(tx, clock, &point.point, &at)?);
                }
                events.push(emit(
                    tx,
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
            let report =
                get_report(tx, &input.report_id)?.ok_or_else(|| internal("report lost"))?;

            Ok(MarkReportOutcome {
                report,
                affected_deliveries: affected,
                events,
            })
        })
    }
}

fn affected_deliveries(tx: &Transaction, report_id: &str) -> Result<Vec<String>, ApiError> {
    let mut affected: Vec<String> = {
        let mut stmt = tx
            .prepare("SELECT DISTINCT delivery_id FROM dapi_evidence WHERE report_id=?1")
            .map_err(internal)?;
        let rows = stmt
            .query_map([report_id], |r| r.get(0))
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
            if ids.iter().any(|id| id == report_id) && !affected.contains(&id) {
                affected.push(id);
            }
        }
    }
    affected.sort();

    Ok(affected)
}

fn touched_points(
    tx: &Transaction,
    delivery_id: &str,
    report_id: &str,
) -> Result<Vec<String>, ApiError> {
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
            .query_map(params![delivery_id, report_id], |r| r.get(0))
            .map_err(internal)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(internal)?
    };
    for row in points_of_delivery(tx, delivery_id)? {
        if touched.contains(&row.point.id) {
            continue;
        }
        let Some(decision_id) = &row.point.decision_id else {
            continue;
        };
        let Some(decision) = get_decision(tx, decision_id)? else {
            continue;
        };
        let mut uses = false;
        for ev_id in &decision.evidence_ids {
            if let Some(ev) = get_evidence(tx, ev_id)? {
                uses |= ev.evidence.report_id == report_id;
            }
        }
        if uses {
            touched.push(row.point.id);
        }
    }
    touched.sort();
    Ok(touched)
}
