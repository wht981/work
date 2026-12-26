use crate::compose::SessionPrincipal;
use crate::delivery::DeliveryApi;
use crate::project::AcceptanceFact;
use crate::project::AcceptanceQuery;
use crate::project::DecisionFact;
use crate::project::DeliveryEvidencePort;
use crate::project::DeliveryFact;
use crate::project::DeliveryQuery;
use crate::project::EndpointAccessPort;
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
            "Chat" => self
                .db
                .query_row(
                    "SELECT 1 FROM chat_chats c WHERE c.id=?1 AND NOT EXISTS (SELECT 1 FROM chat_tombstones t WHERE t.id=c.id)",
                    [id],
                    |_| Ok(()),
                )
                .optional()
                .ok()
                .flatten()
                .is_some(),
            "Bot" => self.bot_visible(id).is_some_and(|(v, _)| v),
            "User" => self.session.actor_id == id || id == self.session.user_id,
            _ => false,
        }
    }

    fn writable(&self, kind: &str, id: &str) -> bool {
        if !self.visible(kind, id) || !self.session.has("write") {
            return false;
        }
        match kind {
            "Chat" => self
                .db
                .query_row("SELECT state FROM chat_chats WHERE id=?1", [id], |r| {
                    r.get::<_, String>(0)
                })
                .optional()
                .ok()
                .flatten()
                .is_some_and(|s| s == "active"),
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

impl TargetCatalogPort for TargetCatalogAdapter<'_> {
    fn target(&self, kind: &str, id: &str) -> Option<TargetFact> {
        if !self.session.has("read") {
            return None;
        }
        match kind {
            "Source" => self
                .db
                .query_row(
                    "SELECT revision, state FROM files_sources WHERE id=?1",
                    [id],
                    |r| {
                        Ok(TargetFact {
                            revision: r.get(0)?,
                            state: r.get(1)?,
                        })
                    },
                )
                .optional()
                .ok()
                .flatten(),
            "Chat" => {
                let tombstoned: bool = self
                    .db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM chat_tombstones WHERE id=?1)",
                        [id],
                        |r| r.get(0),
                    )
                    .unwrap_or(true);
                if tombstoned {
                    return None;
                }
                self.db
                    .query_row(
                        "SELECT revision, state FROM chat_chats WHERE id=?1",
                        [id],
                        |r| {
                            Ok(TargetFact {
                                revision: r.get(0)?,
                                state: r.get(1)?,
                            })
                        },
                    )
                    .optional()
                    .ok()
                    .flatten()
            }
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
