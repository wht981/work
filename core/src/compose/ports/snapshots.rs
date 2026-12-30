use crate::chat;
use crate::compose::SessionPrincipal;
use crate::events::LinkFact;
use crate::events::LinkReadRequest;
use crate::events::PairRead;
use crate::events::ProjectionReadRequest;
use crate::events::RowFact;
use crate::events::RowsRead;
use crate::events::SnapshotReadPort;
use crate::events::{SourceReadRequest, ViewAccessPort};
use rusqlite::params;
use rusqlite::Connection;
use rusqlite::OptionalExtension;

mod bot;
mod incoming;
mod messages;

fn base_row(
    row_id: String,
    source_kind: &str,
    source_id: String,
    revision: i64,
    updated_at: Option<String>,
    summary: String,
    modes: Vec<String>,
    anchor_id: Option<String>,
    scope_id: Option<String>,
) -> RowFact {
    RowFact {
        row_id: row_id.clone(),
        source_kind: source_kind.to_string(),
        source_id: source_id.clone(),
        revision,
        source_revision: revision,
        updated_at,
        summary,
        provenance: vec![format!("{source_kind}:{source_id}")],
        gaps: Vec::new(),
        allowed: Vec::new(),
        version: None,
        deleted: false,
        summary_visible: true,
        audience: vec!["Chat".into(), "Task".into(), "Director".into()],
        modes,
        due_day: None,
        anchor_id,
        scope_id,
    }
}

pub struct EventsSnapshotsAdapter<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
}

impl<'a> EventsSnapshotsAdapter<'a> {
    pub fn for_core<P, W>(core: &'a crate::Core<P, W>, session: &'a SessionPrincipal) -> Self {
        Self {
            db: &core.db,
            session,
        }
    }
}

impl EventsSnapshotsAdapter<'_> {
    fn task_project_anchors(&self, task_id: &str) -> Vec<String> {
        if !crate::ledger::table_exists(self.db, "project_links") {
            return Vec::new();
        }
        let mut stmt = match self.db.prepare(
            "SELECT project_id FROM project_links WHERE target_kind='Task' AND target_id=?1 AND linked=1 ORDER BY project_id",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let m = stmt.query_map([task_id], |r| r.get::<_, String>(0));
        match m {
            Ok(it) => it.filter_map(|x| x.ok()).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn participation_rows(&self, project_filter: Option<&str>) -> Vec<RowFact> {
        if !crate::ledger::table_exists(self.db, "coordination_participation") {
            return Vec::new();
        }
        let mut stmt = match self.db.prepare(
            "SELECT subject_kind, subject_id, container_kind, container_id, revision, updated_at
             FROM coordination_participation
             WHERE present=1 AND container_kind='Project' ORDER BY container_id, subject_id",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let mapped = match stmt.query_map([], |r| {
            let sk: String = r.get(0)?;
            let sid: String = r.get(1)?;
            let ck: String = r.get(2)?;
            let cid: String = r.get(3)?;
            let rev: i64 = r.get(4)?;
            let at: String = r.get(5)?;
            Ok((sk, sid, ck, cid, rev, at))
        }) {
            Ok(m) => m,
            Err(_) => return Vec::new(),
        };
        mapped
            .filter_map(|x| x.ok())
            .filter(|(_, _, _, cid, _, _)| project_filter.is_none_or(|f| f == cid))
            .map(|(sk, sid, ck, cid, rev, at)| {
                base_row(
                    format!("Membership|{sk}|{sid}|{ck}|{cid}"),
                    "Membership",
                    sid,
                    rev,
                    Some(at),
                    format!("{sk} member of {ck}"),
                    vec!["members".into()],
                    Some(cid),
                    Some(self.session.scope.clone()),
                )
            })
            .collect()
    }
}

impl SnapshotReadPort for EventsSnapshotsAdapter<'_> {
    fn read_rows(&self, req: &SourceReadRequest) -> RowsRead {
        if req.account != self.session.account_id || req.archive != self.session.archive {
            return RowsRead::Unavailable("账户与当前会话不符".to_string());
        }
        if req.source == "chat" && req.kind == "MessageSaved" {
            return self.message_saved(req);
        }
        match self.row_for_event(req) {
            Some(rows) => RowsRead::Rows(rows),
            None => {
                RowsRead::Unsupported(format!("未接线的来源事件 {} / {}", req.source, req.kind))
            }
        }
    }

    fn read_link_pair(&self, req: &LinkReadRequest) -> PairRead {
        if !crate::ledger::table_exists(self.db, "project_task_link_history") {
            return PairRead::Unsupported("项目关联表未建".to_string());
        }
        let row: Option<(i64, bool, Option<String>, String)> = self
            .db
            .query_row(
                "SELECT revision, linked, mark, at FROM project_task_link_history
                 WHERE task_id=?1 AND target_kind=?2 AND target_id=?3
                 ORDER BY revision DESC, seq DESC LIMIT 1",
                params![req.task_id, req.target_kind, req.target_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .ok()
            .flatten();
        let Some((rev, linked, mark, at)) = row else {
            // Never fabricate a deletion: an unknown exact pair returns Missing.
            return PairRead::Missing;
        };
        if rev < req.min_revision {
            return PairRead::Stale { revision: rev };
        }
        if linked {
            match mark {
                Some(mark) => PairRead::Present(LinkFact {
                    task_id: req.task_id.clone(),
                    target_kind: req.target_kind.clone(),
                    target_id: req.target_id.clone(),
                    mark,
                    revision: rev,
                    updated_at: at,
                    provenance: vec![format!("project_task_link:{}", req.task_id)],
                    anchor_ids: self.task_project_anchors(&req.task_id),
                    scope_id: Some(self.session.scope.clone()),
                }),
                None => PairRead::Incomplete("已链接关联缺 mark".to_string()),
            }
        } else {
            PairRead::ConfirmedAbsent { revision: rev }
        }
    }

    fn read_projection(&self, req: &ProjectionReadRequest) -> RowsRead {
        if !self.session.has("read") {
            return RowsRead::Unavailable("读权不可用".to_string());
        }
        if req.query.entry == "Chat" && req.query.mode == "progress" {
            let access = super::EventsAccessAdapter {
                db: self.db,
                session: self.session,
                now: req.now,
            };
            if !access.grant(&req.reader, req.now, Some(&req.query)).allowed
                || req.reader != self.session.reader()
                || req.archive != self.session.archive
                || req.query.scope_id != self.session.scope
            {
                return RowsRead::Unavailable("消息快照主体或范围不符".into());
            }
            let chat = &req.query.anchor_id;
            match self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM chat_chats WHERE id=?)",
                [chat],
                |r| r.get::<_, bool>(0),
            ) {
                Ok(true) => {
                    return match self.message_history(chat) {
                        Ok(rows) => RowsRead::Rows(rows),
                        Err(_) => RowsRead::Unavailable("消息历史有缺口或来源无法核对".into()),
                    }
                }
                Ok(false) => {}
                Err(_) => return RowsRead::Unavailable("无法核对对话锚点".into()),
            }
        }
        let scope = Some(self.session.scope.clone());
        let mut rows: Vec<RowFact> = Vec::new();
        if req.query.mode == "members" {
            rows.extend(self.participation_rows(Some(&req.query.anchor_id)));
        } else {
            // Project rows carry anchor_id = project id.
            if let Ok(mut stmt) = self.db.prepare(
                "SELECT id, name, revision FROM project_projects WHERE removed=0 ORDER BY id",
            ) {
                let mapped = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                });
                if let Ok(m) = mapped {
                    for item in m.flatten() {
                        rows.push(base_row(
                            format!("Project:{}", item.0),
                            "Project",
                            item.0.clone(),
                            item.2,
                            Some(chat::iso8601(1_700_000_000 + item.2)),
                            item.1,
                            vec!["progress".into()],
                            Some(item.0),
                            scope.clone(),
                        ));
                    }
                }
            }
            // Task rows fan out per linked project so only linked projects see them.
            if let Ok(mut stmt) = self.db.prepare(
                "SELECT id, title, revision, phase FROM project_tasks WHERE removed=0 ORDER BY id",
            ) {
                let mapped = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                });
                if let Ok(m) = mapped {
                    for item in m.flatten() {
                        let anchors = self.task_project_anchors(&item.0);
                        if anchors.is_empty() {
                            rows.push(base_row(
                                format!("Task:{}", item.0),
                                "Task",
                                item.0.clone(),
                                item.2,
                                Some(chat::iso8601(1_700_000_000 + item.2)),
                                format!("{} ({})", item.1, item.3),
                                vec!["progress".into(), "unresolved".into()],
                                None,
                                scope.clone(),
                            ));
                        } else {
                            let multi = anchors.len() > 1;
                            for a in anchors {
                                let rid = if multi {
                                    format!("Task:{}@{a}", item.0)
                                } else {
                                    format!("Task:{}", item.0)
                                };
                                rows.push(base_row(
                                    rid,
                                    "Task",
                                    item.0.clone(),
                                    item.2,
                                    Some(chat::iso8601(1_700_000_000 + item.2)),
                                    format!("{} ({})", item.1, item.3),
                                    vec!["progress".into(), "unresolved".into()],
                                    Some(a),
                                    scope.clone(),
                                ));
                            }
                        }
                    }
                }
            }
            // TaskLink rows for links mode carry the owning project anchor.
            if let Ok(mut stmt) = self.db.prepare(
                "SELECT task_id, target_kind, target_id, mark, revision FROM project_task_links WHERE mark IS NOT NULL ORDER BY task_id, target_kind, target_id",
            ) {
                let mapped = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                });
                if let Ok(m) = mapped {
                    for item in m.flatten() {
                        let anchors = self.task_project_anchors(&item.0);
                        let base_key = crate::events::link_key(&item.0, &item.1, &item.2);
                        for a in anchors {
                            let rid = crate::events::link_anchor_row_key(&base_key, &a);
                            rows.push(base_row(
                                rid,
                                "TaskLink",
                                format!("{base_key}"),
                                item.4,
                                Some(chat::iso8601(1_700_000_000 + item.4)),
                                item.3.clone(),
                                vec!["links".into()],
                                Some(a),
                                scope.clone(),
                            ));
                        }
                    }
                }
            }
        }
        // Strict binding: never let an unanchored row match an arbitrary anchor/scope.
        rows.retain(|r| {
            r.anchor_id.as_deref() == Some(req.query.anchor_id.as_str())
                && r.scope_id.as_deref() == Some(req.query.scope_id.as_str())
        });
        RowsRead::Rows(rows)
    }
}
