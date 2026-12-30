use super::effective_read_grant;
use super::now_ms_of;
use crate::chat::ChatHarnessPort;
use crate::chat::GrantKey;
use crate::chat::GrantState;
use crate::chat::MaterialInfo;
use crate::chat::MaterialState;
use crate::chat::RouteSnapshot;
use crate::compose::SessionPrincipal;
use rusqlite::params;
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use rusqlite::Transaction;

pub(crate) trait ChatStore {
    fn connection(&self) -> &Connection;
    fn register(
        &self,
        _: &Transaction<'_>,
        _: &SessionPrincipal,
        _: i64,
        _: crate::chat::FrozenSend,
    ) -> bool {
        false
    }
}

// Material-only adapters have no execution capability.
impl ChatStore for Connection {
    fn connection(&self) -> &Connection {
        self
    }
}

pub struct ChatHarnessAdapter<'a> {
    pub(crate) db: &'a dyn ChatStore,
    pub(crate) session: &'a SessionPrincipal,
    pub(crate) now: i64,
}

impl ChatHarnessAdapter<'_> {
    fn best_binding(
        &self,
        db: &Connection,
        key: &GrantKey,
        require_fresh: bool,
    ) -> Option<(String, String)> {
        if !self.session.has("read")
            || !self.session.has("execute")
            || !self.session.has("disclose")
            || self.session.manager
            || !self.read_live(key)
        {
            return None;
        }
        // This is a readiness check only. The grant for the particular
        // message is selected with its frozen references at submit time.
        db.query_row(
            "SELECT b.grant_id, b.scope_id FROM compose_grant_binding b
             JOIN dispatch_grant g ON g.id=b.grant_id AND g.scope_id=b.scope_id
             JOIN dispatch_scope s ON s.id=b.scope_id AND s.revision=g.scope_revision
             WHERE b.harness_id=?1 AND b.model_id=?2 AND b.generation=?3
               AND b.source_id=?4 AND b.account_id=?5 AND b.profile_id=?6
               AND s.actor_id=?7 AND s.source_id=b.source_id AND s.account_id=b.account_id
               AND s.profile_id=b.profile_id AND s.generation=b.generation
               AND (?8=0 OR (g.revoked=0 AND g.spent_by IS NULL AND g.expires_at_ms>?9))
             ORDER BY (g.spent_by IS NULL AND g.revoked=0 AND g.expires_at_ms>?9) DESC, b.rowid
             LIMIT 1",
            params![
                key.harness_id,
                key.model_id.as_deref()?,
                key.generation,
                self.session.source_id,
                self.session.account_id,
                self.session.profile_id,
                self.session.actor_id,
                require_fresh,
                now_ms_of(self.now)
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok()
    }
}

impl ChatHarnessPort for ChatHarnessAdapter<'_> {
    fn route(&self, route_id: &str) -> Option<RouteSnapshot> {
        if !crate::ledger::table_exists(self.db.connection(), "harness_route") {
            return None;
        }
        let row: Option<(RouteSnapshot, i64, String)> = self
            .db
            .connection()
            .query_row(
                "SELECT r.id, r.chat_id, r.harness_id, e.source_id, e.account_id, e.profile_id,
                        r.model_id, r.generation, e.generation, r.scope_id
                 FROM harness_route r JOIN harness_env e ON e.id=r.harness_id
                 WHERE r.id=?1",
                [route_id],
                |r| {
                    Ok((
                        RouteSnapshot {
                            route_id: r.get(0)?,
                            chat_id: r.get(1)?,
                            harness_id: r.get(2)?,
                            source_id: r.get(3)?,
                            account_id: r.get(4)?,
                            profile_id: r.get(5)?,
                            model_id: r.get(6)?,
                            generation: r.get(7)?,
                            locations: Vec::new(),
                        },
                        r.get::<_, i64>(8)?,
                        r.get::<_, String>(9)?,
                    ))
                },
            )
            .optional()
            .ok()
            .flatten();
        let (mut snap, env_gen, scope_id) = row?;
        if snap.generation != env_gen {
            return None;
        }
        if let Ok(loc) = self.db.connection().query_row(
            "SELECT location_id FROM harness_scope WHERE id=?1",
            [&scope_id],
            |r| r.get::<_, Option<String>>(0),
        ) {
            if let Some(loc) = loc.filter(|l| !l.trim().is_empty()) {
                snap.locations.push(loc);
            }
        }
        Some(snap)
    }

    fn grant(&self, key: &GrantKey) -> Option<GrantState> {
        if !self.session.has("execute") {
            return None;
        }
        let (grant_id, _) = self.best_binding(self.db.connection(), key, false)?;
        let (revoked, expires_ms, spent): (bool, i64, Option<String>) = self
            .db
            .connection()
            .query_row(
                "SELECT revoked, expires_at_ms, spent_by FROM dispatch_grant WHERE id=?1",
                [grant_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .ok()
            .flatten()?;
        if revoked {
            Some(GrantState::Revoked)
        } else if spent.is_some() {
            Some(GrantState::Spent)
        } else if now_ms_of(self.now) >= expires_ms {
            Some(GrantState::Expired)
        } else {
            Some(GrantState::Fresh)
        }
    }

    fn spend_grant(&self, tx: &Transaction<'_>, key: &GrantKey) -> bool {
        // Only Dispatch can spend. Persist the reservation with its Run,
        // so a late registration failure rolls both back.
        if self.best_binding(tx, key, true).is_none() {
            return false;
        }
        // V2 calls here immediately after inserting the attempt, before the
        // request dedup row. Never pick a historical attempt by model or time.
        let current = tx
            .query_row(
                "SELECT a.frozen, (
                SELECT r.scope_id FROM chat_messages m
                JOIN chat_targets t ON t.id=m.target_id AND t.chat_id=m.chat_id
                JOIN harness_route r ON r.id=t.route_id AND r.chat_id=t.chat_id
                WHERE m.id=a.message_id AND m.chat_id=a.chat_id AND t.bot_id IS NOT NULL)
             FROM chat_attempts a WHERE a.rowid=last_insert_rowid()
             AND a.state='unknown' AND a.writer=1 AND a.revision=0
             AND NOT EXISTS(SELECT 1 FROM chat_requests q WHERE q.request_id=a.request_id)",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional();
        match current {
            // Earlier Chat versions check permission before inserting. Their
            // post-commit submit still validates the full frozen references.
            Ok(None) => true,
            // A Bot acting under the same textual id is not the user who
            // approved this turn. Never turn a reply into another delegation.
            Ok(Some((_, Some(scope))))
                if self.session.scope != scope
                    || self.session.grant_revision < 1
                    || self.session.actor_kind != "user"
                    || self.session.actor_id != self.session.user_id =>
            {
                false
            }
            Ok(Some((json, _))) => serde_json::from_str::<crate::chat::FrozenSend>(&json)
                .is_ok_and(|f| {
                    f.harness_id == key.harness_id
                        && f.model_id == key.model_id
                        && f.generation == key.generation
                        && self.db.register(tx, self.session, self.now, f)
                }),
            Err(_) => false,
        }
    }

    fn now(&self) -> i64 {
        self.now
    }

    fn online(&self) -> bool {
        self.session.online
    }

    fn read_live(&self, key: &GrantKey) -> bool {
        if !self.session.has("external_read")
            || !self.session.has("read")
            || self.now >= self.session.grant_expires_at
            || !self.session.online
        {
            return false;
        }
        let env_info: Option<(i64, String)> = self
            .db
            .connection()
            .query_row(
                "SELECT generation, source_id FROM harness_env WHERE id=?1
                 AND source_id=?2 AND account_id=?3 AND profile_id=?4",
                params![
                    key.harness_id,
                    self.session.source_id,
                    self.session.account_id,
                    self.session.profile_id
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        let Some((env_gen, env_source)) = env_info else {
            return false;
        };
        if env_gen != key.generation {
            return false;
        }
        match effective_read_grant(
            self.db.connection(),
            Some(&env_source),
            &self.session.account_id,
            &self.session.profile_id,
            now_ms_of(self.now),
        ) {
            Some((revoked, expires_ms, _)) => !revoked && expires_ms > now_ms_of(self.now),
            None => false,
        }
    }

    fn material(&self, material_id: &str) -> Option<MaterialInfo> {
        if !crate::ledger::table_exists(self.db.connection(), "files_materials") {
            return None;
        }
        self.db
            .connection()
            .query_row(
                "SELECT s.state, m.version_id FROM files_materials m
                 JOIN files_sources s ON s.id=m.source_id WHERE m.id=?1",
                [material_id],
                |r| {
                    let state: String = r.get(0)?;
                    Ok(MaterialInfo {
                        state: match state.as_str() {
                            "available" => MaterialState::Available,
                            "revoked" => MaterialState::Withdrawn,
                            _ => MaterialState::Missing,
                        },
                        current_version_id: r.get(1)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }

    fn material_version(&self, material_id: &str, version_id: &str) -> MaterialState {
        if !crate::ledger::table_exists(self.db.connection(), "files_versions") {
            return MaterialState::Missing;
        }
        self.db
            .connection()
            .query_row(
                "SELECT s.state FROM files_versions v
                 JOIN files_materials m ON m.id=v.material_id
                 JOIN files_sources s ON s.id=m.source_id
                 WHERE v.material_id=?1 AND v.id=?2",
                params![material_id, version_id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .map(|s| match s.as_str() {
                "available" => MaterialState::Available,
                "revoked" => MaterialState::Withdrawn,
                _ => MaterialState::Missing,
            })
            .unwrap_or(MaterialState::Missing)
    }
}
