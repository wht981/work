//! 不可变版本观测、序号裁决和事件写入。登记手选材料时沿用调用方事务。
use super::access::{require_source_owner, AccessTarget};
use super::catalog::{fetch_material, fetch_material_seq, fetch_source, fetch_version};
use super::events::emit_event;
use super::{begin, check_id, db_err};
use crate::materials::{
    invalid, store, Failure, MaterialsDomain, ObserveVerdict, PortResult, SelectionSnapshot,
    VersionObservation, KIND_BINARY, KIND_TEXT, STATE_AVAILABLE, STATE_REVOKED,
};
use handoff::api::files::{Material, MaterialVersion};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;

// 本地留存预算按 UTF-8 字节计。超限仍登记不可变版本，避免旧指针继续生效。
// 仅在存储层标记原因，输入仍只接收 text / binary，正文绝不截断。
pub(super) const MAX_TEXT_BYTES: usize = 1024 * 1024;
pub(super) const OVER_LIMIT: &str = "text_over_limit";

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

fn validate_observation(obs: &mut ObservationInput<'_>) -> PortResult<()> {
    if !store::non_empty(obs.content_id) {
        return invalid("contentId 为空");
    }
    if !matches!(obs.kind, KIND_TEXT | KIND_BINARY) {
        return invalid("kind 必须是 text 或 binary");
    }
    if !store::non_empty(obs.observed_at) {
        return invalid("observedAt 为空");
    }
    if !(1..=9_007_199_254_740_991).contains(&obs.seq) {
        return invalid("seq 必须为安全正整数");
    }
    if obs.kind == KIND_BINARY && obs.content.is_some() {
        return invalid("二进制不保留文本内容");
    }
    if obs.content.is_some_and(|s| s.len() > MAX_TEXT_BYTES) {
        obs.kind = OVER_LIMIT;
        obs.content = None;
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
    let current_seq = fetch_material_seq(tx, &material.id)?;
    // 比较已存证据，不把正文带出 SQLite。观测时刻不属于内容身份。
    let existing: Option<(String, bool)> = tx
        .query_row(
            "SELECT id, content_id=?3 AND kind=?4 AND content IS ?5 AND location_id IS ?6
                AND repository_id IS ?7 AND commit_id IS ?8 AND relative_id IS ?9
         FROM files_versions WHERE material_id=?1 AND seq=?2",
            params![
                material.id,
                obs.seq,
                obs.content_id,
                obs.kind,
                obs.content,
                obs.location_id,
                obs.repository_id,
                obs.commit_id,
                obs.relative_id
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db_err)?;
    if let Some((id, matches)) = existing {
        if !matches || obs.version_id.is_some_and(|given| given != id) {
            return Err(Failure::Conflict("同序号的版本或内容证据冲突".into()));
        }
        let version =
            fetch_version(tx, &id)?.ok_or_else(|| Failure::Unavailable("版本记录缺失".into()))?;
        return Ok((ObserveVerdict::Duplicate, version));
    }
    if let Some(explicit) = obs.version_id {
        if fetch_version(tx, explicit)?.is_some() {
            return Err(Failure::Conflict("版本标识已绑定其他材料或序号".into()));
        }
    }
    if obs.seq > current_seq.saturating_add(1) {
        return Ok((
            ObserveVerdict::Resync,
            fetch_version(tx, material.version_id.as_deref().unwrap_or(""))?
                .ok_or_else(|| Failure::Unavailable("当前版本缺失".into()))?,
        ));
    }
    let verdict = if obs.seq == current_seq.saturating_add(1) {
        ObserveVerdict::Updated
    } else {
        ObserveVerdict::Historical
    };
    let version_id = match obs.version_id {
        Some(id) => id.to_string(),
        None => fresh_version_id(tx)?,
    };
    let version = obs.insert(tx, &material.id, version_id)?;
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

pub(super) fn fresh_version_id(tx: &Connection) -> PortResult<String> {
    loop {
        let id = store::next_id(tx, "version").map_err(db_err)?;
        if fetch_version(tx, &id)?.is_none() {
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
        if source.state != STATE_AVAILABLE {
            return Err(Failure::Unavailable("来源不可用".into()));
        }
        let mut obs = ObservationInput {
            version_id: if observation.version_id.trim().is_empty() {
                None
            } else {
                Some(observation.version_id.trim())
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
        validate_observation(&mut obs)?;
        let (verdict, _) = apply_observation(&tx, &material, &obs)?;
        tx.commit().map_err(db_err)?;
        Ok(verdict)
    }
}

impl<'a> ObservationInput<'a> {
    pub(super) fn insert(
        &self,
        tx: &Connection,
        material_id: &str,
        version_id: String,
    ) -> PortResult<MaterialVersion> {
        tx.execute(
            "INSERT INTO files_versions(id,material_id,seq,content_id,kind,content,location_id,
            repository_id,commit_id,relative_id,observed_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                version_id,
                material_id,
                self.seq,
                self.content_id,
                self.kind,
                self.content,
                self.location_id,
                self.repository_id,
                self.commit_id,
                self.relative_id,
                self.observed_at
            ],
        )
        .map_err(db_err)?;
        let version = MaterialVersion {
            id: version_id,
            material_id: material_id.to_string(),
            content_id: self.content_id.to_string(),
            location_id: self.location_id.map(str::to_string),
            repository_id: self.repository_id.map(str::to_string),
            commit_id: self.commit_id.map(str::to_string),
            relative_id: self.relative_id.map(str::to_string),
            observed_at: self.observed_at.to_string(),
        };

        Ok(version)
    }

    pub(super) fn from_selection(snapshot: &'a SelectionSnapshot) -> PortResult<Self> {
        let mut obs = ObservationInput {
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
        validate_observation(&mut obs)?;
        Ok(obs)
    }
}
