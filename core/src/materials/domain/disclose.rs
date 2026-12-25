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
    DiscloseVerdict, Failure, MaterialsDomain, PortResult, KIND_TEXT, STATE_REVOKED,
    STATE_SELECTED, STATE_UNAVAILABLE,
};
use handoff::api::files::DiscloseReference;
use rusqlite::params;

impl MaterialsDomain<'_> {
    pub fn disclose_reference(
        &self,
        req: &DiscloseReference,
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
        let frozen = frozen_value(req)?;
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
        if source.state == STATE_UNAVAILABLE {
            return Err(Failure::Unavailable("来源当前不可核实".into()));
        }
        let material = fetch_material(&tx, &reference.material_id)?
            .ok_or_else(|| Failure::Missing("材料不存在".into()))?;
        if material.version_id.as_deref() != Some(reference.version_id.as_str()) {
            return stale("材料已换版，请重新定位后再披露");
        }
        let row = fetch_version_row(&tx, &reference.version_id)?
            .ok_or_else(|| Failure::Missing("版本不存在".into()))?;
        let content = row
            .content
            .as_deref()
            .ok_or_else(|| Failure::Missing("内容未留存".into()))?;
        if row.kind != KIND_TEXT {
            return Err(Failure::Range("二进制内容不能按文本披露".into()));
        }
        let text = match (reference.start, reference.end) {
            (Some(a), Some(b)) => {
                slice_utf16(content, a, b).ok_or_else(|| Failure::Range("片段范围无效".into()))?
            }
            _ => content.to_string(),
        };
        let request = DiscloseRequest {
            actor: self.actor.clone(),
            reference_id: reference.id.clone(),
            destination_id: destination_id.clone(),
            purpose_id: purpose_id.clone(),
            run_id: req.run_id.clone(),
            version_id: reference.version_id.clone(),
            content_id: row.version.content_id.clone(),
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

        let result: PortResult<DiscloseOutcome> = match port.deliver(&request) {
            Ok(DiscloseReply::Delivered { receipt }) => {
                let outcome = DiscloseOutcome {
                    disclosure_id: disclosure_id.clone(),
                    reference_id: reference.id.clone(),
                    destination_id: destination_id.clone(),
                    run_id: request.run_id.clone(),
                    receipt: receipt.clone(),
                };
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_disclosures SET state='delivered',receipt=?1 WHERE id=?2",
                    params![receipt, disclosure_id],
                )
                .map_err(db_err)?;
                tx.execute(
                    "UPDATE files_requests SET result=?1
                     WHERE request_id=?2 AND actor=?3 AND account_id=?4",
                    params![
                        encode_result(&Ok(outcome.clone())),
                        request_id,
                        self.actor,
                        account_id
                    ],
                )
                .map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                Ok(outcome)
            }
            Ok(DiscloseReply::Revoked) => {
                let outcome: PortResult<DiscloseOutcome> = Err(Failure::Revoked);
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_disclosures SET state='revoked' WHERE id=?1",
                    [&disclosure_id],
                )
                .map_err(db_err)?;
                tx.execute(
                    "UPDATE files_requests SET result=?1
                     WHERE request_id=?2 AND actor=?3 AND account_id=?4",
                    params![encode_result(&outcome), request_id, self.actor, account_id],
                )
                .map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                outcome
            }
            Ok(DiscloseReply::Unknown) => {
                let outcome: PortResult<DiscloseOutcome> = Err(Failure::Unknown);
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_disclosures SET state='unknown' WHERE id=?1",
                    [&disclosure_id],
                )
                .map_err(db_err)?;
                tx.execute(
                    "UPDATE files_requests SET result=?1
                     WHERE request_id=?2 AND actor=?3 AND account_id=?4",
                    params![encode_result(&outcome), request_id, self.actor, account_id],
                )
                .map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                outcome
            }
            Err(e) => {
                let outcome: PortResult<DiscloseOutcome> = Err(e);
                let tx = begin(self.db)?;
                tx.execute(
                    "UPDATE files_disclosures SET state='failed' WHERE id=?1",
                    [&disclosure_id],
                )
                .map_err(db_err)?;
                tx.execute(
                    "UPDATE files_requests SET result=?1
                     WHERE request_id=?2 AND actor=?3 AND account_id=?4",
                    params![encode_result(&outcome), request_id, self.actor, account_id],
                )
                .map_err(db_err)?;
                tx.commit().map_err(db_err)?;
                outcome
            }
        };
        result
    }
}
