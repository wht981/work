use super::{CoordFactsAdapter, SessionPrincipal};
use crate::coordination::ActorContext;
use crate::harness::{BotEnvironment, ClientObservation, ModelSelection};
use handoff::api::{code, coordination::ReadCoordination, ApiError};
use rusqlite::OptionalExtension;
use std::path::Path;

impl CoordFactsAdapter<'_> {
    fn session_actor(&self, actor: &ActorContext) -> bool {
        self.actor_ok(actor)
            && actor.actor_kind == self.session.actor_kind
            && actor.source_id == self.session.source_id
            && actor.account_id == self.session.account_id
            && actor.profile_id == self.session.profile_id
            && !actor.user_id.trim().is_empty()
            && !actor.source_id.trim().is_empty()
            && !actor.account_id.trim().is_empty()
            && !actor.profile_id.trim().is_empty()
    }

    fn current_session(&self, actor: &ActorContext, now_ms: i64) -> bool {
        self.session_actor(actor)
            && self.session.grant_revision > 0
            && now_ms.div_euclid(1000) < self.session.grant_expires_at
    }

    fn run_ids(&self, bot_id: &str) -> Option<(Vec<String>, Vec<String>)> {
        use crate::dispatch::{
            RUN_ACCEPTED, RUN_FAILED, RUN_INTERRUPTED, RUN_NOT_SENT, RUN_SUCCEEDED, RUN_UNKNOWN,
        };
        let mut query = self
            .db
            .prepare("SELECT id,state FROM dispatch_run WHERE bot_id=?1 ORDER BY id")
            .ok()?;
        let mut rows = query.query([bot_id]).ok()?;
        let (mut inflight, mut retained) = (vec![], vec![]);
        while let Some(row) = rows.next().ok()? {
            let id: String = row.get(0).ok()?;
            let state: String = row.get(1).ok()?;
            match state.as_str() {
                RUN_UNKNOWN | RUN_ACCEPTED => inflight.push(id.clone()),
                RUN_NOT_SENT | RUN_SUCCEEDED | RUN_FAILED | RUN_INTERRUPTED => {}
                _ => return None,
            }
            retained.push(id);
        }
        Some((inflight, retained))
    }

    fn assigned_tasks(&self, bot_id: &str) -> Option<Vec<String>> {
        let mut stmt = self
            .db
            .prepare(
                // An orphan assignment yields NULL, failing the whole read.
                "SELECT t.id FROM project_task_links l
                 LEFT JOIN project_tasks t ON t.id=l.task_id
                 WHERE l.target_kind='Bot' AND l.target_id=?1 AND l.mark='assigned'
                   AND (t.id IS NULL OR (t.removed=0 AND t.phase NOT IN ('completed','cancelled')))
                 ORDER BY l.task_id",
            )
            .ok()?;
        let rows = stmt.query_map([bot_id], |r| r.get(0)).ok()?;
        rows.collect::<rusqlite::Result<_>>().ok()
    }
}

impl crate::coordination::CoordinationFactsPort for CoordFactsAdapter<'_> {
    fn verified_user(&self, user_id: &str) -> Option<handoff::api::coordination::User> {
        self.inputs
            .users
            .iter()
            .find(|u| u.id == user_id)
            .cloned()
            .or_else(|| {
                (user_id == self.session.user_id && self.session.actor_kind == "user").then(|| {
                    handoff::api::coordination::User {
                        id: user_id.to_string(),
                        name: user_id.to_string(),
                        revision: 1,
                    }
                })
            })
    }

    fn bot_management_grant_valid(&self, actor: &ActorContext, now_ms: i64) -> bool {
        actor.actor_kind == "user" && self.current_session(actor, now_ms)
    }

    fn can_create_bot(&self, actor: &ActorContext) -> bool {
        self.has_perm(actor, "write") && actor.actor_kind == "user"
    }

    fn can_manage_bot(&self, actor: &ActorContext, owner_id: &str) -> bool {
        self.session_actor(actor)
            && actor.actor_kind == "user"
            && self.session.actor_id == owner_id
            && actor.user_id == owner_id
            && actor.has("write")
            && self.session.has("write")
    }

    fn can_enable_bot(&self, actor: &ActorContext, _bot_id: &str) -> bool {
        self.has_perm(actor, "write")
    }

    fn can_manage_team(&self, actor: &ActorContext, owner_id: &str) -> bool {
        self.has_perm(actor, "write") && actor.user_id == owner_id
    }

    fn can_manage_participation(
        &self,
        actor: &ActorContext,
        _subject_kind: &str,
        _subject_id: &str,
        container_kind: &str,
        container_id: &str,
    ) -> bool {
        if !self.has_perm(actor, "write") {
            return false;
        }
        // Explicit management qualification: host-listed container id or a
        // session explicitly bound to this exact container id (non-deleted).
        if self.inputs.manageable_containers.contains(container_id) {
            return true;
        }
        if !container_id.trim().is_empty() && container_id == self.session.scope {
            if let Some(f) = self.container_fact(container_kind, container_id) {
                if !f.deleted {
                    return true;
                }
            }
        }
        if container_kind == "Team" {
            return self
                .db
                .query_row(
                    "SELECT owner_id FROM coordination_team WHERE id=?1",
                    [container_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten()
                .is_some_and(|owner| owner == actor.user_id);
        }
        false
    }

    fn can_read_scope(&self, actor: &ActorContext, scope_ref: &str) -> bool {
        self.can_read_scope_inner(actor, scope_ref)
    }

    fn can_write_scope(&self, actor: &ActorContext, scope_ref: &str) -> bool {
        self.can_read_scope_inner(actor, scope_ref)
            && self.has_perm(actor, "write")
            && (scope_ref == self.session.scope || self.inputs.writable_scopes.contains(scope_ref))
    }

    fn can_propose_for(&self, actor: &ActorContext, user_id: &str, scope_ref: &str) -> bool {
        self.can_read_scope_inner(actor, scope_ref) && actor.user_id == user_id
    }

    fn object_visible(&self, actor: &ActorContext, kind: &str, id: &str) -> bool {
        if !self.has_perm(actor, "read") {
            return false;
        }
        match kind {
            "Bot" => self
                .db
                .query_row(
                    "SELECT state FROM coordination_bot WHERE id=?1",
                    [id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten()
                .is_some_and(|s| s != "deleted"),
            "CoordinationProposal" => self
                .db
                .query_row(
                    "SELECT user_id, scope_ref FROM coordination_proposal WHERE id=?1",
                    [id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()
                .ok()
                .flatten()
                .is_some_and(|(owner, scope)| {
                    owner == actor.user_id || self.can_read_scope_inner(actor, &scope)
                }),
            _ => self.can_read_scope_inner(actor, id),
        }
    }

    fn can_read_bot_config(&self, actor: &ActorContext, bot_id: &str) -> bool {
        self.object_visible(actor, "Bot", bot_id)
    }

    fn in_scope(&self, container_kind: &str, container_id: &str, scope_ref: &str) -> bool {
        // Membership-of-scope fact: only an explicit container-id match (or a
        // host container->scope binding from container_scope_bindings). Never
        // return a blanket true merely because scope_ref == session.scope.
        if container_id == scope_ref {
            return true;
        }
        self.inputs
            .container_scope_bindings
            .get(&(container_kind.to_string(), container_id.to_string()))
            .is_some_and(|bound_scope| bound_scope == scope_ref)
    }

    fn container_fact(
        &self,
        container_kind: &str,
        container_id: &str,
    ) -> Option<crate::coordination::ContainerFact> {
        match container_kind {
            "Project" => self
                .db
                .query_row(
                    "SELECT revision, removed FROM project_projects WHERE id=?1",
                    [container_id],
                    |r| {
                        Ok(crate::coordination::ContainerFact {
                            revision: r.get(0)?,
                            deleted: r.get::<_, bool>(1)?,
                        })
                    },
                )
                .optional()
                .ok()
                .flatten(),
            "Chat" => self
                .db
                .query_row(
                    "SELECT c.revision FROM chat_chats c WHERE c.id=?1 AND NOT EXISTS (SELECT 1 FROM chat_tombstones t WHERE t.id=c.id)",
                    [container_id],
                    |r| {
                        Ok(crate::coordination::ContainerFact {
                            revision: r.get(0)?,
                            deleted: false,
                        })
                    },
                )
                .optional()
                .ok()
                .flatten(),
            _ => None,
        }
    }

    fn scope_contains(&self, outer_scope: &str, inner_scope: &str) -> bool {
        outer_scope == inner_scope || outer_scope == self.session.scope
    }

    fn bot_config_draft(&self, config_ref: &str) -> Option<crate::coordination::BotConfigDraft> {
        self.inputs.config_drafts.get(config_ref).cloned()
    }

    fn model_in_harness(&self, harness_id: &str, model_ref: &str) -> bool {
        // The legacy facts port carries no timestamp. Use the trusted
        // local clock here, never a timestamp from the configuration.
        let Ok(elapsed) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) else {
            return false;
        };
        let Ok(now_ms) = i64::try_from(elapsed.as_millis()) else {
            return false;
        };
        let session = self.session;
        session.has("read")
            && session.online
            && session.grant_revision > 0
            && now_ms.div_euclid(1000) < session.grant_expires_at
            && crate::harness::bot_model_in_catalog(
                self.db,
                now_ms,
                (
                    session.source_id(),
                    session.account_id(),
                    session.profile_id(),
                ),
                session.scope(),
                harness_id,
                model_ref,
            )
            .unwrap_or(false)
    }

    fn memory_grant_valid(&self, actor: &ActorContext, now_ms: i64) -> bool {
        self.current_session(actor, now_ms)
    }

    fn memory_draft(&self, draft_ref: &str) -> Option<crate::coordination::MemoryDraft> {
        self.inputs.memory_drafts.get(draft_ref).cloned()
    }

    fn source_access(
        &self,
        actor: &ActorContext,
        source_ref: &str,
        scope_ref: &str,
    ) -> crate::coordination::SourceAccess {
        let denied = crate::coordination::SourceAccess {
            readable: false,
            versioned: false,
            revoked: false,
        };
        if !self.can_read_scope_inner(actor, scope_ref) {
            return denied;
        }
        self.db
            .query_row(
                "SELECT state, revision FROM files_sources WHERE id=?1",
                [source_ref],
                |r| {
                    let state: String = r.get(0)?;
                    let rev: i64 = r.get(1)?;
                    Ok(crate::coordination::SourceAccess {
                        readable: state == "available" && self.session.has("read"),
                        versioned: rev >= 1,
                        revoked: state == "revoked",
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(denied)
    }

    fn can_write_memory(&self, actor: &ActorContext, _bot_id: &str, owner_id: &str) -> bool {
        self.has_perm(actor, "write") && actor.user_id == owner_id
    }

    fn can_read_memory(&self, actor: &ActorContext, _bot_id: &str, scope_ref: &str) -> bool {
        self.can_read_scope_inner(actor, scope_ref)
    }

    fn proposal_draft(&self, draft_ref: &str) -> Option<crate::coordination::ProposalDraft> {
        self.inputs.proposal_drafts.get(draft_ref).cloned()
    }

    fn verify_origin(
        &self,
        actor: &ActorContext,
        origin_kind: &str,
        origin_ref: &str,
        _bot_id: Option<&str>,
    ) -> bool {
        if !self.actor_ok(actor) {
            return false;
        }
        if self
            .inputs
            .trusted_origins
            .contains(&(origin_kind.to_string(), origin_ref.to_string()))
        {
            return true;
        }
        if matches!(origin_kind, "tool" | "director") {
            return self.origin_run_id(origin_ref).is_some();
        }
        origin_kind == "local" && actor.actor_kind == "user"
    }

    fn origin_run_id(&self, origin_ref: &str) -> Option<String> {
        let db_hit: Option<String> = self
            .db
            .query_row(
                "SELECT id FROM dispatch_run WHERE id=?1 OR native_run_id=?1 LIMIT 1",
                [origin_ref],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        db_hit
    }

    fn evidence_readable(&self, actor: &ActorContext, evidence_ref: &str) -> bool {
        if !self.has_perm(actor, "read") {
            return false;
        }
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM dapi_evidence WHERE id=?1) OR EXISTS(SELECT 1 FROM files_references WHERE id=?1)",
                [evidence_ref],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
    }

    fn input_ref_version(
        &self,
        actor: &ActorContext,
        input_ref: &str,
    ) -> Option<crate::coordination::InputRefFact> {
        if !self.has_perm(actor, "read") {
            return None;
        }
        let via_ref: Option<(String, String)> = self
            .db
            .query_row(
                "SELECT r.version_id, s.state FROM files_references r
                 JOIN files_sources s ON s.id=r.source_id WHERE r.id=?1 AND r.state != 'removed'",
                [input_ref],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        if let Some((version, state)) = via_ref {
            return Some(crate::coordination::InputRefFact {
                version,
                readable: state == "available",
                revoked: state == "revoked",
            });
        }
        self.db
            .query_row(
                "SELECT v.id, s.state FROM files_versions v
                 JOIN files_materials m ON m.id=v.material_id
                 JOIN files_sources s ON s.id=m.source_id WHERE v.id=?1",
                [input_ref],
                |r| {
                    Ok(crate::coordination::InputRefFact {
                        version: r.get(0)?,
                        readable: r.get::<_, String>(1)? == "available",
                        revoked: false,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }

    fn limit_fact(&self, limit_ref: &str) -> Option<crate::coordination::LimitFact> {
        if let Ok(rem) = self.db.query_row(
            "SELECT remaining FROM dispatch_scope_limit WHERE scope_id=?1",
            [limit_ref],
            |r| r.get::<_, i64>(0),
        ) {
            return Some(crate::coordination::LimitFact {
                valid: rem > 0,
                remaining_attempts: rem,
                chain_remaining_attempts: rem,
            });
        }
        if let Ok(rem) = self.db.query_row(
            "SELECT remaining FROM dispatch_budget_pool WHERE pool_id=?1",
            [limit_ref],
            |r| r.get::<_, i64>(0),
        ) {
            return Some(crate::coordination::LimitFact {
                valid: rem > 0,
                remaining_attempts: rem,
                chain_remaining_attempts: rem,
            });
        }
        self.inputs.limits.get(limit_ref).cloned()
    }

    fn target_fact(
        &self,
        actor: &ActorContext,
        target_ref: &str,
    ) -> Option<crate::coordination::TargetRefFact> {
        if !self.actor_ok(actor) {
            return None;
        }
        let version: Option<String> = self
            .db
            .query_row(
                "SELECT current_version FROM dispatch_target WHERE target_id=?1",
                [target_ref],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
            .or_else(|| {
                self.db
                    .query_row(
                        "SELECT version FROM project_tasks WHERE id=?1 AND removed=0",
                        [target_ref],
                        |r| r.get::<_, Option<String>>(0),
                    )
                    .optional()
                    .ok()
                    .flatten()
                    .flatten()
            });
        if let Some(v) = version {
            return Some(crate::coordination::TargetRefFact {
                valid: true,
                version: Some(v),
            });
        }
        self.inputs.targets.get(target_ref).cloned()
    }

    fn return_scope_valid(&self, return_scope_ref: &str) -> bool {
        !return_scope_ref.trim().is_empty()
            && (return_scope_ref == self.session.scope
                || self.inputs.return_scopes.contains(return_scope_ref))
    }

    fn return_scope_allows(
        &self,
        return_scope_ref: &str,
        req: &handoff::api::execution::ReturnToolResult,
    ) -> bool {
        self.inputs.allowed_returns.iter().any(|t| {
            t.0 == return_scope_ref
                && t.1 == req.run_id
                && t.2 == req.call_id
                && t.3 == req.review_run_id
                && t.4 == req.delivery_id
                && t.5 == req.version
        })
    }

    fn step_delivery(&self, step_id: &str) -> Option<crate::coordination::StepDeliveryFact> {
        self.inputs.step_deliveries.get(step_id).cloned()
    }

    fn delivery_version(&self, delivery_id: &str) -> Option<String> {
        self.db
            .query_row(
                "SELECT version FROM dapi_deliveries WHERE id=?1",
                [delivery_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    fn rule_authorized(&self, trigger_ref: &str, delivery_id: &str, version: &str) -> bool {
        self.inputs.rules.contains(&(
            trigger_ref.to_string(),
            delivery_id.to_string(),
            version.to_string(),
        ))
    }

    fn bot_deletion_facts(
        &self,
        bot_id: &str,
    ) -> Option<(Vec<String>, Vec<String>, Vec<String>, Vec<String>)> {
        // Join the lifecycle writer's transaction. Standalone reads also need
        // one snapshot across both tables and immutable host inputs.
        let snapshot = if self.db.is_autocommit() {
            Some(self.db.unchecked_transaction().ok()?)
        } else {
            None
        };
        let (inflight, retained) = self.run_ids(bot_id)?;
        let tasks = self.assigned_tasks(bot_id)?;
        let automations = self.bot_automations(bot_id);
        let mut ids = retained.iter().chain(&tasks).chain(&automations);
        if bot_id.trim().is_empty() || ids.any(|id| id.trim().is_empty()) {
            return None;
        }
        if let Some(tx) = snapshot {
            tx.commit().ok()?;
        }
        Some((inflight, tasks, automations, retained))
    }

    fn bot_inflight_runs(&self, bot_id: &str) -> Vec<String> {
        self.run_ids(bot_id).map(|(ids, _)| ids).unwrap_or_default()
    }

    fn bot_unhandled_tasks(&self, bot_id: &str) -> Vec<String> {
        self.assigned_tasks(bot_id).unwrap_or_default()
    }

    fn bot_automations(&self, bot_id: &str) -> Vec<String> {
        self.inputs
            .automations
            .get(bot_id)
            .cloned()
            .unwrap_or_default()
    }

    fn proposal_reminder_blocked(
        &self,
        _actor: &ActorContext,
        proposal_id: &str,
    ) -> Option<String> {
        self.inputs.reminder_blocks.get(proposal_id).cloned()
    }
}

impl<P, W> crate::Core<P, W> {
    /// Read precisely the version pinned by Chat. Coordination owns the
    /// configuration and state, dispatch must still recheck authorization.
    /// No route or permission is created here.
    pub fn compose_bot_environment(
        &self,
        session: &SessionPrincipal,
        now: &str,
        (bot_id, version): (&str, i64),
        selection: &ModelSelection,
        allowed: &[(&str, &Path)],
        client: &ClientObservation<'_>,
    ) -> Result<BotEnvironment, ApiError> {
        session.require("read")?;
        let env = &selection.basis().harness;
        if !session.online
            || session.grant_revision < 1
            || session.scope != selection.basis().scope.scope_id
            || session.source_id != env.source_id
            || session.account_id != env.account_id
            || session.profile_id != env.profile_id
        {
            return Err(ApiError::new(
                code::NOT_PERMITTED,
                "当前会话无法核实所选环境。",
                None,
                &["重新核对账号和档案"],
            ));
        }
        let deadline = crate::chat::iso8601(session.grant_expires_at);
        BotEnvironment::check_session(now, &deadline)?;
        let view = self.compose_read_coordination(
            session,
            &super::CoordHostInputs::default(),
            now,
            &ReadCoordination {
                scope_ref: session.scope.clone(),
                view: "config".into(),
                target_ref: Some(bot_id.into()),
                page_ref: None,
            },
        )?;
        if !view
            .bots
            .iter()
            .any(|bot| bot.id == bot_id && bot.state == crate::coordination::BOT_ENABLED)
        {
            return Err(ApiError::new(
                code::NOT_PERMITTED,
                "当前 Bot 不可选择。",
                None,
                &["重新核对 Bot 状态"],
            ));
        }
        let config = view
            .configs
            .iter()
            .find(|config| config.bot_id == bot_id && config.version == version)
            .ok_or_else(|| {
                ApiError::new(
                    code::REVISION_MISMATCH,
                    "找不到指定的 Bot 配置版本。",
                    None,
                    &["重新选择配置版本"],
                )
            })?;
        let basis = self.harness_check_model(now, selection, allowed, client, None)?;
        BotEnvironment::checked(config, selection, basis, &deadline)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::CoordHostInputs;
    use crate::coordination::CoordinationFactsPort;

    fn owner() -> SessionPrincipal {
        SessionPrincipal::for_user("u", "s", "a", "p", "arc", "scope", &["read", "write"])
    }

    #[test]
    fn bot_management_is_bound_to_the_human_session() {
        let core = crate::Core::memory().unwrap();
        let inputs = CoordHostInputs::default();
        let user = owner();
        let bot = owner().as_bot_actor("agent");
        let user_facts = CoordFactsAdapter::for_core(&core, &user, &inputs);
        let bot_facts = CoordFactsAdapter::for_core(&core, &bot, &inputs);
        assert!(user_facts.can_manage_bot(&user.actor_context(), "u"));
        assert!(!user_facts.can_manage_bot(&user.actor_context(), "other"));
        assert!(!user_facts.can_manage_bot(&bot.actor_context(), "u"));
        assert!(!bot_facts.can_manage_bot(&bot.actor_context(), "u"));
        assert!(!bot_facts.can_manage_bot(&user.actor_context(), "u"));
    }

    #[test]
    fn memory_grant_checks_session_identity_read_revision_and_exact_expiry() {
        let core = crate::Core::memory().unwrap();
        let inputs = CoordHostInputs::default();
        let user = owner().with_grant_expiry(1, 3);
        let facts = CoordFactsAdapter::for_core(&core, &user, &inputs);
        let actor = user.actor_context();
        assert!(facts.memory_grant_valid(&actor, 2999));
        assert!(!facts.memory_grant_valid(&actor, 3000));
        assert!(!facts.memory_grant_valid(&actor, 3001));
        for invalid in [
            owner().with_grant_expiry(0, 3),
            owner().with_grant_expiry(-1, 3),
            owner().without_permission("read"),
        ] {
            assert!(!CoordFactsAdapter::for_core(&core, &invalid, &inputs)
                .memory_grant_valid(&actor, 2999));
        }
        for change in [
            (|a: &mut ActorContext| a.verified = false) as fn(&mut ActorContext),
            |a| a.user_id.push('x'),
            |a| a.source_id.push('x'),
            |a| a.account_id.push('x'),
            |a| a.profile_id.push('x'),
            |a| a.actor_kind = "bot".into(),
            |a| a.permissions.clear(),
        ] {
            let mut other = actor.clone();
            change(&mut other);
            assert!(!facts.memory_grant_valid(&other, 2999));
        }
    }

    #[test]
    fn deletion_snapshot_keeps_terminal_attempt_identity_and_current_blockers() {
        let path = std::env::temp_dir().join(format!("bot-facts-{}.db", std::process::id()));
        std::fs::File::create_new(&path).unwrap();
        let core = crate::Core::open(&path).unwrap();
        let user = owner();
        let mut inputs = CoordHostInputs::default();
        let autos = vec!["auto".to_owned()];
        inputs.automations.insert("b".into(), autos.clone());
        let facts = CoordFactsAdapter::for_core(&core, &user, &inputs);
        let read = || facts.bot_deletion_facts("b").unwrap();
        assert_eq!(read(), (vec![], vec![], autos.clone(), vec![]));
        let tx = core.db.unchecked_transaction().unwrap();
        tx.execute_batch(
            "INSERT INTO dispatch_run(id,request_id,revision,state,actor_id,scope_id,grant_id,
                target_version,origin_id,bot_id,source_id,account_id,profile_id,route_ref,
                generation,action,created_at,writer_held)
             VALUES ('r1','q',1,'unknown','u','s','g','v','o','b','s','a','p','r',1,'send','t',1),
                    ('r2','q2',1,'accepted','u','s','g','v','o','other','s','a','p','r2',1,'send','t',1);
             INSERT INTO project_tasks(id,title,revision,phase,criteria,review_required)
             VALUES ('t','task',1,'active','',0);
             INSERT INTO project_task_links VALUES ('t','Bot','b','assigned',1);"
        ).unwrap();
        assert_eq!(read().0, ["r1"]);
        assert_eq!(read().1, ["t"]);
        assert_eq!(facts.bot_deletion_facts("other").unwrap().0, ["r2"]);
        tx.execute_batch(
            "UPDATE dispatch_run SET state='succeeded',writer_held=0 WHERE id='r1';
             UPDATE project_tasks SET phase='completed';",
        )
        .unwrap();
        tx.commit().unwrap();
        drop(core);
        let core = crate::Core::open(&path).unwrap();
        let facts = CoordFactsAdapter::for_core(&core, &user, &inputs);
        let read = || facts.bot_deletion_facts("b").unwrap();
        assert_eq!(read(), (vec![], vec![], autos, vec!["r1".into()]));
        core.db
            .execute("UPDATE dispatch_run SET id='replacement' WHERE id='r1'", [])
            .unwrap();
        assert_eq!(read().3, ["replacement"]);
        core.db
            .execute("UPDATE dispatch_run SET id=x'ff' WHERE bot_id='b'", [])
            .unwrap();
        assert!(facts.bot_deletion_facts("b").is_none());
        drop(core);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn deletion_snapshot_rejects_unreadable_rows_and_missing_tables() {
        let core = crate::Core::memory().unwrap();
        let user = owner();
        let inputs = CoordHostInputs::default();
        let facts = CoordFactsAdapter::for_core(&core, &user, &inputs);
        let read = || facts.bot_deletion_facts("b");
        assert_eq!(read(), Some(Default::default()));
        for sql in [
            "DROP TABLE dispatch_run",
            "DROP TABLE project_tasks",
            "DROP TABLE project_task_links",
            "INSERT INTO project_task_links VALUES ('missing','Bot','b','assigned',1)",
            "INSERT INTO project_tasks(id,title,revision,phase,criteria,review_required)
             VALUES (x'ff','task',1,'active','',0);
             INSERT INTO project_task_links VALUES (x'ff','Bot','b','assigned',1);",
        ] {
            let tx = core.db.unchecked_transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            assert_eq!(read(), None);
            tx.rollback().unwrap();
            assert_eq!(read(), Some(Default::default()));
        }
    }
}
