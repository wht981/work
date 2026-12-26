//! 移除预览和确认共用同一快照，关联失效在确认事务内完成。
use super::{
    check_id, check_revision, conflict, db_err, invalid, store, Failure, PortResult, Preview,
    ProjectDomain, RemovalResult, LINK_ENDPOINT_KINDS,
};
use handoff::api::project::{ConfirmRemoval, PreviewRemoval};
use rusqlite::OptionalExtension;

impl ProjectDomain<'_> {
    fn removal_snapshot(
        &self,
        kind: &str,
        id: &str,
    ) -> PortResult<(i64, Vec<String>, Vec<String>)> {
        match kind {
            "Project" => {
                let project = Self::live_project(&self.db, id)?;
                let mut stmt = self
                    .db
                    .prepare(
                        "SELECT target_kind, target_id FROM project_links
                         WHERE project_id = ?1 AND linked = 1
                         ORDER BY target_kind, target_id",
                    )
                    .map_err(db_err)?;
                let raw_refs: Vec<(String, String)> = stmt
                    .query_map([id], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })
                    .map_err(db_err)?
                    .collect::<Result<_, _>>()
                    .map_err(db_err)?;
                let refs: Vec<String> = raw_refs
                    .into_iter()
                    .filter(|(k, tid)| {
                        !LINK_ENDPOINT_KINDS.contains(&k.as_str()) || self.access.visible(k, tid)
                    })
                    .map(|(k, tid)| format!("{k}:{tid}"))
                    .collect();
                // 未结任务：关联到本项目且未完成、未取消的任务。
                let mut stmt = self
                    .db
                    .prepare(
                        "SELECT t.id FROM project_tasks t
                         JOIN project_links l ON l.target_kind = 'Task' AND l.target_id = t.id
                         WHERE l.project_id = ?1 AND l.linked = 1 AND t.removed = 0
                           AND t.phase NOT IN ('completed', 'cancelled')
                         ORDER BY t.id",
                    )
                    .map_err(db_err)?;
                let open: Vec<String> = stmt
                    .query_map([id], |r| Ok(format!("task:{}", r.get::<_, String>(0)?)))
                    .map_err(db_err)?
                    .collect::<Result<_, _>>()
                    .map_err(db_err)?;
                Ok((project.revision, refs, open))
            }
            "Task" => {
                let row = Self::live_task(&self.db, id)?;
                let raw_refs = self.removal_endpoints(id)?;
                let refs: Vec<String> = raw_refs
                    .into_iter()
                    .filter(|(k, tid)| {
                        !LINK_ENDPOINT_KINDS.contains(&k.as_str()) || self.access.visible(k, tid)
                    })
                    .map(|(k, tid)| format!("{k}:{tid}"))
                    .collect();
                let mut blockers: Vec<String> = Vec::new();
                let mut stmt = self
                    .db
                    .prepare(
                        "SELECT id FROM project_tasks WHERE parent_id = ?1 AND removed = 0 ORDER BY id",
                    )
                    .map_err(db_err)?;
                let children: Vec<String> = stmt
                    .query_map([id], |r| Ok(format!("child:{}", r.get::<_, String>(0)?)))
                    .map_err(db_err)?
                    .collect::<Result<_, _>>()
                    .map_err(db_err)?;
                blockers.extend(children);
                blockers.extend(
                    self.dependents(id)?
                        .into_iter()
                        .map(|peer| format!("dependent:{peer}")),
                );
                Ok((row.task.revision, refs, blockers))
            }
            _ => invalid(format!("未知 objectKind {kind}")),
        }
    }

    pub fn preview_removal(&self, req: &PreviewRemoval) -> PortResult<Preview> {
        let object_id = check_id(&req.object_id, "objectId")?;
        let kind = req.object_kind.as_str();
        if kind != "Project" && kind != "Task" {
            return invalid(format!("未知 objectKind {kind}"));
        }
        let (revision, refs, open) = self.removal_snapshot(kind, &object_id)?;
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let result = (|| {
            let preview_id = store::next_id(&tx, "prev").map_err(db_err)?;
            let now = store::now_epoch();
            let expires = now + self.preview_ttl;
            let snapshot = serde_json::json!({
                "revision": revision,
                "references": refs,
                "openItems": open,
            });
            tx.execute(
                "INSERT INTO project_previews(preview_id, object_kind, object_id, revision,
                        snapshot, expires_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![
                    preview_id,
                    kind,
                    object_id,
                    revision,
                    serde_json::to_string(&snapshot).map_err(db_err)?,
                    expires
                ],
            )
            .map_err(db_err)?;
            Ok(Preview {
                preview_id,
                object_kind: kind.to_string(),
                object_id: object_id.clone(),
                revision,
                references: refs,
                open_items: open,
                expires_at: store::rfc3339(expires),
            })
        })();
        match result {
            Ok(preview) => {
                tx.commit().map_err(db_err)?;
                Ok(preview)
            }
            Err(failure) => Err(failure),
        }
    }

    pub fn confirm_removal(&self, actor: &str, req: &ConfirmRemoval) -> PortResult<RemovalResult> {
        let object_id = check_id(&req.object_id, "objectId")?;
        let preview_id = check_id(&req.preview_id, "previewId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        let kind = req.object_kind.as_str();
        if kind != "Project" && kind != "Task" {
            return invalid(format!("未知 objectKind {kind}"));
        }
        self.write(actor, "ConfirmRemoval", req, |tx| {
            // 预览过期与归属核对放在 requestId 去重之后：同号重放返回首次结果。
            let preview: Option<(String, String, i64, String, i64)> = tx
                .query_row(
                    "SELECT object_kind, object_id, revision, snapshot, expires_at
                     FROM project_previews WHERE preview_id = ?1",
                    [&preview_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
                .map_err(db_err)?;
            let (p_kind, p_id, p_revision, p_snapshot, p_expires) =
                preview.ok_or_else(|| Failure::Invalid("未知预览引用".to_string()))?;
            if store::now_epoch() > p_expires {
                return conflict("预览已过期，重新预览");
            }
            if p_kind != kind || p_id != object_id {
                return invalid("预览与确认对象不一致");
            }
            let (revision, refs, open) = self.removal_snapshot(kind, &object_id)?;
            if revision != req.expected_revision || revision != p_revision {
                return conflict("目标修订已变化");
            }
            let snapshot = serde_json::json!({
                "revision": revision,
                "references": refs,
                "openItems": open,
            });
            if snapshot.to_string() != p_snapshot {
                return conflict("影响已变化，重新预览");
            }
            if !open.is_empty() {
                return Err(Failure::Blocked(open.join(", ")));
            }
            let last_revision = revision + 1;
            match kind {
                "Project" => {
                    // 移除只结束组织关联，保留多项目和全局对象。
                    tx.execute(
                        "UPDATE project_projects SET removed = 1, revision = ?2 WHERE id = ?1",
                        rusqlite::params![object_id, last_revision],
                    )
                    .map_err(db_err)?;
                    tx.execute(
                        "UPDATE project_links SET linked = 0, revision = ?2
                         WHERE project_id = ?1 AND linked = 1",
                        rusqlite::params![object_id, last_revision],
                    )
                    .map_err(db_err)?;
                    Self::emit_project(tx, &object_id, last_revision, "remove")?;
                }
                "Task" => {
                    tx.execute(
                        "UPDATE project_tasks SET removed = 1, revision = ?2 WHERE id = ?1",
                        rusqlite::params![object_id, last_revision],
                    )
                    .map_err(db_err)?;
                    Self::invalidate_links(tx, &object_id, actor)?;
                    Self::clear_dependencies(tx, &object_id)?;
                    // 指向该任务的项目关联失效，逐项目推进修订并给事件。
                    let mut stmt = self
                        .db
                        .prepare(
                            "SELECT project_id, revision FROM project_links
                             WHERE target_kind = 'Task' AND target_id = ?1 AND linked = 1",
                        )
                        .map_err(db_err)?;
                    let owners: Vec<(String, i64)> = stmt
                        .query_map([&object_id], |r| Ok((r.get(0)?, r.get(1)?)))
                        .map_err(db_err)?
                        .collect::<Result<_, _>>()
                        .map_err(db_err)?;
                    drop(stmt);
                    for (project_id, _) in owners {
                        let project = Self::live_project(tx, &project_id)?;
                        let next = project.revision + 1;
                        tx.execute(
                            "UPDATE project_links SET linked = 0, revision = ?3
                             WHERE project_id = ?1 AND target_kind = 'Task'
                               AND target_id = ?2 AND linked = 1",
                            rusqlite::params![project_id, object_id, next],
                        )
                        .map_err(db_err)?;
                        Self::bump_project(tx, &project_id, next)?;
                        Self::emit_project(tx, &project_id, next, "unlink")?;
                    }
                    Self::emit_task(tx, &object_id, last_revision, "remove")?;
                }
                _ => unreachable!(),
            }
            Ok(RemovalResult {
                object_kind: kind.to_string(),
                object_id: object_id.clone(),
                last_revision,
                invalidated: refs,
            })
        })
    }
}
