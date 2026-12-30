//! 选段、移除与预览。旧引用始终指向原版本。
use super::access::{require_source_owner, AccessTarget};
use super::catalog::{fetch_material, fetch_reference, fetch_source, fetch_version_row};
use super::events::emit_event;
use super::requests::{
    decode_result, encode_result, frozen_value, load_request, peek_request_actor,
    request_identity_check,
};
use super::selection::{normalize_selection, slice_utf16, Selection};
use super::{begin, check_id, check_revision, db_err};
use crate::materials::{
    conflict, invalid, stale, store, Excerpt, Failure, MaterialsDomain, PortResult, PreviewOutcome,
    ReferenceView, StaleNotice, DIRECTION_BACKWARD, DIRECTION_FORWARD, KIND_BINARY, KIND_TEXT,
    STATE_AVAILABLE, STATE_REMOVED, STATE_REVOKED, STATE_SELECTED,
};
use handoff::api::files::{PreviewReference, Reference, RemoveReference, SelectReference};
use rusqlite::params;
use serde_json::json;

impl MaterialsDomain<'_> {
    pub fn select_reference(&self, req: &SelectReference) -> PortResult<ReferenceView> {
        let request_id = check_id(&req.request_id, "requestId")?;
        let material_id = check_id(&req.material_id, "materialId")?;
        let version_id = check_id(&req.version_id, "versionId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        if req.start.is_some() != req.end.is_some() {
            return invalid("start 与 end 必须同有同无");
        }
        let frozen = frozen_value(req)?;
        let account_id = self.authorize(
            "SelectReference",
            "write",
            AccessTarget {
                object_id: Some(&material_id),
                ..Default::default()
            },
        )?;
        if let Some(actor) = peek_request_actor(self.db, &request_id)? {
            if actor != self.actor {
                return conflict(format!("requestId {request_id} 属于其他主体"));
            }
        }
        let tx = begin(self.db)?;
        request_identity_check(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "SelectReference",
            &frozen,
        )?;
        let material = fetch_material(&tx, &material_id)?
            .ok_or_else(|| Failure::Missing("材料不存在".into()))?;
        require_source_owner(&tx, &material.source_id, &self.actor, &account_id)?;
        let source = fetch_source(&tx, &material.source_id)?
            .ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        if source.state == STATE_REVOKED {
            return Err(Failure::Revoked);
        }
        if material.revision != req.expected_revision {
            return stale("材料修订已变化");
        }
        if source.state != STATE_AVAILABLE {
            return Err(Failure::Unavailable("来源当前不可核实".into()));
        }
        if material.version_id.as_deref() != Some(version_id.as_str()) {
            return stale("指定版本不是材料当前版本，需重定位");
        }
        let row = fetch_version_row(&tx, &version_id)?
            .ok_or_else(|| Failure::Missing("版本不存在".into()))?;
        if row.version.material_id != material.id {
            return Err(Failure::Missing("版本不属于该材料".into()));
        }
        let Selection {
            start,
            end,
            direction,
        } = normalize_selection(req, &row)?;
        // 旧回执只证明曾选过。当前版本、范围和引用仍然一致时才能复用。
        if let Some(json) = load_request(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "SelectReference",
            &frozen,
        )? {
            let view: ReferenceView = decode_result(&json)?;
            let Some((current, saved_direction)) = fetch_reference(&tx, &view.reference.id)? else {
                return stale("引用已失效");
            };
            if current != view.reference
                || current.state != STATE_SELECTED
                || current.source_id != material.source_id
                || current.material_id != material_id
                || current.version_id != version_id
                || (current.start, current.end) != (start, end)
                || saved_direction != direction
                || view.direction != direction
            {
                return stale("引用已移除或选区已变化");
            }
            return Ok(view);
        }
        let ref_id = store::next_id(&tx, "reference").map_err(db_err)?;
        tx.execute(
            "INSERT INTO files_references(id,source_id,material_id,version_id,start,end,
                direction,revision,state)
             VALUES(?1,?2,?3,?4,?5,?6,?7,1,?8)",
            params![
                ref_id,
                material.source_id,
                material.id,
                version_id,
                start,
                end,
                direction,
                STATE_SELECTED
            ],
        )
        .map_err(db_err)?;
        emit_event(
            &tx,
            "ReferenceChanged",
            &ref_id,
            1,
            json!({
                "referenceId": ref_id,
                "revision": 1,
                "state": STATE_SELECTED,
                "at": store::rfc3339(store::now_epoch()),
            }),
        )?;
        let view = ReferenceView {
            reference: Reference {
                id: ref_id,
                source_id: material.source_id,
                material_id: material.id,
                version_id,
                start,
                end,
                revision: 1,
                state: STATE_SELECTED.to_string(),
            },
            direction,
        };
        tx.execute(
            "INSERT INTO files_requests(request_id,actor,account_id,action,frozen,result)
             VALUES(?1,?2,?3,'SelectReference',?4,?5)",
            params![
                request_id,
                self.actor,
                account_id,
                frozen.to_string(),
                encode_result(&Ok(view.clone()))
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(view)
    }

    // ---- RemoveReference (write) -------------------------------------

    pub fn remove_reference(&self, req: &RemoveReference) -> PortResult<ReferenceView> {
        let request_id = check_id(&req.request_id, "requestId")?;
        let reference_id = check_id(&req.reference_id, "referenceId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        let frozen = frozen_value(req)?;
        let account_id = self.authorize(
            "RemoveReference",
            "write",
            AccessTarget {
                object_id: Some(&reference_id),
                ..Default::default()
            },
        )?;
        if let Some(actor) = peek_request_actor(self.db, &request_id)? {
            if actor != self.actor {
                return conflict(format!("requestId {request_id} 属于其他主体"));
            }
        }
        let tx = begin(self.db)?;
        request_identity_check(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "RemoveReference",
            &frozen,
        )?;
        let (reference, direction) = fetch_reference(&tx, &reference_id)?
            .ok_or_else(|| Failure::Missing("引用不存在".into()))?;
        require_source_owner(&tx, &reference.source_id, &self.actor, &account_id)?;
        let source = fetch_source(&tx, &reference.source_id)?
            .ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        if source.state == STATE_REVOKED {
            return Err(Failure::Revoked);
        }
        if let Some(json) = load_request(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "RemoveReference",
            &frozen,
        )? {
            return decode_result(&json);
        }
        if reference.revision != req.expected_revision {
            return stale("引用修订已变化");
        }
        if reference.state != STATE_SELECTED {
            return stale("引用已移除");
        }
        let revision = reference.revision + 1;
        tx.execute(
            "UPDATE files_references SET state=?1,revision=?2 WHERE id=?3",
            params![STATE_REMOVED, revision, reference.id],
        )
        .map_err(db_err)?;
        emit_event(
            &tx,
            "ReferenceChanged",
            &reference.id,
            revision,
            json!({
                "referenceId": reference.id,
                "revision": revision,
                "state": STATE_REMOVED,
                "at": store::rfc3339(store::now_epoch()),
            }),
        )?;
        let view = ReferenceView {
            reference: Reference {
                revision,
                state: STATE_REMOVED.to_string(),
                ..reference
            },
            direction,
        };
        tx.execute(
            "INSERT INTO files_requests(request_id,actor,account_id,action,frozen,result)
             VALUES(?1,?2,?3,'RemoveReference',?4,?5)",
            params![
                request_id,
                self.actor,
                account_id,
                frozen.to_string(),
                encode_result(&Ok(view.clone()))
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(view)
    }

    // ---- PreviewReference (read) -------------------------------------

    pub fn preview_reference(&self, req: &PreviewReference) -> PortResult<PreviewOutcome> {
        let reference_id = check_id(&req.reference_id, "referenceId")?;
        let destination_id = req
            .destination_id
            .as_deref()
            .map(|dest| check_id(dest, "destinationId"))
            .transpose()?;
        let account_id = self.authorize(
            "PreviewReference",
            "read",
            AccessTarget {
                object_id: Some(&reference_id),
                destination_id: destination_id.as_deref(),
                ..Default::default()
            },
        )?;
        let Some((reference, direction)) = fetch_reference(self.db, &reference_id)? else {
            return Ok(PreviewOutcome::Missing("引用不存在".into()));
        };
        let Some(source) = fetch_source(self.db, &reference.source_id)? else {
            return Ok(PreviewOutcome::Missing("来源不存在".into()));
        };
        require_source_owner(self.db, &source.id, &self.actor, &account_id)?;
        if source.state == STATE_REVOKED {
            return Ok(PreviewOutcome::Revoked(
                "来源已撤回，仅保留出处与撤回原因".into(),
            ));
        }
        if source.state != STATE_AVAILABLE {
            return Err(Failure::Unavailable("来源当前不可核实".into()));
        }
        let Some(material) = fetch_material(self.db, &reference.material_id)? else {
            return Ok(PreviewOutcome::Missing("材料不存在".into()));
        };
        if material.source_id != source.id {
            return Err(Failure::Denied);
        }
        if reference.state != STATE_SELECTED {
            return Ok(PreviewOutcome::Missing("引用已移除".into()));
        }
        if material.version_id.as_deref() != Some(reference.version_id.as_str()) {
            return Ok(PreviewOutcome::Stale(StaleNotice {
                reference,
                current_version_id: material.version_id,
                relocate: false,
                reason: "材料已换版，请重新定位".into(),
            }));
        }
        let Some(row) = fetch_version_row(self.db, &reference.version_id)? else {
            return Ok(PreviewOutcome::Missing("版本不存在".into()));
        };
        if row.version.material_id != material.id {
            return Err(Failure::Denied);
        }
        // 只有明确的整件选择能展示全文。缺一端、损坏的方向或范围都要重选。
        let (start, end) = (reference.start, reference.end);
        let content = row.content.filter(|text| !text.is_empty());
        let (text, withheld) = match (row.kind.as_str(), content, start, end, direction.as_str()) {
            (KIND_BINARY, None, None, None, DIRECTION_FORWARD) => (None, vec!["binary".into()]),
            (KIND_TEXT, None, ..) => return Ok(PreviewOutcome::Missing("内容未留存".into())),
            (KIND_TEXT, Some(body), None, None, DIRECTION_FORWARD) => (Some(body), vec![]),
            (KIND_TEXT, Some(body), Some(a), Some(b), DIRECTION_FORWARD | DIRECTION_BACKWARD) => {
                let Some(text) = slice_utf16(&body, a, b) else {
                    return Ok(PreviewOutcome::Missing("片段范围无效".into()));
                };
                let withheld = if text.len() < body.len() {
                    vec!["outside_selection".into()]
                } else {
                    vec![]
                };
                (Some(text), withheld)
            }
            _ => return Ok(PreviewOutcome::Missing("材料类型或选区无效".into())),
        };
        Ok(PreviewOutcome::Excerpt(Excerpt {
            version_id: reference.version_id.clone(),
            reference: ReferenceView {
                reference,
                direction,
            },
            destination_id,
            content_id: row.version.content_id,
            text,
            start,
            end,
            withheld,
        }))
    }
}
