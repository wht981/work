use super::super::{
    envelope::NormalizedEnvelope, ports::default_audience, reset, store, DResult, Failure,
    LinkFact, LinkReadRequest, PairRead, RowFact, RowsRead, SnapshotReadPort, SourceReadRequest,
};
use serde_json::Value;
pub(super) struct Snapshot {
    pub rows: Vec<RowFact>,
    pub link: Option<LinkSet>,
}

pub(super) struct LinkSet {
    pub base: String,
    pub revision: i64,
}

pub(super) fn read(snapshots: &dyn SnapshotReadPort, n: &NormalizedEnvelope) -> DResult<Snapshot> {
    if n.kind == "TaskLinkChanged" {
        // 事件缺 linked/mark 绝不推断解绑；只用于定位与版本核对。
        let task_id = require_str(&n.payload, "taskId")?;
        let target_kind = require_str(&n.payload, "targetKind")?;
        let target_id = require_str(&n.payload, "targetId")?;
        let _linked = opt_bool(&n.payload, "linked")?;
        let _mark = opt_str(&n.payload, "mark")?;
        let _change_id = opt_str(&n.payload, "changeId")?;
        let req = LinkReadRequest {
            archive: n.archive.clone(),
            source: n.source.clone(),
            account: n.account.clone(),
            task_id,
            target_kind,
            target_id,
            min_revision: n.revision,
        };
        let base = link_key(&req.task_id, &req.target_kind, &req.target_id);

        let (rows, revision) = match snapshots.read_link_pair(&req) {
            PairRead::Present(fact) => {
                let mut anchors: Vec<String> = fact
                    .anchor_ids
                    .iter()
                    .filter(|a| store::non_empty(a))
                    .cloned()
                    .collect();
                anchors.sort();
                anchors.dedup();
                let mut out_rows = Vec::with_capacity(anchors.len());
                for anchor in &anchors {
                    out_rows.push(link_fact_row(&req, &fact, anchor)?);
                }

                (out_rows, fact.revision)
            }
            PairRead::ConfirmedAbsent { revision } => {
                if revision < n.revision {
                    return Err(reset("关联快照过期"));
                }

                (Vec::new(), revision)
            }
            PairRead::Missing => return Err(reset("关联快照缺端")),
            PairRead::Incomplete(detail) => return Err(reset(format!("关联快照不完整：{detail}"))),
            PairRead::Stale { revision } => {
                return Err(reset(format!("关联快照过期（修订 {revision}）")))
            }
            PairRead::WrongPair => return Err(reset("关联端对快照不匹配")),
            PairRead::Unavailable(detail) => return Err(Failure::Unavailable(detail)),
            PairRead::Unsupported(detail) => return Err(Failure::Unsupported(detail)),
        };
        return Ok(Snapshot {
            rows,
            link: Some(LinkSet { base, revision }),
        });
    }
    let req = SourceReadRequest {
        archive: n.archive.clone(),
        source: n.source.clone(),
        account: n.account.clone(),
        kind: n.kind.clone(),
        event_id: n.event_id.clone(),
        revision: n.revision,
        payload: n.payload.clone(),
    };

    let rows = match snapshots.read_rows(&req) {
        RowsRead::Rows(rows) => {
            if rows.is_empty() {
                return Err(reset("快照缺失"));
            }

            if !rows.iter().all(RowFact::complete) {
                return Err(reset("快照不完整"));
            }
            rows
        }
        RowsRead::Unavailable(detail) => return Err(Failure::Unavailable(detail)),
        RowsRead::Unsupported(detail) => return Err(Failure::Unsupported(detail)),
    };
    Ok(Snapshot { rows, link: None })
}
pub(crate) fn link_key(task_id: &str, target_kind: &str, target_id: &str) -> String {
    format!("TaskLink|{task_id}|{target_kind}|{target_id}")
}

/// Constant per-anchor TaskLink projection row key, independent of how many
/// project anchors the task currently has.
pub(crate) fn link_anchor_row_key(base: &str, anchor: &str) -> String {
    format!("{base}@{anchor}")
}

fn link_fact_row(req: &LinkReadRequest, fact: &LinkFact, anchor: &str) -> DResult<RowFact> {
    if fact.task_id != req.task_id
        || fact.target_kind != req.target_kind
        || fact.target_id != req.target_id
    {
        return Err(reset("关联端对快照不匹配"));
    }
    if fact.revision < req.min_revision {
        return Err(reset("关联快照过期"));
    }
    if fact.mark != "related" && fact.mark != "assigned" {
        return Err(Failure::Unsupported(format!(
            "不可解释的负责标记 {}",
            fact.mark
        )));
    }
    if !store::non_empty(&fact.updated_at) {
        return Err(reset("关联快照不完整：缺少更新时间"));
    }
    let base = link_key(&req.task_id, &req.target_kind, &req.target_id);
    Ok(RowFact {
        row_id: link_anchor_row_key(&base, anchor),
        source_kind: "TaskLink".to_string(),
        source_id: base.clone(),
        revision: fact.revision,
        source_revision: fact.revision,
        updated_at: Some(fact.updated_at.clone()),
        summary: fact.mark.clone(),
        provenance: if fact.provenance.is_empty() {
            vec![base]
        } else {
            fact.provenance.clone()
        },
        gaps: vec![],
        allowed: vec!["open".to_string()],
        version: None,
        deleted: false,
        summary_visible: true,
        audience: default_audience(),
        modes: vec!["links".to_string()],
        due_day: None,
        anchor_id: Some(anchor.to_string()),
        scope_id: fact.scope_id.clone(),
    })
}

fn require_str(payload: &Value, field: &str) -> DResult<String> {
    payload
        .get(field)
        .and_then(Value::as_str)
        .filter(|v| store::non_empty(v))
        .map(str::to_string)
        .ok_or_else(|| Failure::Unsupported(format!("缺少或非法字段 {field}")))
}

fn opt_str(payload: &Value, field: &str) -> DResult<Option<String>> {
    match payload.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(v)) => Ok(Some(v.clone())),
        Some(_) => Err(Failure::Unsupported(format!("字段 {field} 类型非法"))),
    }
}

fn opt_bool(payload: &Value, field: &str) -> DResult<Option<bool>> {
    match payload.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(v)) => Ok(Some(*v)),
        Some(_) => Err(Failure::Unsupported(format!("字段 {field} 类型非法"))),
    }
}
