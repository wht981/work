use super::errors::{clarify, internal, invalid, revision_conflict, unavailable};
use super::journal::{emit, next_id, point_changed, Request};
use super::rows::{get_artifact, get_artifact_version, get_delivery, get_point, get_report};
use super::{dedup_ids, Access, Clock, DeliveryApi, DeliveryEvent, RegisterDeliveryOutcome};
use handoff::api::delivery::{DeliveryChanged, RegisterDelivery};
use handoff::api::ApiError;
use rusqlite::{params, Connection, OptionalExtension, Transaction};

impl DeliveryApi {
    pub fn register_delivery(
        &self,
        db: &mut Connection,
        access: &Access,
        clock: &dyn Clock,
        input: &RegisterDelivery,
    ) -> Result<RegisterDeliveryOutcome, ApiError> {
        access.write.require("登记")?;
        let request = Request::freeze(
            &input.request_id,
            "RegisterDelivery",
            &access.actor_id,
            input,
        )?;
        if input.report_ids.is_empty() {
            return Err(invalid("交付至少需要一份已核实报告。"));
        }
        if input.recipient_id.trim().is_empty() || input.criteria.trim().is_empty() {
            return Err(invalid("收件人与交还条件均不能为空。"));
        }
        if input.supersedes_id.is_some() && input.expected_revision.is_none() {
            return Err(invalid("替代交付必须同时给出旧交付的预期修订。"));
        }

        request.run(db, |tx| {
            let manifest = Manifest::resolve(tx, input)?;
            manifest.register(tx, clock, input)
        })
    }
}

struct Manifest {
    report_ids: Vec<String>,
    av_ids: Vec<String>,
    targets: Vec<(String, String)>,
    version: String,
}

impl Manifest {
    fn resolve(tx: &Transaction, input: &RegisterDelivery) -> Result<Self, ApiError> {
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

        Ok(Self {
            report_ids,
            av_ids,
            targets,
            version,
        })
    }

    fn register(
        self,
        tx: &Transaction,
        clock: &dyn Clock,
        input: &RegisterDelivery,
    ) -> Result<RegisterDeliveryOutcome, ApiError> {
        let Self {
            report_ids,
            av_ids,
            targets,
            version,
        } = self;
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
            let required = criterion_method(tx, target_id, &input.criteria)?;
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
            events.push(point_changed(tx, clock, point, &at)?);
        }
        let delivery = get_delivery(tx, &delivery_id)?.ok_or_else(|| internal("delivery lost"))?;
        Ok(RegisterDeliveryOutcome {
            delivery,
            points,
            events,
        })
    }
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
