//! 读取已选片段。返回时重查引用、版本、位置和账户，失效内容不写回。
use super::access::{
    location_scope_query, require_source_owner, scope_verdict, AccessTarget, ProjectRead,
};
use super::catalog::{
    fetch_location, fetch_material, fetch_reference, fetch_source, fetch_version_row, VersionRow,
};
use super::location::{check_location, valid_relative_candidate};
use super::lookup::{request_key_check, Lookup};
use super::requests::frozen_value;
use super::selection::slice_utf16;
use super::{begin, check_id, check_revision, db_err};
use crate::materials::{
    stale, store, Failure, MaterialsDomain, PortResult, ReadContent, ReadOutcome, ReadReply,
    ReadRequest, ReferenceView, ScopeAccessPort, SourceReadPort, StaleNotice, KIND_BINARY,
    STATE_AVAILABLE, STATE_REVOKED, STATE_SELECTED,
};
use handoff::api::files::{ReadMaterial, Reference, Source, WorkLocation};
use rusqlite::Connection;

// 只接受一对规范化 UTF-16 端点或显式整件。校验必须早于回放和外读。
fn expected_text(reference: &Reference, row: &VersionRow) -> PortResult<String> {
    let text = row
        .content
        .as_deref()
        .ok_or_else(|| Failure::Missing("版本正文未留存".into()))?;
    match (reference.start, reference.end) {
        (None, None) if !text.is_empty() => Ok(text.to_owned()),
        (Some(a), Some(b)) if a < b => {
            slice_utf16(text, a, b).ok_or_else(|| Failure::Range("选区越界或切开字符".into()))
        }
        _ => Err(Failure::Range("选区端点不完整或范围无效".into())),
    }
}

#[derive(PartialEq)]
struct ReadPermit {
    access_revision: i64,
    scope_revision: i64,
    project_access_revision: Option<i64>,
    project_read: Option<ProjectRead>,
}

struct BoundRead<'a> {
    location: &'a WorkLocation,
    permit: ReadPermit,
    source: &'a Source,
    reference: &'a Reference,
    direction: &'a str,
    row: &'a VersionRow,
    expected: &'a str,
}

impl BoundRead<'_> {
    fn replay(&self, json: &str) -> PortResult<ReadOutcome> {
        let result = ProjectRead::replay::<ReadOutcome>(self.permit.project_read.as_ref(), json)?;
        if let ReadOutcome::Content(content) = &result {
            if &content.reference.reference != self.reference
                || content.reference.direction != self.direction
                || content.version != self.row.version
                || content.content_id != self.row.version.content_id
                || (content.start, content.end) != (self.reference.start, self.reference.end)
                || content.text != self.expected
            {
                return stale("已登记片段不再匹配当前选区或版本");
            }
        }
        Ok(result)
    }
}

impl MaterialsDomain<'_> {
    fn read_permit(
        &self,
        account: &str,
        location: &WorkLocation,
        reference: &Reference,
        scope: &dyn ScopeAccessPort,
    ) -> PortResult<ReadPermit> {
        let authorize = |permission: &str, object: &str| {
            let (current, revision) = self.authorize_revision(
                "ReadMaterial",
                permission,
                AccessTarget {
                    source_id: Some(&reference.source_id),
                    scope_id: Some(&location.scope_id),
                    object_id: Some(object),
                    ..Default::default()
                },
            )?;
            if current != account {
                return Err(Failure::Denied);
            }
            Ok(revision)
        };
        let access_revision = authorize("external_read", &reference.id)?;
        let scope_revision = scope_verdict(scope, &location_scope_query(location, &self.actor))?;
        let project_access_revision = match (&location.project_id, location.project_revision) {
            (None, None) => None,
            (Some(_), Some(_)) => Some(authorize("read", &location.id)?),
            _ => return Err(Failure::Denied),
        };
        Ok(ReadPermit {
            access_revision,
            scope_revision,
            project_access_revision,
            project_read: self.project_read(account, location.project_id.as_deref())?,
        })
    }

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
            STATE_AVAILABLE => {}
            _ => return Err(Failure::Unavailable("来源当前不可核实".into())),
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
        let permit = self.read_permit(&account_id, &location, &reference, scope)?;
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
        if material.source_id != source.id
            || version.material_id != material.id
            || !valid_relative_candidate(&relative_id)
            || version
                .location_id
                .as_ref()
                .is_some_and(|id| id != &location.id)
            || (version.repository_id.is_some() && version.repository_id != location.repository_id)
        {
            return Err(Failure::Denied);
        }
        let expected = expected_text(&reference, &version_row)?;
        let binding = BoundRead {
            location: &location,
            permit,
            source: &source,
            reference: &reference,
            direction: &direction,
            row: &version_row,
            expected: &expected,
        };
        // 来源恢复后仍保留已外调未回写的 Unknown。新键和有结果的旧键都须核实位置。
        let cached = lookup.cached()?;
        check_location(self.db, &location, &source)?;
        if let Some(json) = cached {
            return binding.replay(&json);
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
        self.complete_read(&lookup, binding, scope, reply)
    }

    fn complete_read(
        &self,
        lookup: &Lookup<'_>,
        binding: BoundRead<'_>,
        scope: &dyn ScopeAccessPort,
        reply: PortResult<ReadReply>,
    ) -> PortResult<ReadOutcome> {
        let BoundRead {
            source,
            location,
            reference,
            ..
        } = binding;
        // 不跨外调持有事务。返回后在写回的同一事务重读项目、位置和来源。
        let tx = begin(self.db)?;
        let current = fetch_source(&tx, &reference.source_id)?;
        match current {
            Some(s) if s.state == STATE_REVOKED => {
                return Ok(ReadOutcome::Revoked(
                    "来源在读取期间撤回，丢弃在途内容".into(),
                ))
            }
            Some(s) if s.state != STATE_AVAILABLE => {
                return Err(Failure::Unavailable(
                    "来源在读取期间不可核实，丢弃在途内容".into(),
                ))
            }
            Some(s) if &s == source => {}
            Some(_) => return stale("来源在读取期间已变化"),
            None => return Err(Failure::Unavailable("来源当前不可核实".into())),
        }
        require_source_owner(&tx, &source.id, &self.actor, lookup.account_id)?;
        if self.read_permit(lookup.account_id, location, reference, scope)? != binding.permit {
            return Err(Failure::Denied);
        }
        if fetch_location(&tx, &location.id)?.as_ref() != Some(location) {
            return stale("位置在读取期间已变化");
        }
        check_location(&tx, location, source)?;
        let project_read = binding.permit.project_read.clone();
        let outcome = self.validate_reply(binding, reply);
        lookup.finish_tx(&tx, &ProjectRead::cache(project_read.as_ref(), &outcome))?;
        tx.commit().map_err(db_err)?;
        outcome
    }

    fn validate_reply(
        &self,
        binding: BoundRead<'_>,
        reply: PortResult<ReadReply>,
    ) -> PortResult<ReadOutcome> {
        let BoundRead {
            reference,
            direction,
            source,
            row: original,
            expected,
            ..
        } = binding;
        let reference_now = fetch_reference(self.db, &reference.id)?;
        let unchanged = matches!(
            reference_now,
            Some((ref r, ref d)) if r == reference && d == direction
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
        if material_now
            .as_ref()
            .filter(|m| m.source_id == source.id)
            .and_then(|m| m.version_id.as_deref())
            != Some(reference.version_id.as_str())
        {
            return Ok(ReadOutcome::Stale(StaleNotice {
                reference: reference.clone(),
                current_version_id: material_now.and_then(|m| m.version_id),
                relocate: false,
                reason: "材料在读取期间换版，旧偏移不应用于新正文".into(),
            }));
        }
        let reply = reply?;
        let row = fetch_version_row(self.db, &reference.version_id)?
            .ok_or_else(|| Failure::Missing("版本不存在".into()))?;
        if row.version != original.version
            || row.kind != original.kind
            || row.content != original.content
            || reply.content_id != row.version.content_id
        {
            return Ok(ReadOutcome::Stale(StaleNotice {
                reference: reference.clone(),
                current_version_id: Some(row.version.id.clone()),
                relocate: false,
                reason: "外部内容版本已变化".into(),
            }));
        }
        if reply.text != expected {
            return Err(Failure::Unavailable(
                "读取内容与已登记版本和选区不一致".into(),
            ));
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
