//! 披露需独立许可。登记后交付，未知结果不得重发。
use super::access::{require_source_owner, AccessTarget};
use super::catalog::{fetch_material, fetch_reference, fetch_source, fetch_version_row};
use super::requests::{
    decode_result, encode_result, frozen_value, load_request, peek_request_actor,
    request_identity_check,
};
use super::selection::slice_utf16;
use super::{begin, check_id, check_revision, db_err};
use crate::materials::{
    conflict, stale, store, DiscloseOutcome, DisclosePort, DiscloseReply, DiscloseRequest,
    DiscloseVerdict, Failure, MaterialsDomain, PortResult, KIND_TEXT, STATE_AVAILABLE,
    STATE_REVOKED, STATE_SELECTED,
};
use handoff::api::files::{DiscloseReference, Reference};
use rusqlite::params;

impl MaterialsDomain<'_> {
    pub fn disclose_reference(
        &self,
        req: &DiscloseReference,
        port: &dyn DisclosePort,
    ) -> PortResult<DiscloseOutcome> {
        self.disclose_reference_with_binding(req, None, port)
    }

    pub(crate) fn disclose_reference_with_binding(
        &self,
        req: &DiscloseReference,
        binding: Option<&str>,
        port: &dyn DisclosePort,
    ) -> PortResult<DiscloseOutcome> {
        let request_id = check_id(&req.request_id, "requestId")?;
        let reference_id = check_id(&req.reference_id, "referenceId")?;
        let destination_id = check_id(&req.destination_id, "destinationId")?;
        let purpose_id = check_id(&req.purpose_id, "purposeId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        if let Some(run_id) = &req.run_id {
            check_id(run_id, "runId")?;
        }
        let mut frozen = frozen_value(req)?;
        // 普通请求保留原编码。项目输入与原参数共用请求号，身份检查和
        // 登记都比较完整输入，重放时不能省去绑定或替换项目、Bot 及版本。
        if let Some(input) = binding {
            if input.trim().is_empty() {
                return Err(Failure::Invalid("项目披露绑定为空".into()));
            }
            frozen["projectInput"] = input.into();
        }
        let account_id = self.authorize(
            "DiscloseReference",
            "disclose",
            AccessTarget {
                object_id: Some(&reference_id),
                destination_id: Some(&destination_id),
                purpose_id: Some(&purpose_id),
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
            "DiscloseReference",
            &frozen,
        )?;
        let (reference, _direction) = fetch_reference(&tx, &reference_id)?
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
            "DiscloseReference",
            &frozen,
        )? {
            let outcome: DiscloseOutcome = decode_result(&json)?;
            return Ok(outcome);
        }
        if reference.revision != req.expected_revision {
            return stale("引用修订已变化");
        }
        if reference.state != STATE_SELECTED {
            return Err(Failure::Missing("引用已移除".into()));
        }
        if source.state != STATE_AVAILABLE {
            return Err(Failure::Unavailable("来源当前不可核实".into()));
        }
        // 同一引用的交付仍未核清时，换请求号或目的地也不能绕开原尝试。
        // 与登记共用 Immediate 事务，避免两个写者同时通过。
        let unresolved: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM files_disclosures
             WHERE reference_id=?1 AND state IN ('pending','unknown'))",
                [&reference.id],
                |row| row.get(0),
            )
            .map_err(db_err)?;
        if unresolved {
            return Err(Failure::Busy("该引用仍有待核对的披露".into()));
        }
        let (content_id, text) = disclosure_excerpt(&tx, &reference)?;
        let request = DiscloseRequest {
            actor: self.actor.clone(),
            reference_id: reference.id.clone(),
            destination_id: destination_id.clone(),
            purpose_id: purpose_id.clone(),
            run_id: req.run_id.clone(),
            version_id: reference.version_id.clone(),
            content_id,
            text,
        };
        match port.authorize(&request) {
            DiscloseVerdict::Approved => {}
            DiscloseVerdict::Denied => return Err(Failure::Denied),
            DiscloseVerdict::Expired => return Err(Failure::Expired),
            DiscloseVerdict::PurposeChanged => {
                return Err(Failure::Range("目的已改变，需重新批准".into()))
            }
        }
        // 持久登记尝试与请求号（result 空串 = 在途）后才交付一次。
        let disclosure_id = store::next_id(&tx, "disclosure").map_err(db_err)?;
        let now = store::rfc3339(store::now_epoch());
        tx.execute(
            "INSERT INTO files_disclosures(id,reference_id,reference_revision,destination_id,
                purpose_id,run_id,state,receipt,at)
             VALUES(?1,?2,?3,?4,?5,?6,'pending',NULL,?7)",
            params![
                disclosure_id,
                reference.id,
                reference.revision,
                destination_id,
                purpose_id,
                req.run_id,
                now
            ],
        )
        .map_err(db_err)?;
        tx.execute(
            "INSERT INTO files_requests(request_id,actor,account_id,action,frozen,result)
             VALUES(?1,?2,?3,'DiscloseReference',?4,'')",
            params![request_id, self.actor, account_id, frozen.to_string()],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;

        let (state, result) = match port.deliver(&request) {
            Ok(DiscloseReply::Delivered { receipt }) if !receipt.trim().is_empty() => (
                "delivered",
                Ok(DiscloseOutcome {
                    disclosure_id: disclosure_id.clone(),
                    reference_id: request.reference_id,
                    destination_id: request.destination_id,
                    run_id: request.run_id,
                    receipt,
                }),
            ),
            // 没有可核对的回执，包括端口以错误返回的 Unknown，均保留占用。
            Ok(DiscloseReply::Delivered { .. } | DiscloseReply::Unknown)
            | Err(Failure::Unknown) => ("unknown", Err(Failure::Unknown)),
            Ok(DiscloseReply::Revoked) => ("revoked", Err(Failure::Revoked)),
            Err(error) => ("failed", Err(error)),
        };
        let tx = begin(self.db)?;
        let receipt = result.as_ref().ok().map(|out| out.receipt.as_str());
        let attempts = tx
            .execute(
                "UPDATE files_disclosures SET state=?1,receipt=?2 WHERE id=?3 AND state='pending'",
                params![state, receipt, disclosure_id],
            )
            .map_err(db_err)?;
        let requests = tx
            .execute(
                "UPDATE files_requests SET result=?1
             WHERE request_id=?2 AND actor=?3 AND account_id=?4 AND result=''",
                params![encode_result(&result), request_id, self.actor, account_id],
            )
            .map_err(db_err)?;
        if attempts != 1 || requests != 1 {
            return Err(Failure::Unknown);
        }
        tx.commit().map_err(db_err)?;
        result
    }
}

/// 先核对来源、材料和当前版本，再将实际片段交给独立的许可端口。
fn disclosure_excerpt(
    db: &rusqlite::Connection,
    reference: &Reference,
) -> PortResult<(String, String)> {
    let material = fetch_material(db, &reference.material_id)?
        .ok_or_else(|| Failure::Missing("材料不存在".into()))?;
    if material.source_id != reference.source_id {
        return Err(Failure::Range("引用与材料来源不符".into()));
    }
    if material.version_id.as_deref() != Some(reference.version_id.as_str()) {
        return stale("材料已换版，请重新定位后再披露");
    }
    let row = fetch_version_row(db, &reference.version_id)?
        .ok_or_else(|| Failure::Missing("版本不存在".into()))?;
    if row.version.material_id != material.id {
        return Err(Failure::Range("版本不属于该材料".into()));
    }
    if row.kind != KIND_TEXT {
        return Err(Failure::Range("二进制内容不能按文本披露".into()));
    }
    let content = row
        .content
        .ok_or_else(|| Failure::Missing("内容未留存".into()))?;
    let text = match (reference.start, reference.end) {
        (None, None) if !content.is_empty() => content,
        (Some(a), Some(b)) if a < b => {
            slice_utf16(&content, a, b).ok_or_else(|| Failure::Range("片段范围无效".into()))?
        }
        _ => return Err(Failure::Range("片段端点不完整或为空".into())),
    };
    Ok((row.version.content_id, text))
}
