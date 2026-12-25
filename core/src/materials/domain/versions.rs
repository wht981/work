//! 不可变版本观测、序号裁决和事件写入。登记手选材料时沿用调用方事务。
use super::access::{require_source_owner, AccessTarget};
use super::catalog::{
    fetch_material, fetch_material_seq, fetch_source, fetch_version, fetch_version_row,
};
use super::events::emit_event;
use super::{begin, check_id, db_err};
use crate::materials::{
    invalid, store, Failure, MaterialsDomain, ObserveVerdict, PortResult, SelectionSnapshot,
    VersionObservation, KIND_BINARY, KIND_TEXT, STATE_REVOKED,
};
use handoff::api::files::{Material, MaterialVersion};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;

pub(super) struct ObservationInput<'a> {
    version_id: Option<&'a str>,
    content_id: &'a str,
    kind: &'a str,
    content: Option<&'a str>,
    seq: i64,
    observed_at: &'a str,
    location_id: Option<&'a str>,
    repository_id: Option<&'a str>,
    commit_id: Option<&'a str>,
    relative_id: Option<&'a str>,
}

fn validate_observation(obs: &ObservationInput<'_>) -> PortResult<()> {
    if !store::non_empty(obs.content_id) {
        return invalid("contentId 为空");
    }
    if !matches!(obs.kind, KIND_TEXT | KIND_BINARY) {
        return invalid("kind 必须是 text 或 binary");
    }
    if !store::non_empty(obs.observed_at) {
        return invalid("observedAt 为空");
    }
    if obs.seq < 1 {
        return invalid("seq 必须为正整数");
    }
    if obs.kind == KIND_BINARY && obs.content.is_some() {
        return invalid("二进制不保留文本内容");
    }
    Ok(())
}

/// 应用一条不可变版本观测：同序号同内容为 Duplicate；同序号异内容
/// 隔离为 Conflict 不覆盖；下一序号 Updated 并前移指针；迟到旧序号
/// Historical 归原版登记不前移；序号有缺口 Resync 不应用。
pub(super) fn apply_observation(
    tx: &Connection,
    material: &Material,
    obs: &ObservationInput<'_>,
) -> PortResult<(ObserveVerdict, MaterialVersion)> {
    validate_observation(obs)?;
    let current_seq = fetch_material_seq(tx, &material.id)?;
    let existing_at_seq: Option<(String, String)> = tx
        .query_row(
            "SELECT id,content_id FROM files_versions WHERE material_id=?1 AND seq=?2 LIMIT 1",
            params![material.id, obs.seq],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db_err)?;
    if let Some((version_id, content_id)) = existing_at_seq {
        let row = fetch_version_row(tx, &version_id)?
            .ok_or_else(|| Failure::Unavailable("版本记录缺失".into()))?;
        if content_id == obs.content_id {
            return Ok((ObserveVerdict::Duplicate, row.version));
        }
        return Err(Failure::Conflict(format!(
            "材料 {} 序号 {} 已有不同内容",
            material.id, obs.seq
        )));
    }
    if let Some(explicit) = obs.version_id {
        if !store::non_empty(explicit) {
            return invalid("versionId 为空");
        }
        if let Some(existing) = fetch_version_row(tx, explicit)? {
            if existing.version.material_id != material.id {
                return Err(Failure::Conflict(format!(
                    "versionId {explicit} 已属于其他材料"
                )));
            }
            return Ok((ObserveVerdict::Duplicate, existing.version));
        }
    }
    if obs.seq > current_seq + 1 {
        return Ok((
            ObserveVerdict::Resync,
            fetch_version(tx, material.version_id.as_deref().unwrap_or(""))?
                .unwrap_or_else(|| placeholder_version(material)),
        ));
    }
    let verdict = if obs.seq == current_seq + 1 {
        ObserveVerdict::Updated
    } else {
        ObserveVerdict::Historical
    };
    let version_id = match obs.version_id {
        Some(id) => id.to_string(),
        None => fresh_version_id(tx)?,
    };
    tx.execute(
        "INSERT INTO files_versions(id,material_id,seq,content_id,kind,content,location_id,
            repository_id,commit_id,relative_id,observed_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![
            version_id,
            material.id,
            obs.seq,
            obs.content_id,
            obs.kind,
            obs.content,
            obs.location_id,
            obs.repository_id,
            obs.commit_id,
            obs.relative_id,
            obs.observed_at
        ],
    )
    .map_err(db_err)?;
    let version = MaterialVersion {
        id: version_id,
        material_id: material.id.clone(),
        content_id: obs.content_id.to_string(),
        location_id: obs.location_id.map(str::to_string),
        repository_id: obs.repository_id.map(str::to_string),
        commit_id: obs.commit_id.map(str::to_string),
        relative_id: obs.relative_id.map(str::to_string),
        observed_at: obs.observed_at.to_string(),
    };
    let revision = if verdict == ObserveVerdict::Updated {
        let revision = material.revision + 1;
        tx.execute(
            "UPDATE files_materials SET version_id=?1,seq=?2,revision=?3 WHERE id=?4",
            params![version.id, obs.seq, revision, material.id],
        )
        .map_err(db_err)?;
        revision
    } else {
        material.revision
    };
    emit_event(
        tx,
        "MaterialVersionObserved",
        &material.id,
        revision,
        json!({
            "materialId": material.id,
            "versionId": version.id,
            "revision": revision,
            "at": store::rfc3339(store::now_epoch()),
        }),
    )?;
    Ok((verdict, version))
}

fn placeholder_version(material: &Material) -> MaterialVersion {
    MaterialVersion {
        id: material.version_id.clone().unwrap_or_default(),
        material_id: material.id.clone(),
        content_id: String::new(),
        location_id: None,
        repository_id: None,
        commit_id: None,
        relative_id: None,
        observed_at: String::new(),
    }
}

pub(super) fn fresh_version_id(tx: &Connection) -> PortResult<String> {
    loop {
        let id = store::next_id(tx, "version").map_err(db_err)?;
        if fetch_version_row(tx, &id)?.is_none() {
            return Ok(id);
        }
    }
}

impl MaterialsDomain<'_> {
    pub fn observe_material_version(
        &self,
        material_id: &str,
        observation: &VersionObservation,
    ) -> PortResult<ObserveVerdict> {
        let material_id = check_id(material_id, "materialId")?;
        let account_id = self.authorize(
            "ObserveMaterialVersion",
            "write",
            AccessTarget {
                object_id: Some(&material_id),
                ..Default::default()
            },
        )?;
        let tx = begin(self.db)?;
        let material = fetch_material(&tx, &material_id)?
            .ok_or_else(|| Failure::Missing("材料不存在".into()))?;
        require_source_owner(&tx, &material.source_id, &self.actor, &account_id)?;
        let source = fetch_source(&tx, &material.source_id)?
            .ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        if source.state == STATE_REVOKED {
            return Err(Failure::Revoked);
        }
        let obs = ObservationInput {
            version_id: if observation.version_id.trim().is_empty() {
                None
            } else {
                Some(observation.version_id.as_str())
            },
            content_id: &observation.content_id,
            kind: &observation.kind,
            content: observation.content.as_deref(),
            seq: observation.seq,
            observed_at: &observation.observed_at,
            location_id: observation.location_id.as_deref(),
            repository_id: observation.repository_id.as_deref(),
            commit_id: observation.commit_id.as_deref(),
            relative_id: observation.relative_id.as_deref(),
        };
        let (verdict, _) = apply_observation(&tx, &material, &obs)?;
        tx.commit().map_err(db_err)?;
        Ok(verdict)
    }
}

impl<'a> ObservationInput<'a> {
    pub(super) fn from_selection(snapshot: &'a SelectionSnapshot) -> PortResult<Self> {
        let obs = ObservationInput {
            version_id: None,
            content_id: &snapshot.content_id,
            kind: &snapshot.kind,
            content: snapshot.content.as_deref(),
            seq: snapshot.seq,
            observed_at: &snapshot.observed_at,
            location_id: None,
            repository_id: None,
            commit_id: None,
            relative_id: None,
        };
        validate_observation(&obs)?;
        Ok(obs)
    }
}
