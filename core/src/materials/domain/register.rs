//! 在同一事务内核对手选快照，绑定来源、登记材料、版本和请求结果。
use super::access::{require_source_owner, AccessTarget};
use super::catalog::{fetch_material, fetch_material_by_object, fetch_source};
use super::events::emit_event;
use super::requests::{
    decode_result, encode_result, frozen_value, load_request, peek_request_actor,
};
use super::versions::{apply_observation, fresh_version_id, ObservationInput};
use super::{begin, check_id, check_revision, db_err};
use crate::materials::{
    conflict, invalid, stale, store, Failure, MaterialsDomain, ObserveVerdict, PortResult,
    RegisterOutcome, SelectionPort, SelectionSnapshot, KIND_BINARY, KIND_TEXT, STATE_AVAILABLE,
    STATE_REVOKED,
};
use handoff::api::files::{Material, MaterialVersion, RegisterMaterial, Source};
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::json;

impl MaterialsDomain<'_> {
    pub fn register_material(
        &self,
        req: &RegisterMaterial,
        selections: &dyn SelectionPort,
    ) -> PortResult<RegisterOutcome> {
        let request_id = check_id(&req.request_id, "requestId")?;
        let selection_id = check_id(&req.selection_id, "selectionId")?;
        if let Some(sid) = &req.source_id {
            check_id(sid, "sourceId")?;
        }
        if let Some(rev) = req.expected_revision {
            check_revision(rev, "expectedRevision")?;
        }
        let frozen = frozen_value(req)?;
        let account_id = self.authorize(
            "RegisterMaterial",
            "write",
            AccessTarget {
                source_id: req.source_id.as_deref().map(str::trim),
                object_id: Some(&selection_id),
                ..Default::default()
            },
        )?;
        if let Some(actor) = peek_request_actor(self.db, &request_id)? {
            if actor != self.actor {
                return conflict(format!("requestId {request_id} 属于其他主体"));
            }
        }
        let tx = begin(self.db)?;
        if let Some(json) = load_request(
            &tx,
            &self.actor,
            &account_id,
            &request_id,
            "RegisterMaterial",
            &frozen,
        )? {
            let mut out: RegisterOutcome = decode_result(&json)?;
            require_source_owner(&tx, &out.source.id, &self.actor, &account_id)?;
            if let Some(source) = fetch_source(&tx, &out.source.id)? {
                if source.state == STATE_REVOKED {
                    return Err(Failure::Revoked);
                }
            }
            out.replayed = true;
            out.changed = false;
            return Ok(out);
        }
        let snapshot = selections
            .resolve(&self.actor, &selection_id)
            .ok_or_else(|| Failure::Missing("selectionId 未登记快照".to_string()))?;
        for (value, field) in [
            (snapshot.origin_id.as_str(), "originId"),
            (snapshot.account_id.as_str(), "accountId"),
            (snapshot.root_id.as_str(), "rootId"),
            (snapshot.object_id.as_str(), "objectId"),
            (snapshot.content_id.as_str(), "contentId"),
            (snapshot.kind.as_str(), "kind"),
            (snapshot.observed_at.as_str(), "observedAt"),
        ] {
            if !store::non_empty(value) {
                return invalid(format!("快照 {field} 为空"));
            }
        }
        if let Some(host) = &snapshot.host_id {
            if !store::non_empty(host) {
                return invalid("快照 hostId 为空");
            }
        }
        if snapshot.seq < 1 {
            return invalid("快照 seq 必须为正整数");
        }
        let obs_kind = snapshot.kind.as_str();
        if !matches!(obs_kind, KIND_TEXT | KIND_BINARY) {
            return invalid("快照 kind 必须是 text 或 binary");
        }
        if obs_kind == KIND_BINARY && snapshot.content.is_some() {
            return invalid("二进制快照不保留文本内容");
        }
        let source = self.registration_source(&tx, req, &snapshot, &account_id)?;
        let obs = ObservationInput::from_selection(&snapshot)?;
        let (material, version, changed) =
            match fetch_material_by_object(&tx, &source.id, &snapshot.object_id)? {
                Some(existing) => {
                    let (verdict, version) = apply_observation(&tx, &existing, &obs)?;
                    if verdict == ObserveVerdict::Resync {
                        return stale("版本序号有缺口，需重新同步");
                    }
                    let material = fetch_material(&tx, &existing.id)?
                        .ok_or_else(|| Failure::Unavailable("材料记录缺失".into()))?;
                    (material, version, verdict != ObserveVerdict::Duplicate)
                }
                None => {
                    let material_id = store::next_id(&tx, "material").map_err(db_err)?;
                    let version_id = fresh_version_id(&tx)?;
                    tx.execute(
                        "INSERT INTO files_materials(id,source_id,object_id,revision,version_id,seq)
                         VALUES(?1,?2,?3,1,?4,?5)",
                        params![
                            material_id,
                            source.id,
                            snapshot.object_id,
                            version_id,
                            snapshot.seq
                        ],
                    )
                    .map_err(db_err)?;
                    tx.execute(
                        "INSERT INTO files_versions(id,material_id,seq,content_id,kind,content,
                            location_id,repository_id,commit_id,relative_id,observed_at)
                         VALUES(?1,?2,?3,?4,?5,?6,NULL,NULL,NULL,NULL,?7)",
                        params![
                            version_id,
                            material_id,
                            snapshot.seq,
                            snapshot.content_id,
                            snapshot.kind,
                            snapshot.content,
                            snapshot.observed_at
                        ],
                    )
                    .map_err(db_err)?;
                    emit_event(
                        &tx,
                        "MaterialVersionObserved",
                        &material_id,
                        1,
                        json!({
                            "materialId": material_id,
                            "versionId": version_id,
                            "revision": 1,
                            "at": store::rfc3339(store::now_epoch()),
                        }),
                    )?;
                    let material = Material {
                        id: material_id,
                        source_id: source.id.clone(),
                        object_id: snapshot.object_id.clone(),
                        revision: 1,
                        version_id: Some(version_id.clone()),
                    };
                    let version = MaterialVersion {
                        id: version_id,
                        material_id: material.id.clone(),
                        content_id: snapshot.content_id.clone(),
                        location_id: None,
                        repository_id: None,
                        commit_id: None,
                        relative_id: None,
                        observed_at: snapshot.observed_at.clone(),
                    };
                    (material, version, true)
                }
            };
        let outcome = RegisterOutcome {
            source,
            material,
            version,
            replayed: false,
            changed,
        };
        tx.execute(
            "INSERT INTO files_requests(request_id,actor,account_id,action,frozen,result)
             VALUES(?1,?2,?3,'RegisterMaterial',?4,?5)",
            params![
                request_id,
                self.actor,
                account_id,
                frozen.to_string(),
                encode_result(&Ok(outcome.clone()))
            ],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(outcome)
    }

    fn registration_source(
        &self,
        tx: &Transaction<'_>,
        req: &RegisterMaterial,
        snapshot: &SelectionSnapshot,
        account_id: &str,
    ) -> PortResult<Source> {
        // 来源：复用给定来源或按 origin/account/root/host 复用本主体已有来源；
        // 仍不存在则新建。新建不授予任何目录访问权限。
        let source = match &req.source_id {
            Some(raw) => {
                let sid = raw.trim();
                let source =
                    fetch_source(tx, sid)?.ok_or_else(|| Failure::Missing("来源不存在".into()))?;
                require_source_owner(tx, &source.id, &self.actor, account_id)?;
                if source.state == STATE_REVOKED {
                    return Err(Failure::Revoked);
                }
                let expected = req
                    .expected_revision
                    .ok_or_else(|| Failure::Missing("复用来源需给 expectedRevision".into()))?;
                if expected != source.revision {
                    return stale("来源修订已变化");
                }
                if source.origin_id != snapshot.origin_id
                    || source.account_id != snapshot.account_id
                    || source.root_id != snapshot.root_id
                {
                    return invalid("快照范围与给定来源不符");
                }
                if let (Some(a), Some(b)) = (&source.host_id, &snapshot.host_id) {
                    if a != b {
                        return invalid("快照主机与给定来源不符");
                    }
                }
                if source.host_id.is_some() && snapshot.host_id.is_none() {
                    return invalid("快照缺少来源主机");
                }
                source
            }
            None => {
                let host_param = snapshot.host_id.clone();
                let existing: Option<Source> = tx
                    .query_row(
                        "SELECT id,revision,origin_id,account_id,root_id,host_id,state,checked_at
                         FROM files_sources
                         WHERE origin_id=?1 AND account_id=?2 AND root_id=?3 AND host_id IS ?4
                           AND owner_actor=?5 AND owner_account=?6 AND state != 'revoked'
                         LIMIT 1",
                        params![
                            snapshot.origin_id,
                            snapshot.account_id,
                            snapshot.root_id,
                            host_param,
                            self.actor,
                            account_id
                        ],
                        |r| {
                            Ok(Source {
                                id: r.get(0)?,
                                revision: r.get(1)?,
                                origin_id: r.get(2)?,
                                account_id: r.get(3)?,
                                root_id: r.get(4)?,
                                host_id: r.get(5)?,
                                state: r.get(6)?,
                                checked_at: r.get(7)?,
                            })
                        },
                    )
                    .optional()
                    .map_err(db_err)?;
                if let Some(source) = existing {
                    if source.state == STATE_REVOKED {
                        return Err(Failure::Revoked);
                    }
                    if let Some(expected) = req.expected_revision {
                        if expected != source.revision {
                            return stale("来源修订已变化");
                        }
                    }
                    source
                } else {
                    if let Some(expected) = req.expected_revision {
                        if expected != 0 {
                            return stale("新来源 expectedRevision 应为空或 0");
                        }
                    }
                    let id = store::next_id(tx, "source").map_err(db_err)?;
                    let now = store::rfc3339(store::now_epoch());
                    tx.execute(
                        "INSERT INTO files_sources(id,revision,origin_id,account_id,root_id,
                            host_id,state,checked_at,owner_actor,owner_account)
                         VALUES(?1,1,?2,?3,?4,?5,?6,?7,?8,?9)",
                        params![
                            id,
                            snapshot.origin_id,
                            snapshot.account_id,
                            snapshot.root_id,
                            snapshot.host_id,
                            STATE_AVAILABLE,
                            now,
                            self.actor,
                            account_id
                        ],
                    )
                    .map_err(db_err)?;
                    emit_event(
                        tx,
                        "SourceChanged",
                        &id,
                        1,
                        json!({
                            "sourceId": id,
                            "revision": 1,
                            "state": STATE_AVAILABLE,
                            "at": now,
                        }),
                    )?;
                    Source {
                        id,
                        revision: 1,
                        origin_id: snapshot.origin_id.clone(),
                        account_id: snapshot.account_id.clone(),
                        root_id: snapshot.root_id.clone(),
                        host_id: snapshot.host_id.clone(),
                        state: STATE_AVAILABLE.to_string(),
                        checked_at: now,
                    }
                }
            }
        };

        Ok(source)
    }
}
