use super::MaterialsAccessAdapter;
use crate::compose::SessionPrincipal;
use crate::delivery::DeliveryApi;
use crate::materials::{AccessPort, AccessRequest, AccessVerdict};
use crate::project::AcceptanceFact;
use crate::project::AcceptanceQuery;
use crate::project::DecisionFact;
use crate::project::DeliveryEvidencePort;
use crate::project::DeliveryFact;
use crate::project::DeliveryQuery;
use crate::project::EndpointAccessPort;
use crate::project::Failure;
use crate::project::PortOutcome;
use crate::project::ReturnFact;
use crate::project::ReturnQuery;
use crate::project::TargetCatalogPort;
use crate::project::TargetFact;
use rusqlite::Connection;
use rusqlite::OptionalExtension;

pub struct ProjectAccessAdapter<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
}

impl ProjectAccessAdapter<'_> {
    pub(crate) fn require_current_read(&self) -> Result<(), Failure> {
        if !self.session.has("read") || self.session.grant_revision <= 0 {
            return Err(Failure::Denied);
        }
        let now: i64 = self
            .db
            .query_row("SELECT unixepoch()", [], |r| r.get(0))
            .map_err(|_| Failure::Denied)?;
        if self.session.grant_expires_at <= now {
            return Err(Failure::Expired);
        }
        Ok(())
    }

    pub(crate) fn require_project(&self, id: &str, write: bool) -> Result<(), Failure> {
        self.require_current_read()?;
        if !self.project_permitted(id.trim(), write) {
            return Err(Failure::Denied);
        }
        Ok(())
    }

    // Local projects have no implicit Participation row. The creation receipt
    // identifies their creator without copying the coordination ledger.
    // Participation permits reading the project. For a non-creator's edit,
    // the trusted write session must also be bound to this particular project.
    pub(crate) fn project_permitted(&self, id: &str, write: bool) -> bool {
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM project_requests
                 WHERE actor=?1 AND action='CreateProject' AND json_extract(result,'$.id')=?2)
             OR (?4 AND EXISTS(SELECT 1 FROM coordination_participation
                 WHERE subject_kind=?3 AND subject_id=?1 AND container_kind='Project'
                 AND container_id=?2 AND present=1))",
                rusqlite::params![
                    self.session.actor_id(),
                    id,
                    if self.session.actor_kind == "bot" {
                        "Bot"
                    } else {
                        "User"
                    },
                    !write || self.session.scope() == id,
                ],
                |r| r.get(0),
            )
            .unwrap_or(false)
    }

    fn bot_visible(&self, id: &str) -> Option<(bool, bool)> {
        self.db
            .query_row(
                "SELECT state FROM coordination_bot WHERE id=?1",
                [id],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .map(|state| match state.as_str() {
                "deleted" => (false, false),
                "enabled" => (self.session.has("read"), self.session.has("write")),
                _ => (self.session.has("read"), false),
            })
    }
}

impl EndpointAccessPort for ProjectAccessAdapter<'_> {
    fn visible(&self, kind: &str, id: &str) -> bool {
        if !self.session.has("read") {
            return false;
        }
        match kind {
            "Chat" => chat_fact(self.db, self.session, id).is_some(),
            "Bot" => self.bot_visible(id).is_some_and(|(v, _)| v),
            "User" => self.session.actor_id == id || id == self.session.user_id,
            _ => false,
        }
    }

    fn writable(&self, kind: &str, id: &str) -> bool {
        if !self.session.has("read") || !self.session.has("write") {
            return false;
        }
        match kind {
            "Chat" => chat_fact(self.db, self.session, id).is_some_and(|f| f.state == "active"),
            "Bot" => self.bot_visible(id).is_some_and(|(_, w)| w),
            "User" => self.session.actor_id == id || id == self.session.user_id,
            _ => false,
        }
    }
}

pub struct TargetCatalogAdapter<'a> {
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
}

// Match the Chat creation receipt used by event projections. A local id
// alone is insufficient after switching actor, account or profile.
fn chat_fact(db: &Connection, session: &SessionPrincipal, id: &str) -> Option<TargetFact> {
    db.query_row(
        "SELECT c.revision,c.state FROM chat_chats c WHERE c.id=?1
           AND NOT EXISTS (SELECT 1 FROM chat_tombstones t WHERE t.id=c.id)
           AND EXISTS (SELECT 1 FROM chat_requests q WHERE q.action='CreateChat'
               AND q.principal=?2 AND json_extract(q.result,'$.chat.id')=c.id)",
        rusqlite::params![id, crate::chat::principal_key(&session.chat_auth())],
        target_fact,
    )
    .ok()
}

fn target_fact(row: &rusqlite::Row<'_>) -> rusqlite::Result<TargetFact> {
    Ok(TargetFact {
        revision: row.get(0)?,
        state: row.get(1)?,
    })
}

impl TargetCatalogAdapter<'_> {
    fn source_fact(&self, id: &str) -> Option<TargetFact> {
        // Use the same target-specific read grant as BrowseMaterials. This is
        // a metadata check only, with no source I/O or disclosure permission.
        let access = MaterialsAccessAdapter {
            db: self.db,
            session: self.session,
            now: self
                .db
                .query_row("SELECT unixepoch()", [], |r| r.get(0))
                .ok()?,
        };
        let AccessVerdict::Granted { account_id, .. } = access.authorize(&AccessRequest {
            actor: self.session.actor_id().into(),
            action: "BrowseMaterials".into(),
            permission: "read".into(),
            source_id: Some(id.into()),
            object_id: Some(id.into()),
            scope_id: None,
            destination_id: None,
            purpose_id: None,
        }) else {
            return None;
        };
        self.db
            .query_row(
                "SELECT revision,state FROM files_sources
             WHERE id=?1 AND owner_actor=?2 AND owner_account=?3",
                rusqlite::params![id, self.session.actor_id(), account_id],
                target_fact,
            )
            .ok()
    }
}

impl TargetCatalogPort for TargetCatalogAdapter<'_> {
    fn target(&self, kind: &str, id: &str) -> Option<TargetFact> {
        if !self.session.has("read") {
            return None;
        }
        match kind {
            "Source" => self.source_fact(id),
            "Chat" => chat_fact(self.db, self.session, id),
            _ => None,
        }
    }
}

pub struct DeliveryEvidenceAdapter<'a> {
    pub(crate) api: &'a DeliveryApi,
    pub(crate) db: &'a Connection,
    pub(crate) session: &'a SessionPrincipal,
}

impl<'a> DeliveryEvidenceAdapter<'a> {
    pub fn for_core<P, W>(
        core: &'a crate::Core<P, W>,
        api: &'a DeliveryApi,
        session: &'a SessionPrincipal,
    ) -> Self {
        Self {
            api,
            db: &core.db,
            session,
        }
    }
}

impl DeliveryEvidencePort for DeliveryEvidenceAdapter<'_> {
    fn check_delivery(&self, query: &DeliveryQuery) -> PortOutcome<DeliveryFact> {
        if !self.session.has("read") || !self.session.has("write") {
            return PortOutcome::Rejected("会话读写权限已撤回".to_string());
        }
        match self.api.evidence_delivery(self.db, &query.delivery_id) {
            Err(_) => PortOutcome::Unavailable,
            Ok(None) => PortOutcome::Rejected("交付不存在".to_string()),
            Ok(Some(row)) => {
                if row.superseded {
                    return PortOutcome::Rejected("交付已被替代".to_string());
                }
                if row.revision != query.delivery_revision {
                    return PortOutcome::Rejected("交付修订不匹配".to_string());
                }
                if row.version != query.version {
                    return PortOutcome::Rejected("交付版本不匹配".to_string());
                }
                if !row.task_ids.iter().any(|t| t == &query.task_id) {
                    return PortOutcome::Rejected("交付不含该任务".to_string());
                }
                PortOutcome::Verified(DeliveryFact {
                    revision: row.revision,
                    version: row.version,
                    task_ids: row.task_ids,
                    criteria: row.criteria,
                })
            }
        }
    }

    fn check_acceptance(&self, query: &AcceptanceQuery) -> PortOutcome<AcceptanceFact> {
        if !self.session.has("read") || !self.session.has("write") {
            return PortOutcome::Rejected("会话读写权限已撤回".to_string());
        }
        let delivery = match self.api.evidence_delivery(self.db, &query.delivery_id) {
            Err(_) => return PortOutcome::Unavailable,
            Ok(None) => return PortOutcome::Rejected("交付不存在".to_string()),
            Ok(Some(row)) => row,
        };
        if delivery.superseded
            || delivery.version != query.version
            || !delivery.task_ids.iter().any(|t| t == &query.task_id)
        {
            return PortOutcome::Rejected("交付版本/任务不匹配或已被替代".to_string());
        }
        let mut criteria: Vec<String> = Vec::new();
        for c in [query.criteria.clone(), delivery.criteria.clone()] {
            if !c.trim().is_empty() && !criteria.contains(&c) {
                criteria.push(c);
            }
        }
        let mut decisions = Vec::new();
        for crit in criteria {
            match self
                .api
                .evidence_points_for_criterion(self.db, &query.delivery_id, &crit)
            {
                Err(_) => return PortOutcome::Unavailable,
                Ok((total, rows)) => {
                    if total == 0 {
                        return PortOutcome::Rejected(format!("标准 {crit} 无判断点"));
                    }
                    if rows.len() as i64 != total {
                        return PortOutcome::Rejected(format!("标准 {crit} 存在未判断的点"));
                    }
                    for row in rows {
                        let accepted = row.is_current
                            && !row.superseded_decision
                            && row.point_state == "accepted"
                            && row.action == "accept";
                        decisions.push(DecisionFact {
                            point_id: row.point_id,
                            point_revision: row.point_revision,
                            decision_id: row.decision_id,
                            decision_revision: row.decision_revision,
                            criterion: row.criterion,
                            accepted,
                        });
                    }
                }
            }
        }
        PortOutcome::Verified(AcceptanceFact {
            delivery_revision: delivery.revision,
            decisions,
        })
    }

    fn check_return(&self, query: &ReturnQuery) -> PortOutcome<ReturnFact> {
        if !self.session.has("read") || !self.session.has("write") {
            return PortOutcome::Rejected("会话读写权限已撤回".to_string());
        }
        let delivery = match self.api.evidence_delivery(self.db, &query.delivery_id) {
            Err(_) => return PortOutcome::Unavailable,
            Ok(None) => return PortOutcome::Rejected("交付不存在".to_string()),
            Ok(Some(row)) => row,
        };
        if !delivery.task_ids.iter().any(|t| t == &query.task_id) {
            return PortOutcome::Verified(ReturnFact {
                decision_revision: 0,
                point_id: String::new(),
                returned: false,
            });
        }
        match self
            .api
            .evidence_decision_by_id(self.db, &query.decision_id)
        {
            Err(_) => PortOutcome::Unavailable,
            Ok(None) => PortOutcome::Rejected("决定不存在".to_string()),
            Ok(Some(dec)) => {
                let returned = dec.is_current
                    && !dec.superseded_decision
                    && dec.delivery_id == query.delivery_id
                    && dec.action == "return"
                    && dec.point_state == "returned"
                    && (dec.version == query.version || delivery.version == query.version);
                PortOutcome::Verified(ReturnFact {
                    decision_revision: dec.decision_revision,
                    point_id: dec.point_id,
                    returned,
                })
            }
        }
    }
}
