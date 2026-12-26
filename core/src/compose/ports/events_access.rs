use super::effective_read_grant;
use super::now_ms_of;
use crate::compose::SessionPrincipal;
use crate::events::AccessGrant;
use crate::events::Reader;
use crate::events::RowFact;
use crate::events::ViewAccessPort;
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
        if crate::ledger::table_exists(self.db, "chat_chats") {
            let chat_live: bool = self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM chat_chats c WHERE c.id=?1 AND NOT EXISTS (SELECT 1 FROM chat_tombstones t WHERE t.id=c.id))",
                    [anchor],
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
            || !self.read_grant_live(&reader.account)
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

    fn read_grant_live(&self, account: &str) -> bool {
        match effective_read_grant(
            self.db,
            None,
            account,
            &self.session.profile_id,
            now_ms_of(self.now),
        ) {
            Some((revoked, exp_ms, _)) => !revoked && exp_ms > now_ms_of(self.now),
            None => true,
        }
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
        let mut allowed =
            context_ok && self.session.has("read") && self.read_grant_live(&reader.account);
        let mut revision = self.session.grant_revision;
        if allowed {
            if let Some((_, _, rev)) = effective_read_grant(
                self.db,
                None,
                &reader.account,
                &self.session.profile_id,
                now_ms_of(now),
            ) {
                revision = rev;
            }
        }
        if let Some(q) = query {
            if !self.anchor_permitted(&q.anchor_id, &self.session.user_id) {
                allowed = false;
            }
        }
        AccessGrant {
            allowed,
            identity_verified: true,
            revision,
            expires_at: self.session.grant_expires_at,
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
