use crate::compose::SessionPrincipal;
use crate::events::Reader;
use crate::events::RowFact;
use crate::events::ViewAccessPort;
use crate::events::{AccessGrant, Failure, NativeBinding};
use rusqlite::params;
use rusqlite::Connection;
use rusqlite::OptionalExtension;

pub struct EventsAccessAdapter<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
    pub(crate) now: i64,
}

impl<'a> EventsAccessAdapter<'a> {
    pub fn for_core<P, W>(
        core: &'a crate::Core<P, W>,
        session: &'a SessionPrincipal,
        now: i64,
    ) -> Self {
        Self {
            db: &core.db,
            session,
            now,
        }
    }

    /// Strictly requires `present=1` Participation for an existing live Project;
    /// missing/removed project or nonexistent id returns `false` (never fail-open).
    fn project_participation_present(&self, project_id: &str, user_id: &str) -> bool {
        if !crate::ledger::table_exists(self.db, "project_projects") {
            return false;
        }
        let status: Option<bool> = self
            .db
            .query_row(
                "SELECT removed FROM project_projects WHERE id=?1",
                [project_id],
                |r| r.get::<_, bool>(0),
            )
            .optional()
            .ok()
            .flatten();
        match status {
            Some(false) => {}
            _ => return false,
        }
        self.db
            .query_row(
                "SELECT present FROM coordination_participation
                 WHERE subject_kind='User' AND subject_id=?1 AND container_kind='Project' AND container_id=?2",
                params![user_id, project_id],
                |r| r.get::<_, bool>(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false)
    }

    /// Explicit anchor type classification: live Project -> Participation check;
    /// live non-tombstoned Chat -> session read check; unknown/nonexistent anchor -> false.
    fn anchor_permitted(&self, anchor: &str, user_id: &str) -> bool {
        if anchor.trim().is_empty() {
            return false;
        }
        let is_project: bool = self
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM project_projects WHERE id=?1)",
                [anchor],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if is_project {
            return self.project_participation_present(anchor, user_id);
        }
        self.chat_permitted(anchor)
    }

    fn chat_permitted(&self, anchor: &str) -> bool {
        if crate::ledger::table_exists(self.db, "chat_chats") {
            let chat_live: bool = self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM chat_chats c WHERE c.id=?1
                      AND NOT EXISTS (SELECT 1 FROM chat_tombstones t WHERE t.id=c.id)
                      AND EXISTS (SELECT 1 FROM chat_requests q WHERE q.action='CreateChat'
                          AND q.principal=?2 AND json_extract(q.result,'$.chat.id')=c.id))",
                    params![
                        anchor,
                        crate::chat::principal_key(&self.session.chat_auth())
                    ],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            if chat_live {
                return self.session.has("read");
            }
        }
        // Unknown anchor (including a nonexistent project id) never grants access.
        false
    }

    // Check the local reader before the first external call, then again
    // inside the transaction which advances the observer's cursor.
    pub(crate) fn native_binding(&self, session_id: &str) -> Result<NativeBinding, Failure> {
        let s = self.session;
        if !s.online || !s.has("external_read") {
            return Err(Failure::Denied);
        }
        let (revision, expires) = self.read_binding(self.now).ok_or(Failure::Denied)?;
        let (chat, version, generation, native_key): (String, i64, i64, String) = self
            .db
            .query_row(
                "SELECT n.chat_id,n.revision,e.generation,n.native_key
             FROM harness_session n JOIN harness_env e ON e.id=n.harness_id
             WHERE n.id=?1 AND n.state='bound' AND n.native_key IS NOT NULL
               AND e.source_id=?2 AND e.account_id=?3 AND e.profile_id=?4",
                params![session_id, s.source_id, s.account_id, s.profile_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| Failure::Unavailable(e.to_string()))?
            .ok_or(Failure::Denied)?;
        if !self.chat_permitted(&chat) {
            return Err(Failure::Denied);
        }
        Ok(NativeBinding {
            session_id: session_id.into(),
            generation,
            revision,
            expires,
            native_key,
            // Freeze the host revision separately from the withdrawal counter.
            host_revision: s.grant_revision,
            session_revision: version,
        })
    }

    fn task_linked_projects(&self, task_id: &str) -> Vec<String> {
        if !crate::ledger::table_exists(self.db, "project_links") {
            return Vec::new();
        }
        let mut stmt = match self.db.prepare(
            "SELECT project_id FROM project_links WHERE target_kind='Task' AND target_id=?1 AND linked=1 ORDER BY project_id",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let mapped = stmt.query_map([task_id], |r| r.get::<_, String>(0));
        match mapped {
            Ok(it) => it.filter_map(|x| x.ok()).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn row_permitted_with(&self, reader: &Reader, row: &RowFact, check_link_live: bool) -> bool {
        if reader.principal != self.session.actor_id
            || reader.account != self.session.account_id
            || reader.scope != self.session.scope
            || reader.purpose != self.session.purpose
            || !self.session.has("read")
            || self.read_binding(self.now).is_none()
        {
            return false;
        }
        if row.scope_id.as_deref() != Some(reader.scope.as_str()) {
            return false;
        }
        let Some(anchor) = row.anchor_id.as_deref() else {
            return false;
        };
        if !self.anchor_permitted(anchor, self.session.user_id.as_str()) {
            return false;
        }
        if row.source_kind == "Run" {
            return super::EventsSnapshotsAdapter {
                db: self.db,
                session: self.session,
            }
            .permits_run(anchor, row);
        }
        if row.source_kind == "Message" {
            return super::EventsSnapshotsAdapter {
                db: self.db,
                session: self.session,
            }
            .permits_message(anchor, row);
        }
        if row.source_kind == "TaskLink" {
            let Some(rest) = row.source_id.strip_prefix("TaskLink|") else {
                return false;
            };
            let Some((task_id, rest2)) = rest.split_once('|') else {
                return false;
            };
            let Some((target_kind, target_id)) = rest2.split_once('|') else {
                return false;
            };
            let linked_projects = self.task_linked_projects(task_id);
            if !linked_projects.iter().any(|p| p == anchor) {
                return false;
            }
            if check_link_live {
                let live: bool = self
                    .db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM project_task_links WHERE task_id=?1 AND target_kind=?2 AND target_id=?3 AND mark IS NOT NULL)",
                        params![task_id, target_kind, target_id],
                        |r| r.get(0),
                    )
                    .unwrap_or(false);
                if !live {
                    return false;
                }
            }
        } else if row.source_kind == "Task" {
            let linked_projects = self.task_linked_projects(&row.source_id);
            if !linked_projects.iter().any(|p| p == anchor) {
                return false;
            }
        }
        true
    }

    // 新许可的 revision 也从 1 开始。撤回行单向保留，累计撤回次数随会话
    // 修订单调前进，即使两次补读之间已经重授，旧游标也不能命中缓存。
    fn read_binding(&self, now: i64) -> Option<(i64, i64)> {
        Self::read_authority(self.db, self.session).filter(|(_, expires)| now < *expires)
    }

    pub(super) fn read_authority(db: &Connection, s: &SessionPrincipal) -> Option<(i64, i64)> {
        if !s.has("read") {
            return None;
        }
        let (count, revoked, latest): (i64, i64, Option<i64>) = db
            .query_row(
                "SELECT count(*), count(*) FILTER (WHERE revoked<>0 AND source_id=?3),
                    max(expires_at_ms) FILTER (WHERE revoked=0 AND source_id=?3)
             FROM dispatch_read_grant WHERE account_id=?1 AND profile_id=?2",
                params![s.account_id, s.profile_id, s.source_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok()?;
        // 没有外部授权记录的本地会话仍使用本地读权。
        let mut expires = s.grant_expires_at;
        if count != 0 {
            expires = expires.min(latest? / 1000);
        }
        Some((s.grant_revision.checked_add(revoked)?, expires))
    }
}

impl ViewAccessPort for EventsAccessAdapter<'_> {
    fn grant(
        &self,
        reader: &Reader,
        now: i64,
        query: Option<&handoff::api::events::ViewQuery>,
    ) -> AccessGrant {
        let identity_ok =
            reader.principal == self.session.actor_id && reader.archive == self.session.archive;
        if !identity_ok {
            return AccessGrant {
                allowed: false,
                identity_verified: false,
                revision: self.session.grant_revision,
                expires_at: self.session.grant_expires_at,
            };
        }
        let context_ok = reader.account == self.session.account_id
            && reader.scope == self.session.scope
            && reader.purpose == self.session.purpose;
        let Some((revision, expires_at)) = self.read_binding(now) else {
            return AccessGrant::denied(self.session.grant_revision);
        };
        let mut allowed = context_ok && self.session.has("read");
        if let Some(q) = query {
            if q.scope_id != reader.scope
                || !self.anchor_permitted(&q.anchor_id, &self.session.user_id)
            {
                allowed = false;
            }
        }
        AccessGrant {
            allowed,
            identity_verified: true,
            revision,
            expires_at,
        }
    }

    fn row_permitted(&self, reader: &Reader, _archive: &str, row: &RowFact) -> bool {
        self.row_permitted_with(reader, row, true)
    }

    fn row_permitted_for_removal(&self, reader: &Reader, _archive: &str, row: &RowFact) -> bool {
        // Removal logs must still reach authorized subscribers after unlink,
        // while live query rows go through row_permitted's mark IS NOT NULL check.
        self.row_permitted_with(reader, row, false)
    }
}
