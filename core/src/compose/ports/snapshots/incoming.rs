use super::base_row;
use super::EventsSnapshotsAdapter;
use crate::chat;
use crate::events::LinkReadRequest;
use crate::events::PairRead;
use crate::events::SourceReadRequest;
use crate::events::{RowFact, SnapshotReadPort};
use rusqlite::params;
use rusqlite::OptionalExtension;
use serde_json::Value;

impl EventsSnapshotsAdapter<'_> {
    pub(super) fn row_for_event(&self, req: &SourceReadRequest) -> Option<Vec<RowFact>> {
        let p = &req.payload;
        let str_field = |k: &str| p.get(k).and_then(Value::as_str);
        let scope = Some(self.session.scope.clone());
        let broad_modes = || vec!["progress".into(), "unresolved".into(), "links".into()];
        match (req.source.as_str(), req.kind.as_str()) {
            ("project", "ProjectChanged") => {
                let pid = str_field("projectId")?;
                let (name, rev): (String, i64) = self
                    .db
                    .query_row(
                        "SELECT name, revision FROM project_projects WHERE id=?1 AND removed=0",
                        [pid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                Some(vec![base_row(
                    format!("Project:{pid}"),
                    "Project",
                    pid.to_string(),
                    rev,
                    Some(chat::iso8601(1_700_000_000 + rev)),
                    name,
                    vec!["progress".into()],
                    Some(pid.to_string()),
                    scope,
                )])
            }
            ("project", "TaskChanged") => {
                let tid = str_field("taskId")?;
                let (title, rev, phase): (String, i64, String) = self
                    .db
                    .query_row(
                        "SELECT title, revision, phase FROM project_tasks WHERE id=?1 AND removed=0",
                        [tid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                let anchors = self.task_project_anchors(tid);
                if anchors.is_empty() {
                    return Some(vec![base_row(
                        format!("Task:{tid}"),
                        "Task",
                        tid.to_string(),
                        rev,
                        Some(chat::iso8601(1_700_000_000 + rev)),
                        format!("{title} ({phase})"),
                        vec!["progress".into(), "unresolved".into()],
                        None,
                        scope,
                    )]);
                }
                let multi = anchors.len() > 1;
                Some(
                    anchors
                        .into_iter()
                        .map(|a| {
                            let rid = if multi {
                                format!("Task:{tid}@{a}")
                            } else {
                                format!("Task:{tid}")
                            };
                            base_row(
                                rid,
                                "Task",
                                tid.to_string(),
                                rev,
                                Some(chat::iso8601(1_700_000_000 + rev)),
                                format!("{title} ({phase})"),
                                vec!["progress".into(), "unresolved".into()],
                                Some(a),
                                scope.clone(),
                            )
                        })
                        .collect(),
                )
            }
            ("project", "TaskLinkChanged") => {
                let tid = str_field("taskId")?;
                let tk = str_field("targetKind")?;
                let tid2 = str_field("targetId")?;
                let min_rev = req.revision.max(0);
                match self.read_link_pair(&LinkReadRequest {
                    archive: req.archive.clone(),
                    source: req.source.clone(),
                    account: req.account.clone(),
                    task_id: tid.to_string(),
                    target_kind: tk.to_string(),
                    target_id: tid2.to_string(),
                    min_revision: min_rev,
                }) {
                    PairRead::Present(f) => {
                        let base = crate::events::link_key(tid, tk, tid2);
                        let mut anchors = f.anchor_ids.clone();
                        anchors.sort();
                        anchors.dedup();
                        Some(
                            anchors
                                .iter()
                                .map(|a| {
                                    base_row(
                                        crate::events::link_anchor_row_key(&base, a),
                                        "TaskLink",
                                        base.clone(),
                                        f.revision,
                                        Some(f.updated_at.clone()),
                                        f.mark.clone(),
                                        vec!["links".to_string()],
                                        Some(a.clone()),
                                        f.scope_id.clone().or_else(|| scope.clone()),
                                    )
                                })
                                .collect(),
                        )
                    }
                    _ => None,
                }
            }
            ("execution", "RunChanged") | ("execution", "ReceiptRecorded") => {
                let rid = str_field("runId")?;
                let (state, rev, gen): (String, i64, i64) = self
                    .db
                    .query_row(
                        "SELECT state, revision, generation FROM dispatch_run WHERE id=?1",
                        [rid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                Some(vec![base_row(
                    format!("Run:{rid}"),
                    "Run",
                    rid.to_string(),
                    rev,
                    Some(chat::iso8601(1_700_000_000 + gen)),
                    format!("run {rid} {state}"),
                    broad_modes(),
                    None,
                    scope,
                )])
            }
            ("files", "SourceChanged") => {
                let sid = str_field("sourceId")?;
                let (rev, state): (i64, String) = self
                    .db
                    .query_row(
                        "SELECT revision, state FROM files_sources WHERE id=?1",
                        [sid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                Some(vec![base_row(
                    format!("Source:{sid}"),
                    "Source",
                    sid.to_string(),
                    rev,
                    Some(chat::iso8601(1_700_000_000 + rev)),
                    format!("source {state}"),
                    broad_modes(),
                    None,
                    scope,
                )])
            }
            ("files", "MaterialVersionObserved") => {
                let mid = str_field("materialId")?;
                let (rev, vid): (i64, Option<String>) = self
                    .db
                    .query_row(
                        "SELECT revision, version_id FROM files_materials WHERE id=?1",
                        [mid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                Some(vec![base_row(
                    format!("Material:{mid}"),
                    "Material",
                    mid.to_string(),
                    rev,
                    Some(chat::iso8601(1_700_000_000 + rev)),
                    format!("material {}", vid.unwrap_or_default()),
                    broad_modes(),
                    None,
                    scope,
                )])
            }
            ("chat", "CheckpointSaved") => {
                let cid = str_field("checkpointId")?;
                let (chat_id, draft_rev): (String, i64) = self
                    .db
                    .query_row(
                        "SELECT chat_id, draft_revision FROM chat_checkpoints WHERE id=?1",
                        [cid],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                Some(vec![base_row(
                    format!("Checkpoint:{cid}"),
                    "Checkpoint",
                    cid.to_string(),
                    draft_rev,
                    Some(chat::iso8601(1_700_000_000 + draft_rev)),
                    format!("checkpoint draft rev {draft_rev}"),
                    vec!["progress".into()],
                    Some(chat_id),
                    scope,
                )])
            }
            ("chat", "MessageSaved") => {
                let cid = str_field("chatId")?;
                let mid = str_field("messageId")?;
                let (chat_id, rev, chat_gone): (String, i64, bool) = self
                    .db
                    .query_row(
                        "SELECT m.chat_id, m.revision,
                                EXISTS(SELECT 1 FROM chat_tombstones t WHERE t.id=m.chat_id)
                         FROM chat_messages m WHERE m.id=?1 AND m.chat_id=?2",
                        params![mid, cid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                if chat_gone {
                    return None;
                }
                Some(vec![base_row(
                    format!("Message:{mid}"),
                    "Message",
                    mid.to_string(),
                    rev,
                    Some(chat::iso8601(1_700_000_000 + rev)),
                    format!("message rev {rev}"),
                    vec!["progress".into()],
                    Some(chat_id),
                    scope,
                )])
            }
            ("chat", "ChatChanged") => {
                let chat_id = str_field("chatId")?;
                let (title, rev): (String, i64) = self
                    .db
                    .query_row(
                        "SELECT title, revision FROM chat_chats WHERE id=?1",
                        [chat_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .ok()
                    .flatten()?;
                Some(vec![base_row(
                    format!("Chat:{chat_id}"),
                    "Chat",
                    chat_id.to_string(),
                    rev,
                    Some(chat::iso8601(1_700_000_000 + rev)),
                    title,
                    vec!["progress".into()],
                    Some(chat_id.to_string()),
                    scope,
                )])
            }
            ("coordination", "ParticipantChanged") => {
                let rows = self.participation_rows(None);
                if rows.is_empty() {
                    None
                } else {
                    Some(rows)
                }
            }
            ("coordination", "DirectorChanged") => {
                let uid = str_field("userId")?;
                Some(vec![base_row(
                    format!("Director:{uid}"),
                    "Director",
                    uid.to_string(),
                    req.revision,
                    Some(chat::iso8601(1_700_000_000 + req.revision)),
                    "director changed".into(),
                    broad_modes(),
                    None,
                    scope,
                )])
            }
            ("coordination", "CoordinationChanged") => {
                let pid = str_field("proposalId")?;
                Some(vec![base_row(
                    format!("Proposal:{pid}"),
                    "Coordination",
                    pid.to_string(),
                    req.revision,
                    Some(chat::iso8601(1_700_000_000 + req.revision)),
                    "proposal changed".into(),
                    broad_modes(),
                    None,
                    scope,
                )])
            }
            ("coordination", "InvitationChanged") => {
                let pid = str_field("proposalId")?;
                Some(vec![base_row(
                    format!("Invitation:{pid}"),
                    "Invitation",
                    pid.to_string(),
                    req.revision,
                    Some(chat::iso8601(1_700_000_000 + req.revision)),
                    "invitation changed".into(),
                    broad_modes(),
                    None,
                    scope,
                )])
            }
            _ => None,
        }
    }
}
