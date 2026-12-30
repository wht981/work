//! 主机解析前拒绝越界候选，返回后复核真实范围。位置、检出、事件与结果原子登记。
use super::access::{require_repository_active, require_source_owner, scope_verdict, AccessTarget};
use super::catalog::{fetch_location, fetch_source, require_verified_location};
use super::checkout::{ensure_repository, upsert_worktree_from_fact};
use super::events::emit_event;
use super::git_read::{fetch_repository, fetch_worktree};
use super::lookup::{request_key_check, Lookup};
use super::requests::{decode_result, frozen_value};
use super::{begin, check_id, check_revision, db_err};
use crate::materials::{
    invalid, stale, store, DirFact, Failure, InspectReply, InspectRequest, LocationOutcome,
    MaterialsDomain, PortResult, ProjectFactPort, ProjectVerdict, ScopeAccessPort, ScopeQuery,
    SourceReadPort, STATE_AVAILABLE, STATE_REVOKED, STATE_VERIFIED,
};
use handoff::api::files::{InspectLocation, Source, WorkLocation};
use rusqlite::{params, OptionalExtension};
use serde_json::json;

struct LocationBinding<'a> {
    lookup: &'a Lookup<'a>,
    source: &'a Source,
    req: &'a InspectLocation,
    query: &'a ScopeQuery,
    project_id: Option<String>,
    project_revision: Option<i64>,
    access_revision: i64,
}

/// 核验候选定位串：只接受相对片段，拒绝绝对路径、`..` 段、NUL 与
/// 控制字符。越界定位在调用外部端口之前即拒绝（外部读取增量为 0）。
pub(super) fn valid_relative_candidate(candidate_id: &str) -> bool {
    if candidate_id.trim().is_empty() || candidate_id.contains('\0') {
        return false;
    }
    if candidate_id.starts_with('/') || candidate_id.starts_with('\\') {
        return false;
    }
    if candidate_id.as_bytes().get(1) == Some(&b':') {
        return false;
    }
    if candidate_id.chars().any(|c| c.is_control()) {
        return false;
    }
    !candidate_id
        .split(['/', '\\'])
        .any(|segment| segment == ".." || segment == "~")
}

/// 词法规范化绝对路径并检查包含关系：拒绝相对路径、`..` 段（逃逸）
/// 与父目录外的前缀。返回 Some(规范化路径) 表示在授权根内。
pub(super) fn contained_absolute(root_path: &str, resolved_path: &str) -> Option<String> {
    fn normalize(path: &str) -> Option<String> {
        if !path.starts_with('/') || path.contains('\\') || path.chars().any(char::is_control) {
            return None;
        }
        let mut parts: Vec<&str> = Vec::new();
        for segment in path.split('/') {
            match segment {
                "" | "." => {}
                ".." => return None,
                other => parts.push(other),
            }
        }
        let mut out = String::from("/");
        out.push_str(&parts.join("/"));
        Some(out)
    }
    let root = normalize(root_path)?;
    let resolved = normalize(resolved_path)?;
    let inside = if root == "/" {
        true
    } else {
        resolved == root || resolved.starts_with(&format!("{root}/"))
    };
    if inside {
        Some(resolved)
    } else {
        None
    }
}

fn project_binding(
    actor: &str,
    req: &InspectLocation,
    source: &Source,
    project_port: Option<&dyn ProjectFactPort>,
) -> PortResult<(Option<String>, Option<i64>)> {
    Ok(match &req.project_id {
        Some(pid) => {
            let port =
                project_port.ok_or_else(|| Failure::Unavailable("缺少项目事实端口".into()))?;
            match port.check_source(actor, pid, &source.id) {
                ProjectVerdict::Linked { revision } => {
                    check_revision(revision, "projectRevision")?;
                    (Some(pid.clone()), Some(revision))
                }
                ProjectVerdict::NotLinked => {
                    return Err(Failure::Range("项目与该来源无关联".into()))
                }
                ProjectVerdict::Unknown => return Err(Failure::Denied),
                ProjectVerdict::Unavailable => {
                    return Err(Failure::Unavailable("项目事实不可核实".into()))
                }
            }
        }
        None => (None, None),
    })
}

// 位置证据可以失效，旧的成功回执不能代替当前登记和范围。
pub(super) fn check_location(
    db: &rusqlite::Connection,
    location: &WorkLocation,
    source: &Source,
) -> PortResult<()> {
    require_verified_location(db, &location.id)?;
    if location.source_id != source.id
        || location.source_revision != source.revision
        || location.host_id != source.host_id.as_deref().unwrap_or("local")
        || location.root_id != source.root_id
    {
        return stale("来源或位置已变化，需重新核实");
    }
    if let Some(repo) = &location.repository_id {
        require_repository_active(db, repo)?;
        if !fetch_repository(db, repo)?
            .is_some_and(|r| r.host_id == location.host_id && r.root_id == location.root_id)
        {
            return stale("仓库与位置不符");
        }
    }
    if let Some(id) = &location.worktree_id {
        if !fetch_worktree(db, id)?.is_some_and(|w| {
            Some(&w.worktree.repository_id) == location.repository_id.as_ref()
                && w.worktree.directory_id == location.directory_id
                && Some(w.worktree.revision) == location.worktree_revision
        }) {
            return stale("检出与位置不符");
        }
    } else if location.worktree_revision.is_some() {
        return stale("检出身份缺失");
    }
    Ok(())
}

fn visible_candidates(
    candidates: &[crate::materials::Candidate],
    scope: &dyn ScopeAccessPort,
    query: &ScopeQuery,
) -> PortResult<()> {
    for candidate in candidates {
        if candidate.host_id != query.host_id
            || candidate.root_id != query.root_id
            || !valid_relative_candidate(&candidate.candidate_id)
            || !store::non_empty(&candidate.directory_id)
        {
            return Err(Failure::Denied);
        }
        scope_verdict(
            scope,
            &ScopeQuery {
                directory_id: candidate.directory_id.clone(),
                ..query.clone()
            },
        )?;
    }
    Ok(())
}

impl MaterialsDomain<'_> {
    pub fn inspect_location(
        &self,
        request_key: &str,
        req: &InspectLocation,
        scope: &dyn ScopeAccessPort,
        source_port: Option<&dyn SourceReadPort>,
        project_port: Option<&dyn ProjectFactPort>,
    ) -> PortResult<LocationOutcome> {
        let key = request_key_check(request_key)?;
        let frozen = frozen_value(req)?;
        check_revision(req.source_revision, "sourceRevision")?;
        let source_id = check_id(&req.source_id, "sourceId")?;
        let candidate_id = check_id(&req.candidate_id, "candidateId")?;
        let scope_id = check_id(&req.scope_id, "scopeId")?;
        if let Some(pid) = &req.project_id {
            check_id(pid, "projectId")?;
        }
        if let Some(hid) = &req.harness_id {
            check_id(hid, "harnessId")?;
        }
        if !valid_relative_candidate(&candidate_id) {
            return Err(Failure::Denied);
        }
        let (account_id, access_revision) = self.authorize_revision(
            "InspectLocation",
            "external_read",
            AccessTarget {
                source_id: Some(&source_id),
                scope_id: Some(&scope_id),
                object_id: Some(&candidate_id),
                ..Default::default()
            },
        )?;
        let lookup = Lookup::open(self, &key, &account_id, "InspectLocation", &frozen)?;
        lookup.check_identity()?;
        let source = fetch_source(self.db, &source_id)?
            .ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        require_source_owner(self.db, &source.id, &self.actor, &account_id)?;
        match source.state.as_str() {
            STATE_REVOKED => return Err(Failure::Revoked),
            STATE_AVAILABLE => {}
            _ => return Err(Failure::Unavailable("来源当前不可核实".into())),
        }
        if source.revision != req.source_revision {
            return stale("来源修订已变化");
        }
        let host_id = source
            .host_id
            .clone()
            .unwrap_or_else(|| "local".to_string());
        let (project_id, project_revision) =
            project_binding(&self.actor, req, &source, project_port)?;
        let pre_query = ScopeQuery {
            actor: self.actor.clone(),
            scope_id: scope_id.clone(),
            host_id: host_id.clone(),
            root_id: source.root_id.clone(),
            directory_id: candidate_id.clone(),
        };
        let scope_revision = scope_verdict(scope, &pre_query)?;
        // B1：先完成主体/权限/来源状态/范围复核，再查 F3 台账；失效权限
        // 不能从旧缓存拿回位置事实。
        if let Some(json) = lookup.cached()? {
            let result = decode_result::<LocationOutcome>(&json);
            match &result {
                Ok(LocationOutcome::Verified(location)) => {
                    if location.project_id != project_id
                        || location.project_revision != project_revision
                        || location.scope_id != scope_id
                        || fetch_location(self.db, &location.id)?.as_ref() != Some(location)
                    {
                        return stale("位置或项目关联已变化");
                    }
                    check_location(self.db, location, &source)?;
                    scope_verdict(
                        scope,
                        &super::access::location_scope_query(location, &self.actor),
                    )?;
                }
                Ok(LocationOutcome::Clarify(candidates)) | Err(Failure::Clarify(candidates)) => {
                    visible_candidates(candidates, scope, &pre_query)?
                }
                _ => {}
            }
            return result;
        }
        let port =
            source_port.ok_or_else(|| Failure::Unsupported("文件来源读取端口未提供".into()))?;
        // 通过全部本地核对后才登记 F3 操作标识并标记外读（单事务 external=1）。
        lookup.claim(&source.id)?;
        let reply = port.inspect(&InspectRequest {
            actor: self.actor.clone(),
            host_id: host_id.clone(),
            root_id: source.root_id.clone(),
            candidate_id: candidate_id.clone(),
            scope_id: scope_id.clone(),
        });
        if project_binding(&self.actor, req, &source, project_port)?.1 != project_revision {
            return stale("项目关联在核实期间已变化");
        }
        if scope_verdict(scope, &pre_query)? != scope_revision {
            return Err(Failure::Denied);
        }
        if let Ok(InspectReply::Candidates(candidates)) | Err(Failure::Clarify(candidates)) = &reply
        {
            visible_candidates(candidates, scope, &pre_query)?;
        }
        let outcome = match reply {
            Err(e) => Err(e),
            Ok(InspectReply::Unavailable) => Ok(LocationOutcome::Unavailable(
                "位置当前不可核实，可稍后手动重查".into(),
            )),
            Ok(InspectReply::Candidates(candidates)) => Ok(LocationOutcome::Clarify(candidates)),
            Ok(InspectReply::Resolved(fact)) => {
                let binding = LocationBinding {
                    source: &source,
                    req,
                    project_id,
                    project_revision,
                    access_revision,
                    query: &pre_query,
                    lookup: &lookup,
                };
                match self.persist_location(binding, fact, scope) {
                    Ok(verified) => return Ok(verified),
                    Err(error) => Err(error),
                }
            }
        };
        lookup.finish_checked(&source.id, &candidate_id, scope, &pre_query, &outcome)?;
        outcome
    }

    fn persist_location(
        &self,
        binding: LocationBinding<'_>,
        fact: DirFact,
        scope: &dyn ScopeAccessPort,
    ) -> PortResult<LocationOutcome> {
        let LocationBinding {
            lookup,
            source,
            req,
            query,
            project_id,
            project_revision,
            access_revision,
        } = binding;
        let account_id = lookup.account_id;
        let host_id = query.host_id.as_str();
        let scope_id = query.scope_id.as_str();
        // R1/R4：外调返回后先复核主体权限/账户、来源所有者与当前状态/修订、范围。
        let (current_account, current_revision) = self.authorize_revision(
            "InspectLocation",
            "external_read",
            AccessTarget {
                source_id: Some(&source.id),
                scope_id: Some(scope_id),
                object_id: Some(req.candidate_id.trim()),
                ..Default::default()
            },
        )?;
        if current_account != account_id || current_revision != access_revision {
            return Err(Failure::Denied);
        }
        require_source_owner(self.db, &source.id, &self.actor, account_id)?;
        let fresh = fetch_source(self.db, &source.id)?
            .ok_or_else(|| Failure::Unavailable("来源当前不可核实".into()))?;
        match fresh.state.as_str() {
            STATE_REVOKED => return Err(Failure::Revoked),
            STATE_AVAILABLE => {}
            _ => return Err(Failure::Unavailable("来源当前不可核实".into())),
        }
        if &fresh != source {
            return stale("来源修订已变化");
        }
        if fact.host_id != host_id || fact.root_id != source.root_id {
            return stale("位置主机或选定根与来源不符");
        }
        if !store::non_empty(&fact.directory_id) {
            return invalid("directoryId 为空");
        }
        if fact.link_escaped {
            return Err(Failure::Denied);
        }
        if contained_absolute(&fact.root_path, &fact.resolved_path).is_none() {
            return Err(Failure::Denied);
        }
        let post_query = ScopeQuery {
            actor: self.actor.clone(),
            scope_id: scope_id.to_string(),
            host_id: host_id.to_string(),
            root_id: source.root_id.clone(),
            directory_id: fact.directory_id.clone(),
        };
        scope_verdict(scope, &post_query)?;
        let now = store::rfc3339(store::now_epoch());
        let tx = begin(self.db)?;
        let mut existing_repo = false;
        let (repository_id, worktree_id, worktree_revision) =
            match (&fact.repository_id, &fact.worktree_id, &fact.worktree_fact) {
                (None, None, None) => (None, None, None),
                (None, _, _) => return Err(Failure::Unavailable("缺少仓库绑定".into())),
                (Some(repo_id), maybe_wt_id, maybe_wt_fact) => {
                    existing_repo = fetch_repository(&tx, repo_id)?.is_some();
                    let repo = ensure_repository(
                        &tx,
                        repo_id,
                        host_id,
                        &source.root_id,
                        &self.actor,
                        account_id,
                        &source.id,
                    )?;
                    if repo.host_id != host_id || repo.root_id != source.root_id {
                        return stale("仓库主机或根与位置不符");
                    }
                    match maybe_wt_fact {
                        Some(wt_fact) => {
                            if maybe_wt_id
                                .as_ref()
                                .is_some_and(|id| id != &wt_fact.worktree_id)
                            {
                                return stale("目录与检出登记的工作树身份不符");
                            }
                            let wt = upsert_worktree_from_fact(&tx, &repo.id, wt_fact, &now)?;
                            if wt.directory_id != fact.directory_id {
                                return stale("工作树与目录绑定不符");
                            }
                            (Some(repo.id), Some(wt.id), Some(wt.revision))
                        }
                        None => match maybe_wt_id {
                            Some(wt_id) => {
                                let wt = fetch_worktree(&tx, wt_id)?.ok_or_else(|| {
                                    Failure::Unavailable("工作树尚未核对登记".into())
                                })?;
                                if wt.worktree.repository_id != repo.id
                                    || wt.worktree.directory_id != fact.directory_id
                                {
                                    return stale("工作树与目录绑定不符");
                                }
                                (
                                    Some(repo.id),
                                    Some(wt.worktree.id),
                                    Some(wt.worktree.revision),
                                )
                            }
                            None => (Some(repo.id), None, None),
                        },
                    }
                }
            };
        if let Some(repo_id) = &repository_id {
            require_repository_active(&tx, repo_id)?;
        }
        let existing_row: Option<(String, String)> = tx
            .query_row(
                "SELECT id,state FROM files_locations WHERE source_id=?1 AND directory_id=?2",
                params![source.id, fact.directory_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)?;
        let (existing, verified) = match existing_row {
            Some((id, state)) => (fetch_location(&tx, &id)?, state == STATE_VERIFIED),
            None => (None, false),
        };
        let changed = existing.as_ref().is_some_and(|old| {
            !verified
                || old.source_revision != req.source_revision
                || old.host_id != host_id
                || old.root_id != source.root_id
                || old.scope_id != scope_id
                || old.project_id != project_id
                || old.project_revision != project_revision
                || old.repository_id != repository_id
                || old.worktree_id != worktree_id
                || old.worktree_revision != worktree_revision
        });
        // 旧位置重绑、同仓库从新位置重新登记检出，都可能改变创建计划依据。
        if changed || (existing.is_none() && existing_repo && worktree_id.is_some()) {
            let previous = existing
                .as_ref()
                .and_then(|old| old.repository_id.as_deref());
            tx.execute(
                "UPDATE files_repositories SET revision=revision+1 WHERE id IN (?1, ?2)",
                params![previous, repository_id],
            )
            .map_err(db_err)?;
        }
        let location = match existing {
            Some(old) if !changed => old,
            Some(old) => {
                let revision = old.revision + 1;
                tx.execute(
                    "UPDATE files_locations SET revision=?1,source_revision=?2,host_id=?3,
                        root_id=?4,scope_id=?5,project_id=?6,project_revision=?7,
                        repository_id=?8,worktree_id=?9,worktree_revision=?10,
                        state=?11,checked_at=?12
                     WHERE id=?13",
                    params![
                        revision,
                        req.source_revision,
                        host_id,
                        source.root_id,
                        scope_id,
                        project_id,
                        project_revision,
                        repository_id,
                        worktree_id,
                        worktree_revision,
                        STATE_VERIFIED,
                        now,
                        old.id
                    ],
                )
                .map_err(db_err)?;
                emit_event(
                    &tx,
                    "LocationChanged",
                    &old.id,
                    revision,
                    json!({
                        "locationId": old.id,
                        "revision": revision,
                        "state": STATE_VERIFIED,
                        "at": now,
                    }),
                )?;
                WorkLocation {
                    id: old.id,
                    revision,
                    source_id: source.id.clone(),
                    source_revision: req.source_revision,
                    host_id: host_id.to_string(),
                    root_id: source.root_id.clone(),
                    directory_id: fact.directory_id.clone(),
                    scope_id: scope_id.to_string(),
                    project_id,
                    project_revision,
                    repository_id,
                    worktree_id,
                    worktree_revision,
                    checked_at: now,
                }
            }
            None => {
                let id = store::next_id(&tx, "location").map_err(db_err)?;
                let location = WorkLocation {
                    id,
                    revision: 1,
                    source_id: source.id.clone(),
                    source_revision: req.source_revision,
                    host_id: host_id.to_string(),
                    root_id: source.root_id.clone(),
                    directory_id: fact.directory_id.clone(),
                    scope_id: scope_id.to_string(),
                    project_id,
                    project_revision,
                    repository_id,
                    worktree_id,
                    worktree_revision,
                    checked_at: now.clone(),
                };
                tx.execute(
                    "INSERT INTO files_locations(id,revision,source_id,source_revision,host_id,
                        root_id,directory_id,scope_id,project_id,project_revision,repository_id,
                        worktree_id,worktree_revision,state,checked_at)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
                    params![
                        location.id,
                        location.revision,
                        location.source_id,
                        location.source_revision,
                        location.host_id,
                        location.root_id,
                        location.directory_id,
                        location.scope_id,
                        location.project_id,
                        location.project_revision,
                        location.repository_id,
                        location.worktree_id,
                        location.worktree_revision,
                        STATE_VERIFIED,
                        location.checked_at
                    ],
                )
                .map_err(db_err)?;
                emit_event(
                    &tx,
                    "LocationChanged",
                    &location.id,
                    1,
                    json!({
                        "locationId": location.id,
                        "revision": 1,
                        "state": STATE_VERIFIED,
                        "at": location.checked_at,
                    }),
                )?;
                location
            }
        };
        let outcome = LocationOutcome::Verified(location);
        lookup.finish_tx(&tx, &Ok(outcome.clone()))?;
        tx.commit().map_err(db_err)?;
        Ok(outcome)
    }
}
