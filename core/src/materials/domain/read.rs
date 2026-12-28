//! 读取已选片段。返回时重查引用、版本、位置和账户，失效内容不写回。
use super::access::{location_scope_query, require_source_owner, scope_verdict, AccessTarget};
use super::catalog::{
    fetch_location, fetch_material, fetch_reference, fetch_source, fetch_version_row,
    require_verified_location,
};
use super::location::valid_relative_candidate;
use super::lookup::{request_key_check, Lookup};
use super::requests::{decode_result, frozen_value};
use super::selection::{slice_utf16, utf16_len};
use super::{check_id, check_revision};
use crate::materials::{
    stale, store, Failure, MaterialsDomain, PortResult, ReadContent, ReadOutcome, ReadReply,
    ReadRequest, ReferenceView, ScopeAccessPort, SourceReadPort, StaleNotice, KIND_BINARY,
    STATE_REVOKED, STATE_SELECTED, STATE_UNAVAILABLE,
};
use handoff::api::files::{ReadMaterial, Reference, WorkLocation};
use rusqlite::Connection;

impl MaterialsDomain<'_> {
    pub fn read_material(
        &self,
        request_key: &str,
        req: &ReadMaterial,
        scope: &dyn ScopeAccessPort,
        source_port: Option<&dyn SourceReadPort>,
    ) -> PortResult<ReadOutcome> {
        let key = request_key_check(request_key)?;
        let frozen = frozen_value(req)?;
        let location_id = check_id(&req.location_id, "locationId")?;
        let reference_id = check_id(&req.reference_id, "referenceId")?;
        check_revision(req.location_revision, "locationRevision")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        // R6：身份/权限/主体/账户授权先于任何对象/引用读取与 actor 探测，
        // 无权时存在与不存在的引用均返回同一 Denied。
        let account_id = self.authorize(
            "ReadMaterial",
            "external_read",
            AccessTarget {
                object_id: Some(&reference_id),
                ..Default::default()
            },
        )?;
        let lookup = Lookup::open(self, &key, &account_id, "ReadMaterial", &frozen)?;
        let (reference, direction) = fetch_reference(self.db, &reference_id)?
            .ok_or_else(|| Failure::Missing("引用不存在".into()))?;
        lookup.check_identity()?;
        require_source_owner(self.db, &reference.source_id, &self.actor, &account_id)?;
        let source = fetch_source(self.db, &reference.source_id)?
            .ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        match source.state.as_str() {
            STATE_REVOKED => return Ok(ReadOutcome::Revoked("来源已撤回，停止新读取".into())),
            STATE_UNAVAILABLE => return Err(Failure::Unavailable("来源当前不可核实".into())),
            _ => {}
        }
        if reference.revision != req.expected_revision {
            return stale("引用修订已变化");
        }
        if reference.state != STATE_SELECTED {
            return Ok(ReadOutcome::Missing("引用已移除".into()));
        }
        let location = fetch_location(self.db, &location_id)?
            .ok_or_else(|| Failure::Missing("位置不存在".into()))?;
        if location.revision != req.location_revision {
            return stale("位置修订已变化");
        }
        if location.source_id != reference.source_id {
            return Err(Failure::Denied);
        }
        require_verified_location(self.db, &location.id)?;
        scope_verdict(scope, &location_scope_query(&location, &self.actor))?;
        let material = fetch_material(self.db, &reference.material_id)?
            .ok_or_else(|| Failure::Missing("材料不存在".into()))?;
        if material.version_id.as_deref() != Some(reference.version_id.as_str()) {
            return Ok(ReadOutcome::Stale(StaleNotice {
                reference: reference.clone(),
                current_version_id: material.version_id.clone(),
                relocate: false,
                reason: "材料已换版，请重新定位".into(),
            }));
        }
        let version_row = fetch_version_row(self.db, &reference.version_id)?
            .ok_or_else(|| Failure::Missing("版本不存在".into()))?;
        if version_row.kind == KIND_BINARY {
            return Err(Failure::Range("二进制内容不能按文本读取".into()));
        }
        let relative_id = version_row
            .version
            .relative_id
            .clone()
            .unwrap_or_else(|| material.object_id.clone());
        if !store::non_empty(&relative_id) {
            return Err(Failure::Missing("版本缺少来源相对定位".into()));
        }
        let version = &version_row.version;
        if !valid_relative_candidate(&relative_id)
            || version
                .location_id
                .as_ref()
                .is_some_and(|id| id != &location.id)
            || (version.repository_id.is_some() && version.repository_id != location.repository_id)
        {
            return Err(Failure::Denied);
        }
        // B1：以上主体/权限/来源状态/范围/引用/版本复核先于 F3 台账查重。
        if let Some(json) = lookup.cached()? {
            return decode_result::<ReadOutcome>(&json);
        }
        let port =
            source_port.ok_or_else(|| Failure::Unsupported("文件来源读取端口未提供".into()))?;
        lookup.claim(&reference.source_id)?;
        let reply = port.read(&ReadRequest {
            actor: self.actor.clone(),
            host_id: location.host_id.clone(),
            root_id: location.root_id.clone(),
            directory_id: location.directory_id.clone(),
            relative_id,
            content_id: version_row.version.content_id.clone(),
            start: reference.start,
            end: reference.end,
        });
        let outcome = match reply {
            Err(e) => Err(e),
            Ok(reply) => {
                self.finish_read(&reference, &direction, &location, reply, scope, &account_id)
            }
        };
        // 在途撤权可返回业务结果 Revoked，但不得把结果写回已清台账。
        if matches!(outcome, Ok(ReadOutcome::Revoked(_))) {
            return outcome;
        }
        let guard_query = location_scope_query(&location, &self.actor);
        lookup.finish_checked(
            &reference.source_id,
            &reference.id,
            scope,
            &guard_query,
            &outcome,
        )?;
        outcome
    }

    fn finish_read(
        &self,
        reference: &Reference,
        direction: &str,
        location: &WorkLocation,
        reply: ReadReply,
        scope: &dyn ScopeAccessPort,
        account_id: &str,
    ) -> PortResult<ReadOutcome> {
        let source = fetch_source(self.db, &reference.source_id)?;
        match source {
            Some(s) if s.state == STATE_REVOKED => {
                return Ok(ReadOutcome::Revoked(
                    "来源在读取期间撤回，丢弃在途内容".into(),
                ))
            }
            Some(s) if s.state == STATE_UNAVAILABLE => {
                return Err(Failure::Unavailable(
                    "来源在读取期间不可核实，丢弃在途内容".into(),
                ))
            }
            Some(_) => {}
            None => return Err(Failure::Unavailable("来源当前不可核实".into())),
        }
        let location_now = fetch_location(self.db, &location.id)?;
        if location_now.as_ref().map(|l| l.revision) != Some(location.revision) {
            return Ok(ReadOutcome::Stale(StaleNotice {
                reference: reference.clone(),
                current_version_id: current_version_id(self.db, &reference.material_id),
                relocate: false,
                reason: "位置在读取期间已变化".into(),
            }));
        }
        let reference_now = fetch_reference(self.db, &reference.id)?;
        let unchanged = matches!(
            reference_now,
            Some((ref r, _)) if r.state == STATE_SELECTED && r.revision == reference.revision
        );
        if !unchanged {
            return Ok(ReadOutcome::Stale(StaleNotice {
                reference: reference.clone(),
                current_version_id: current_version_id(self.db, &reference.material_id),
                relocate: false,
                reason: "引用在读取期间已变化，需重新定位".into(),
            }));
        }
        let material_now = fetch_material(self.db, &reference.material_id)?;
        if material_now.as_ref().and_then(|m| m.version_id.as_deref())
            != Some(reference.version_id.as_str())
        {
            return Ok(ReadOutcome::Stale(StaleNotice {
                reference: reference.clone(),
                current_version_id: material_now.and_then(|m| m.version_id),
                relocate: false,
                reason: "材料在读取期间换版，旧偏移不应用于新正文".into(),
            }));
        }
        let current_account = self.authorize(
            "ReadMaterial",
            "external_read",
            AccessTarget {
                source_id: Some(&reference.source_id),
                scope_id: Some(&location.scope_id),
                object_id: Some(&reference.id),
                ..Default::default()
            },
        )?;
        if current_account != account_id {
            return Err(Failure::Denied);
        }
        require_source_owner(self.db, &reference.source_id, &self.actor, account_id)?;
        scope_verdict(scope, &location_scope_query(location, &self.actor))?;
        let row = fetch_version_row(self.db, &reference.version_id)?
            .ok_or_else(|| Failure::Missing("版本不存在".into()))?;
        if reply.content_id != row.version.content_id {
            return Ok(ReadOutcome::Stale(StaleNotice {
                reference: reference.clone(),
                current_version_id: Some(row.version.id.clone()),
                relocate: false,
                reason: "外部内容版本已变化".into(),
            }));
        }
        if let (Some(a), Some(b)) = (reference.start, reference.end) {
            if utf16_len(&reply.text) != (b - a) as usize {
                return Err(Failure::Unavailable("读取片段范围与请求不符".into()));
            }
        }
        if let Some(content) = row.content.as_deref() {
            let expected = match (reference.start, reference.end) {
                (Some(a), Some(b)) => slice_utf16(content, a, b),
                _ => Some(content.to_string()),
            };
            if expected.as_deref() != Some(reply.text.as_str()) {
                return Err(Failure::Unavailable("读取内容与已登记版本不一致".into()));
            }
        }
        Ok(ReadOutcome::Content(ReadContent {
            reference: ReferenceView {
                reference: reference.clone(),
                direction: direction.to_string(),
            },
            version: row.version.clone(),
            text: reply.text,
            start: reference.start,
            end: reference.end,
            content_id: row.version.content_id,
        }))
    }
}

fn current_version_id(db: &Connection, material_id: &str) -> Option<String> {
    fetch_material(db, material_id)
        .ok()
        .flatten()
        .and_then(|m| m.version_id)
}
