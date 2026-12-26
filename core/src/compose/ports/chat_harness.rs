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

pub struct ChatHarnessAdapter<'a> {
    pub(crate) db: &'a Connection,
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
        let model_key = key.model_id.clone().unwrap_or_default();
        let now_ms = now_ms_of(self.now);
        let extra = if require_fresh {
            "AND g.revoked=0 AND g.spent_by IS NULL AND g.expires_at_ms>?4"
        } else {
            ""
        };
        let sql = format!(
            "SELECT b.grant_id, b.scope_id FROM compose_grant_binding b
             JOIN dispatch_grant g ON g.id=b.grant_id
             WHERE b.harness_id=?1 AND b.model_id=?2 AND b.generation=?3 {extra}
             ORDER BY (g.spent_by IS NULL AND g.revoked=0 AND g.expires_at_ms>?4) DESC, b.rowid ASC
             LIMIT 1"
        );
        if require_fresh {
            db.query_row(
                &sql,
                params![key.harness_id, model_key, key.generation, now_ms],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .ok()
            .flatten()
        } else {
            db.query_row(
                &sql,
                params![key.harness_id, model_key, key.generation, now_ms],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .ok()
            .flatten()
        }
    }
}

impl ChatHarnessPort for ChatHarnessAdapter<'_> {
    fn route(&self, route_id: &str) -> Option<RouteSnapshot> {
        if !crate::ledger::table_exists(self.db, "harness_route") {
            return None;
        }
        let row: Option<(RouteSnapshot, i64, String)> = self
            .db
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
        if let Ok(loc) = self.db.query_row(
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
        let (grant_id, _) = self.best_binding(self.db, key, false)?;
        let (revoked, expires_ms, spent): (bool, i64, Option<String>) = self
            .db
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
        if !self.session.has("execute") {
            return false;
        }
        let Some((grant_id, scope_id)) = self.best_binding(tx, key, true) else {
            return false;
        };
        tx.execute(
            "INSERT INTO compose_key_reservation(harness_id, model_id, generation, grant_id, scope_id)
             VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(harness_id, model_id, generation) DO UPDATE SET
                grant_id=excluded.grant_id, scope_id=excluded.scope_id",
            params![
                key.harness_id,
                key.model_id.clone().unwrap_or_default(),
                key.generation,
                grant_id,
                scope_id
            ],
        )
        .is_ok()
    }

    fn now(&self) -> i64 {
        self.now
    }

    fn online(&self) -> bool {
        self.session.online
    }

    fn read_live(&self, key: &GrantKey) -> bool {
        if !self.session.has("external_read") || !self.session.online {
            return false;
        }
        let env_info: Option<(i64, String)> = self
            .db
            .query_row(
                "SELECT generation, source_id FROM harness_env WHERE id=?1",
                [&key.harness_id],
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
            self.db,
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
        if !crate::ledger::table_exists(self.db, "files_materials") {
            return None;
        }
        self.db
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
        if !crate::ledger::table_exists(self.db, "files_versions") {
            return MaterialState::Missing;
        }
        self.db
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
