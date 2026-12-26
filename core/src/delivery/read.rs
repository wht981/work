use super::decision::allowed_actions;
use super::errors::{internal, invalid};
use super::rows::{
    current_version_of, decisions_of_point, delivery_is_superseded, get_decision, get_delivery,
    get_report, points_of_delivery, valid_evidence_of_delivery, POINT_COLS,
};
use super::{dedup_ids, Access, DeliveryApi, DeliverySnapshot, DeliveryView, Grant, PointView};
use handoff::api::delivery::ReadDeliveries;
use handoff::api::ApiError;
use rusqlite::{Connection, Transaction};

impl DeliveryApi {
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
            deliveries.push(view(&tx, id, can_decide, input.include_history)?);
        }
        tx.commit().map_err(internal)?;
        Ok(DeliverySnapshot {
            deliveries,
            next_after,
        })
    }
}

fn view(
    tx: &Transaction,
    id: &str,
    can_decide: bool,
    include_history: bool,
) -> Result<DeliveryView, ApiError> {
    let delivery = get_delivery(tx, id)?.ok_or_else(|| internal("delivery lost"))?;
    let delivery_superseded = delivery_is_superseded(tx, id)?;
    let mut reports_missing = false;
    for report_id in &delivery.report_ids {
        match get_report(tx, report_id)? {
            Some(report) if report.state == "available" => {}
            _ => reports_missing = true,
        }
    }
    let evidence = valid_evidence_of_delivery(tx, id)?;
    let mut views = Vec::new();
    for row in points_of_delivery(tx, id)? {
        let point = row.point;
        let current_decision = match &point.decision_id {
            Some(decision_id) => get_decision(tx, decision_id)?,
            None => None,
        };
        let current = current_version_of(tx, &point.target_id)?;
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
                match get_report(tx, &ev.evidence.report_id)? {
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
    let history = if include_history {
        let mut all = Vec::new();
        for row in points_of_delivery(tx, id)? {
            all.extend(decisions_of_point(tx, &row.point.id)?);
        }
        Some(all)
    } else {
        None
    };
    Ok(DeliveryView {
        delivery,
        points: views,
        evidence: evidence.into_iter().map(|e| e.evidence).collect(),
        history,
    })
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
