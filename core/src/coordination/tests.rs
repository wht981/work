use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};

use handoff::api::code;
use handoff::api::coordination::*;
use handoff::api::execution::{ReconcileToolReturn, ReturnToolResult, Run, ToolReturn};
use handoff::api::ApiError;
use rusqlite::Connection;

use super::domain::principal_key;
use super::*;

mod return_history;

struct FactsState {
    users: HashMap<String, User>,
    invisible_bots_for: HashMap<String, HashSet<String>>,
    invisible_proposals_for: HashMap<String, HashSet<String>>,
    allow_create_bot: bool,
    extra_bot_managers: HashSet<(String, String)>,
    denied_bot_manage_users: HashSet<String>,
    deny_enable_bots: HashSet<String>,
    team_manage_denied: HashSet<String>,
    part_manage_ok: bool,
    part_denied_containers: HashSet<String>,
    read_scopes: HashSet<String>,
    write_scopes: HashSet<String>,
    propose_for_pairs: HashSet<(String, String)>,
    visible_objects: HashSet<(String, String)>,
    container_scopes: HashMap<(String, String), String>,
    containers: HashMap<(String, String), ContainerFact>,
    scope_contains: HashSet<(String, String)>,
    config_drafts: HashMap<String, BotConfigDraft>,
    models: HashSet<(String, String)>,
    memory_drafts: HashMap<String, MemoryDraft>,
    sources: HashMap<(String, String), SourceAccess>,
    memory_write_denied: HashSet<String>,
    memory_read_pairs: HashSet<(String, String)>,
    proposal_drafts: HashMap<String, ProposalDraft>,
    trusted_origins: HashSet<(String, String)>,
    origin_runs: HashMap<String, String>,
    evidence_ok: HashSet<String>,
    inputs: HashMap<String, InputRefFact>,
    limits: HashMap<String, LimitFact>,
    targets: HashMap<String, TargetRefFact>,
    return_scopes: HashSet<String>,
    allowed_returns: Vec<(String, String, String, String, String, String)>,
    step_deliveries: HashMap<String, StepDeliveryFact>,
    deliveries: HashMap<String, String>,
    rules: HashSet<(String, String, String)>,
    inflight_runs: HashMap<String, Vec<String>>,
    finished_runs: HashMap<String, Vec<String>>,
    unhandled_tasks: HashMap<String, Vec<String>>,
    automations: HashMap<String, Vec<String>>,
    reminder_blocks: HashMap<String, String>,
}

struct MockFacts {
    s: RefCell<FactsState>,
}

impl MockFacts {
    fn new() -> Self {
        let mut users = HashMap::new();
        for (id, name) in [("u1", "Alice"), ("u2", "Ben"), ("u3", "Chen")] {
            users.insert(
                id.to_string(),
                User {
                    id: id.to_string(),
                    name: name.to_string(),
                    revision: 1,
                },
            );
        }
        let mut visible_objects = HashSet::new();
        for k in ["User", "Bot", "Chat", "Task", "Team"] {
            for id in ["u1", "u2", "u3", "C1", "C2", "T1", "T2", "P1"] {
                visible_objects.insert((k.to_string(), id.to_string()));
            }
        }
        let mut containers = HashMap::new();
        let mut container_scopes = HashMap::new();
        for (ck, cid, rev, sc) in [
            ("Chat", "C1", 4, "scope-A"),
            ("Chat", "C2", 2, "scope-B"),
            ("Project", "P1", 7, "scope-A"),
            ("Project", "P2", 3, "scope-B"),
        ] {
            containers.insert(
                (ck.to_string(), cid.to_string()),
                ContainerFact {
                    revision: rev,
                    deleted: false,
                },
            );
            container_scopes.insert((ck.to_string(), cid.to_string()), sc.to_string());
        }
        Self {
            s: RefCell::new(FactsState {
                users,
                invisible_bots_for: HashMap::new(),
                invisible_proposals_for: HashMap::new(),
                allow_create_bot: true,
                extra_bot_managers: HashSet::new(),
                denied_bot_manage_users: HashSet::new(),
                deny_enable_bots: HashSet::new(),
                team_manage_denied: HashSet::new(),
                part_manage_ok: true,
                part_denied_containers: HashSet::new(),
                read_scopes: ["scope-A", "scope-B", "scope-C", "P1"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
                write_scopes: ["scope-A", "scope-B", "scope-C"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
                propose_for_pairs: HashSet::new(),
                visible_objects,
                container_scopes,
                containers,
                scope_contains: HashSet::new(),
                config_drafts: HashMap::new(),
                models: [
                    ("h-oc".into(), "m-oc".into()),
                    ("h-codex".into(), "m-gpt".into()),
                ]
                .into_iter()
                .collect(),
                memory_drafts: HashMap::new(),
                sources: HashMap::new(),
                memory_write_denied: HashSet::new(),
                memory_read_pairs: HashSet::new(),
                proposal_drafts: HashMap::new(),
                trusted_origins: HashSet::new(),
                origin_runs: HashMap::new(),
                evidence_ok: ["ev-1", "ev-2", "ev-C"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
                inputs: HashMap::new(),
                limits: HashMap::new(),
                targets: HashMap::new(),
                return_scopes: HashSet::new(),
                allowed_returns: Vec::new(),
                step_deliveries: HashMap::new(),
                deliveries: HashMap::new(),
                rules: HashSet::new(),
                inflight_runs: HashMap::new(),
                finished_runs: HashMap::new(),
                unhandled_tasks: HashMap::new(),
                automations: HashMap::new(),
                reminder_blocks: HashMap::new(),
            }),
        }
    }

    fn seed_standard(&self) {
        let mut s = self.s.borrow_mut();
        s.config_drafts.insert(
            "cfg-v1".to_string(),
            BotConfigDraft {
                duty: "独立复核".to_string(),
                skill_refs: vec!["sk-review".into(), "sk-review".into()],
                tools: vec!["read".into()],
                harness_id: Some("h-oc".into()),
                model_ref: Some("m-oc".into()),
            },
        );
        s.config_drafts.insert(
            "cfg-v2".to_string(),
            BotConfigDraft {
                duty: "深度复核".to_string(),
                skill_refs: vec!["sk-review".into(), "sk-verify".into()],
                tools: vec!["read".into(), "test".into()],
                harness_id: Some("h-oc".into()),
                model_ref: Some("m-oc".into()),
            },
        );
        s.config_drafts.insert(
            "cfg-bad-model".to_string(),
            BotConfigDraft {
                duty: "坏模型".to_string(),
                skill_refs: vec![],
                tools: vec![],
                harness_id: Some("h-oc".into()),
                model_ref: Some("m-foreign".into()),
            },
        );
        s.inputs.insert(
            "ref-C@v1".into(),
            InputRefFact {
                version: "C".into(),
                readable: true,
                revoked: false,
            },
        );
        s.inputs.insert(
            "ref-D@v1".into(),
            InputRefFact {
                version: "D".into(),
                readable: true,
                revoked: false,
            },
        );
        s.inputs.insert(
            "ref-unversioned".into(),
            InputRefFact {
                version: "".into(),
                readable: true,
                revoked: false,
            },
        );
        s.limits.insert(
            "limit-1".into(),
            LimitFact {
                valid: true,
                remaining_attempts: 3,
                chain_remaining_attempts: 5,
            },
        );
        s.limits.insert(
            "limit-zero".into(),
            LimitFact {
                valid: true,
                remaining_attempts: 0,
                chain_remaining_attempts: 5,
            },
        );
        s.targets.insert(
            "target-opencode".into(),
            TargetRefFact {
                valid: true,
                version: Some("C".into()),
            },
        );
        s.targets.insert(
            "target-no-version".into(),
            TargetRefFact {
                valid: true,
                version: None,
            },
        );
        s.return_scopes.insert("rs-b1".into());
        s.allowed_returns.push((
            "rs-b1".into(),
            "run-B1".into(),
            "call-1".into(),
            "run-B2".into(),
            "deliv-1".into(),
            "C".into(),
        ));
        s.deliveries.insert("deliv-1".into(), "C".into());
        s.trusted_origins
            .insert(("tool".into(), "tool-call-B1".into()));
        s.trusted_origins
            .insert(("director".into(), "run-C0".into()));
        s.trusted_origins
            .insert(("flow".into(), "rule:7:tick:3".into()));
        s.trusted_origins
            .insert(("flow".into(), "rule:7:tick:4".into()));
        s.trusted_origins
            .insert(("local".into(), "user-act-1".into()));
        s.trusted_origins
            .insert(("local".into(), "user-act-2".into()));
        s.origin_runs.insert("tool-call-B1".into(), "run-B1".into());
        s.origin_runs.insert("run-C0".into(), "run-C0".into());
        s.proposal_drafts
            .insert("pd-tool".into(), base_tool_draft());
    }
}

fn bot_ids(map: &HashMap<String, Vec<String>>, id: &str) -> Vec<String> {
    map.get(id).cloned().unwrap_or_default()
}

impl CoordinationFactsPort for MockFacts {
    fn verified_user(&self, user_id: &str) -> Option<User> {
        self.s.borrow().users.get(user_id).cloned()
    }
    fn bot_management_grant_valid(&self, actor: &ActorContext, _: i64) -> bool {
        actor.verified && actor.actor_kind == "user"
    }
    fn can_create_bot(&self, _actor: &ActorContext) -> bool {
        self.s.borrow().allow_create_bot
    }
    fn can_manage_bot(&self, actor: &ActorContext, owner_id: &str) -> bool {
        let s = self.s.borrow();
        !s.denied_bot_manage_users.contains(&actor.user_id)
            && (actor.user_id == owner_id
                || s.extra_bot_managers
                    .contains(&(actor.user_id.clone(), owner_id.to_string())))
    }
    fn can_enable_bot(&self, _actor: &ActorContext, bot_id: &str) -> bool {
        !self.s.borrow().deny_enable_bots.contains(bot_id)
    }
    fn can_manage_team(&self, actor: &ActorContext, owner_id: &str) -> bool {
        actor.user_id == owner_id && !self.s.borrow().team_manage_denied.contains(&actor.user_id)
    }
    fn can_manage_participation(
        &self,
        _actor: &ActorContext,
        _subject_kind: &str,
        _subject_id: &str,
        _container_kind: &str,
        container_id: &str,
    ) -> bool {
        let s = self.s.borrow();
        s.part_manage_ok && !s.part_denied_containers.contains(container_id)
    }
    fn can_read_scope(&self, _actor: &ActorContext, scope_ref: &str) -> bool {
        self.s.borrow().read_scopes.contains(scope_ref)
    }
    fn can_write_scope(&self, _actor: &ActorContext, scope_ref: &str) -> bool {
        self.s.borrow().write_scopes.contains(scope_ref)
    }
    fn can_propose_for(&self, actor: &ActorContext, user_id: &str, _scope_ref: &str) -> bool {
        self.s
            .borrow()
            .propose_for_pairs
            .contains(&(actor.user_id.clone(), user_id.to_string()))
    }
    fn object_visible(&self, actor: &ActorContext, kind: &str, id: &str) -> bool {
        let s = self.s.borrow();
        match kind {
            "Bot" => !s
                .invisible_bots_for
                .get(&actor.user_id)
                .is_some_and(|set| set.contains(id)),
            "CoordinationProposal" => !s
                .invisible_proposals_for
                .get(&actor.user_id)
                .is_some_and(|set| set.contains(id)),
            _ => s
                .visible_objects
                .contains(&(kind.to_string(), id.to_string())),
        }
    }
    fn in_scope(&self, container_kind: &str, container_id: &str, scope_ref: &str) -> bool {
        container_id == scope_ref
            || self
                .s
                .borrow()
                .container_scopes
                .get(&(container_kind.to_string(), container_id.to_string()))
                == Some(&scope_ref.to_string())
    }
    fn container_fact(&self, container_kind: &str, container_id: &str) -> Option<ContainerFact> {
        self.s
            .borrow()
            .containers
            .get(&(container_kind.to_string(), container_id.to_string()))
            .cloned()
    }
    fn scope_contains(&self, outer_scope: &str, inner_scope: &str) -> bool {
        outer_scope == inner_scope
            || self
                .s
                .borrow()
                .scope_contains
                .contains(&(outer_scope.to_string(), inner_scope.to_string()))
    }
    fn bot_config_draft(&self, config_ref: &str) -> Option<BotConfigDraft> {
        self.s.borrow().config_drafts.get(config_ref).cloned()
    }
    fn model_in_harness(&self, harness_id: &str, model_ref: &str) -> bool {
        self.s
            .borrow()
            .models
            .contains(&(harness_id.to_string(), model_ref.to_string()))
    }
    fn memory_draft(&self, draft_ref: &str) -> Option<MemoryDraft> {
        self.s.borrow().memory_drafts.get(draft_ref).cloned()
    }
    fn source_access(
        &self,
        _actor: &ActorContext,
        source_ref: &str,
        scope_ref: &str,
    ) -> SourceAccess {
        self.s
            .borrow()
            .sources
            .get(&(source_ref.to_string(), scope_ref.to_string()))
            .cloned()
            .unwrap_or(SourceAccess {
                readable: false,
                versioned: false,
                revoked: false,
            })
    }
    fn can_write_memory(&self, actor: &ActorContext, bot_id: &str, owner_id: &str) -> bool {
        let s = self.s.borrow();
        !s.memory_write_denied.contains(bot_id)
            && (actor.user_id == owner_id
                || s.extra_bot_managers
                    .contains(&(actor.user_id.clone(), owner_id.to_string())))
    }
    fn can_read_memory(&self, _actor: &ActorContext, bot_id: &str, scope_ref: &str) -> bool {
        self.s
            .borrow()
            .memory_read_pairs
            .contains(&(bot_id.to_string(), scope_ref.to_string()))
    }
    fn proposal_draft(&self, draft_ref: &str) -> Option<ProposalDraft> {
        self.s.borrow().proposal_drafts.get(draft_ref).cloned()
    }
    fn verify_origin(
        &self,
        _actor: &ActorContext,
        origin_kind: &str,
        origin_ref: &str,
        _bot_id: Option<&str>,
    ) -> bool {
        self.s
            .borrow()
            .trusted_origins
            .contains(&(origin_kind.to_string(), origin_ref.to_string()))
    }
    fn origin_run_id(&self, origin_ref: &str) -> Option<String> {
        self.s.borrow().origin_runs.get(origin_ref).cloned()
    }
    fn evidence_readable(&self, _actor: &ActorContext, evidence_ref: &str) -> bool {
        self.s.borrow().evidence_ok.contains(evidence_ref)
    }
    fn input_ref_version(&self, _actor: &ActorContext, input_ref: &str) -> Option<InputRefFact> {
        self.s.borrow().inputs.get(input_ref).cloned()
    }
    fn limit_fact(&self, limit_ref: &str) -> Option<LimitFact> {
        self.s.borrow().limits.get(limit_ref).cloned()
    }
    fn target_fact(&self, _actor: &ActorContext, target_ref: &str) -> Option<TargetRefFact> {
        self.s.borrow().targets.get(target_ref).cloned()
    }
    fn return_scope_valid(&self, return_scope_ref: &str) -> bool {
        self.s.borrow().return_scopes.contains(return_scope_ref)
    }
    fn return_scope_allows(&self, return_scope_ref: &str, req: &ReturnToolResult) -> bool {
        self.s.borrow().allowed_returns.iter().any(|t| {
            t.0 == return_scope_ref
                && t.1 == req.run_id
                && t.2 == req.call_id
                && t.3 == req.review_run_id
                && t.4 == req.delivery_id
                && t.5 == req.version
        })
    }
    fn step_delivery(&self, step_id: &str) -> Option<StepDeliveryFact> {
        self.s.borrow().step_deliveries.get(step_id).cloned()
    }
    fn delivery_version(&self, delivery_id: &str) -> Option<String> {
        self.s.borrow().deliveries.get(delivery_id).cloned()
    }
    fn rule_authorized(&self, trigger_ref: &str, delivery_id: &str, version: &str) -> bool {
        let key = (trigger_ref.into(), delivery_id.into(), version.into());
        self.s.borrow().rules.contains(&key)
    }
    fn memory_grant_valid(&self, actor: &ActorContext, _: i64) -> bool {
        actor.verified && actor.has("read")
    }
    fn bot_deletion_facts(&self, id: &str) -> Option<super::port::BotDeletionFacts> {
        let runs = self.bot_inflight_runs(id);
        let mut retained = runs.clone();
        retained.extend(bot_ids(&self.s.borrow().finished_runs, id));
        retained.sort_unstable();
        let tasks = self.bot_unhandled_tasks(id);
        let automations = self.bot_automations(id);
        Some((runs, tasks, automations, retained))
    }
    fn bot_inflight_runs(&self, id: &str) -> Vec<String> {
        bot_ids(&self.s.borrow().inflight_runs, id)
    }
    fn bot_unhandled_tasks(&self, id: &str) -> Vec<String> {
        bot_ids(&self.s.borrow().unhandled_tasks, id)
    }
    fn bot_automations(&self, id: &str) -> Vec<String> {
        bot_ids(&self.s.borrow().automations, id)
    }
    fn proposal_reminder_blocked(
        &self,
        _actor: &ActorContext,
        proposal_id: &str,
    ) -> Option<String> {
        self.s.borrow().reminder_blocks.get(proposal_id).cloned()
    }
}

struct MockExec<'a> {
    db: Option<&'a Connection>,
    runs: RefCell<HashMap<String, Run>>,
    tool_returns: RefCell<HashMap<String, ToolReturn>>,
    return_queue: RefCell<VecDeque<Result<ToolReturn, ApiError>>>,
    default_return_state: RefCell<String>,
    reconcile_proofs: RefCell<VecDeque<Option<ToolReturn>>>,
    used_request_ids: RefCell<HashMap<String, String>>,
    port_entries: Cell<usize>,
    external_sends: Cell<usize>,
    reconcile_lookups: Cell<usize>,
    link_calls: Cell<usize>,
    can_query_return: Cell<bool>,
    query_expired: Cell<bool>,
}

impl<'a> MockExec<'a> {
    fn new(db: &'a Connection) -> Self {
        Self {
            db: Some(db),
            runs: RefCell::new(HashMap::new()),
            tool_returns: RefCell::new(HashMap::new()),
            return_queue: RefCell::new(VecDeque::new()),
            default_return_state: RefCell::new("unknown".to_string()),
            reconcile_proofs: RefCell::new(VecDeque::new()),
            used_request_ids: RefCell::new(HashMap::new()),
            port_entries: Cell::new(0),
            external_sends: Cell::new(0),
            reconcile_lookups: Cell::new(0),
            link_calls: Cell::new(0),
            can_query_return: Cell::new(true),
            query_expired: Cell::new(false),
        }
    }

    fn touch_db(&self) {
        if let Some(db) = self.db {
            let tx = db
                .unchecked_transaction()
                .expect("coordination must not hold an outer tx across exec port calls");
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS mock_exec_touch(id INTEGER); INSERT INTO mock_exec_touch VALUES(1); DELETE FROM mock_exec_touch;",
            )
            .unwrap();
            tx.commit().unwrap();
        }
    }

    fn insert_run(&self, run: Run) {
        self.runs.borrow_mut().insert(run.id.clone(), run);
    }
}

impl<'a> ExecutionCoordinationPort for MockExec<'a> {
    fn run(&self, run_id: &str) -> Option<Run> {
        self.runs.borrow().get(run_id).cloned()
    }

    fn link_run_origin(&mut self, child_run_id: &str, parent_run_id: &str) -> Result<(), ApiError> {
        self.link_calls.set(self.link_calls.get() + 1);
        self.touch_db();
        if child_run_id == parent_run_id {
            return Err(ApiError::new(
                code::TARGET_MISMATCH,
                "自指发起",
                None,
                &["修正目标"],
            ));
        }
        let mut runs = self.runs.borrow_mut();
        if !runs.contains_key(parent_run_id) {
            return Err(ApiError::new(
                code::TARGET_MISMATCH,
                "父尝试不存在",
                None,
                &["查原尝试"],
            ));
        }
        let child = runs.get_mut(child_run_id).ok_or_else(|| {
            ApiError::new(code::TARGET_MISMATCH, "子尝试不存在", None, &["先登记尝试"])
        })?;
        if let Some(existing) = child.parent_run_id.as_deref() {
            if existing != parent_run_id {
                return Err(ApiError::new(
                    code::TARGET_MISMATCH,
                    "已绑定其他发起方",
                    None,
                    &["查原尝试"],
                ));
            }
        }
        child.parent_run_id = Some(parent_run_id.to_string());
        Ok(())
    }

    fn return_tool_result(
        &mut self,
        actor: &ActorContext,
        _now: &str,
        req: &ReturnToolResult,
    ) -> Result<ToolReturn, ApiError> {
        self.port_entries.set(self.port_entries.get() + 1);
        if !actor.has("disclose") {
            return Err(ApiError::new(
                code::NOT_PERMITTED,
                "缺少披露许可（由 #70 校验）",
                None,
                &["申请披露许可"],
            ));
        }
        let tag = format!("return:{}:{}", req.run_id, req.call_id);
        if let Some(prev) = self.used_request_ids.borrow().get(&req.request_id) {
            if prev != &tag {
                return Err(ApiError::new(
                    code::REQUEST_MISMATCH,
                    "请求标识跨操作冲突",
                    None,
                    &["换标识"],
                ));
            }
            if let Some(existing) = self
                .tool_returns
                .borrow()
                .values()
                .find(|r| r.run_id == req.run_id && r.call_id == req.call_id)
            {
                return Ok(existing.clone());
            }
        }
        self.touch_db();
        if let Some(res) = self.return_queue.borrow_mut().pop_front() {
            if let Ok(tr) = &res {
                self.external_sends.set(self.external_sends.get() + 1);
                self.tool_returns
                    .borrow_mut()
                    .insert(tr.id.clone(), tr.clone());
            }
            return res;
        }
        let sends = self.external_sends.get() + 1;
        self.external_sends.set(sends);
        let tr = ToolReturn {
            id: format!("ret-{sends}"),
            run_id: req.run_id.clone(),
            call_id: req.call_id.clone(),
            review_run_id: req.review_run_id.clone(),
            delivery_id: req.delivery_id.clone(),
            version: req.version.clone(),
            route_id: "route-1".to_string(),
            revision: 1,
            state: self.default_return_state.borrow().clone(),
        };
        self.used_request_ids
            .borrow_mut()
            .insert(req.request_id.clone(), tag);
        self.tool_returns
            .borrow_mut()
            .insert(tr.id.clone(), tr.clone());
        Ok(tr)
    }

    fn reconcile_tool_return(
        &mut self,
        actor: &ActorContext,
        _now: &str,
        req: &ReconcileToolReturn,
    ) -> Result<ReturnReconcileOutcome, ApiError> {
        self.port_entries.set(self.port_entries.get() + 1);
        if !actor.has("read") || !actor.has("external_read") {
            return Err(ApiError::new(
                code::NOT_PERMITTED,
                "缺少读权或 external_read",
                None,
                &["申请核对读权"],
            ));
        }
        let tag = format!("reconcile:{}:{}", req.return_id, req.expected_revision);
        if let Some(prev) = self.used_request_ids.borrow().get(&req.request_id) {
            if prev != &tag {
                return Err(ApiError::new(
                    code::REQUEST_MISMATCH,
                    "核对标识与既有请求冲突",
                    None,
                    &["换新核对标识"],
                ));
            }
            let cur = self
                .tool_returns
                .borrow()
                .get(&req.return_id)
                .cloned()
                .unwrap();
            return Ok(ReturnReconcileOutcome {
                tool_return: cur,
                queried: false,
            });
        }
        let current = self.tool_returns.borrow().get(&req.return_id).cloned();
        let Some(current) = current else {
            return Err(ApiError::new(
                code::NOT_PERMITTED,
                "交还不存在",
                None,
                &["仅本地读"],
            ));
        };
        if current.state != "unknown" || req.expected_revision != current.revision {
            return Ok(ReturnReconcileOutcome {
                tool_return: current,
                queried: false,
            });
        }
        if !self.can_query_return.get() || self.query_expired.get() {
            return Ok(ReturnReconcileOutcome {
                tool_return: current,
                queried: false,
            });
        }
        self.touch_db();
        self.used_request_ids
            .borrow_mut()
            .insert(req.request_id.clone(), tag);
        self.reconcile_lookups.set(self.reconcile_lookups.get() + 1);
        let mut updated = current;
        if let Some(Some(proof)) = self.reconcile_proofs.borrow_mut().pop_front() {
            let matches = proof.run_id == updated.run_id
                && proof.call_id == updated.call_id
                && proof.review_run_id == updated.review_run_id
                && proof.delivery_id == updated.delivery_id
                && proof.version == updated.version
                && proof.route_id == updated.route_id
                && proof.state == "received";
            if matches {
                updated.state = "received".to_string();
                updated.revision += 1;
                self.tool_returns
                    .borrow_mut()
                    .insert(updated.id.clone(), updated.clone());
            }
        }
        Ok(ReturnReconcileOutcome {
            tool_return: updated,
            queried: true,
        })
    }
}

fn make_run(id: &str, actor_id: &str, state: &str, parent: Option<&str>) -> Run {
    Run {
        id: id.to_string(),
        request_id: format!("req-{id}"),
        revision: 1,
        state: state.to_string(),
        actor_id: actor_id.to_string(),
        scope_id: format!("scope-{id}"),
        grant_id: format!("grant-{id}"),
        target_version: "C".to_string(),
        origin_id: "src-1".to_string(),
        message_id: Some("m-1".to_string()),
        chat_id: Some("C1".to_string()),
        session_id: Some("S1".to_string()),
        harness_id: Some("h-oc".to_string()),
        bot_id: None,
        parent_run_id: parent.map(str::to_string),
        retry_of: None,
        delivery_ids: None,
        native_run_id: None,
        checked_at: None,
    }
}

fn base_tool_draft() -> ProposalDraft {
    ProposalDraft {
        user_id: "u1".to_string(),
        scope_ref: "scope-A".to_string(),
        origin_ref: "tool-call-B1".to_string(),
        origin_kind: "tool".to_string(),
        bot_id: None,
        config_version: None,
        director_revision: None,
        chat_id: Some("C1".to_string()),
        task_id: None,
        reason: "请独立复核 C 版".to_string(),
        impact: "只读复核，不改稿".to_string(),
        uncertainty: None,
        evidence_refs: vec!["ev-C".to_string()],
        as_of: "2026-12-25T10:00:00Z".to_string(),
        expires_at: "2026-12-25T11:00:00Z".to_string(),
        steps: vec![StepDraft {
            key: "s-review".to_string(),
            purpose: "只读复核".to_string(),
            target_ref: "target-opencode".to_string(),
            input_refs: vec!["ref-C@v1".to_string()],
            after: vec![],
            return_scope_ref: "rs-b1".to_string(),
            limit_ref: "limit-1".to_string(),
            expires_at: "2026-12-25T10:50:00Z".to_string(),
        }],
    }
}

struct Env {
    db: Connection,
    facts: MockFacts,
}

impl Env {
    fn new() -> Self {
        let db = Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        init(&db).unwrap();
        let facts = MockFacts::new();
        facts.seed_standard();
        Self { db, facts }
    }

    fn domain(&self) -> TestDom<'_> {
        TestDom {
            inner: CoordinationDomain::new(&self.facts),
            db: &self.db,
        }
    }

    fn actor(&self) -> ActorContext {
        ActorContext::user("u1")
    }
}

const NOW: &str = "2026-12-25T10:00:00Z";

fn create_bot(env: &Env, actor: &ActorContext, name: &str, cfg_ref: &str) -> BotSaveResult {
    let d = env.domain();
    d.save_bot(
        actor,
        NOW,
        &SaveBot {
            request_id: format!("req-create-{name}-{}", rand_suffix()),
            bot_id: None,
            expected_revision: 0,
            name: name.to_string(),
            config_ref: cfg_ref.to_string(),
        },
    )
    .unwrap()
}

fn rand_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed).to_string()
}

fn add_participation(
    d: &TestDom<'_>,
    actor: &ActorContext,
    req_id: &str,
    sk: &str,
    sid: &str,
    ck: &str,
    cid: &str,
    crev: i64,
    present: bool,
    exp: i64,
) -> CoordResult<SetParticipationResult> {
    d.set_participation(
        actor,
        NOW,
        &SetParticipation {
            request_id: req_id.to_string(),
            subject_kind: sk.to_string(),
            subject_id: sid.to_string(),
            container_kind: ck.to_string(),
            container_id: cid.to_string(),
            container_revision: crev,
            present,
            expected_revision: exp,
        },
    )
}

fn set_director_req(
    req_id: &str,
    user_id: &str,
    scope: &str,
    exp: i64,
    bot: Option<&str>,
    exp_at: Option<&str>,
) -> SetDirector {
    SetDirector {
        request_id: req_id.to_string(),
        user_id: user_id.to_string(),
        scope_ref: scope.to_string(),
        expected_revision: exp,
        bot_id: bot.map(str::to_string),
        expires_at: exp_at.map(str::to_string),
    }
}

fn propose_req(
    req_id: &str,
    draft_ref: &str,
    supersedes: Option<&str>,
    exp: i64,
) -> ProposeCoordination {
    ProposeCoordination {
        request_id: req_id.to_string(),
        draft_ref: draft_ref.to_string(),
        supersedes_id: supersedes.map(str::to_string),
        expected_revision: exp,
    }
}

fn return_req(req_id: &str) -> ReturnToolResult {
    ReturnToolResult {
        request_id: req_id.to_string(),
        expected_revision: 1,
        run_id: "run-B1".to_string(),
        call_id: "call-1".to_string(),
        review_run_id: "run-B2".to_string(),
        delivery_id: "deliv-1".to_string(),
        version: "C".to_string(),
    }
}

fn actor_disclose() -> ActorContext {
    let mut a = ActorContext::user("u1");
    a.permissions = vec![
        "read".into(),
        "write".into(),
        "disclose".into(),
        "external_read".into(),
    ];
    a
}

fn memory_draft(bot_id: &str, expires: &str) -> MemoryDraft {
    MemoryDraft {
        bot_id: bot_id.to_string(),
        source_ref: "src-C@v1".to_string(),
        scope_ref: "scope-A".to_string(),
        content_ref: Some("content-ref-1".to_string()),
        expires_at: expires.to_string(),
    }
}

fn seed_memory_source(env: &Env, bot_id: &str) {
    let mut s = env.facts.s.borrow_mut();
    s.memory_drafts
        .insert("md-1".into(), memory_draft(bot_id, "2026-12-25T12:00:00Z"));
    s.memory_drafts.insert(
        "md-2".into(),
        MemoryDraft {
            content_ref: Some("content-ref-2".into()),
            ..memory_draft(bot_id, "2026-12-25T12:00:00Z")
        },
    );
    s.sources.insert(
        ("src-C@v1".into(), "scope-A".into()),
        SourceAccess {
            readable: true,
            versioned: true,
            revoked: false,
        },
    );
    s.memory_read_pairs
        .insert((bot_id.to_string(), "scope-A".to_string()));
}

#[test]
fn t01_manifest_contract_actions_and_idempotent_init() {
    let manifest = handoff::api::coordination::manifest();
    let actions = manifest["actions"].as_object().unwrap();
    assert_eq!(actions.len(), 10);
    for (name, entry) in actions {
        let expected = if name == "ReadCoordination" {
            ("read", "read")
        } else {
            ("write", "write")
        };
        assert_eq!(entry["effect"].as_str().unwrap(), expected.0, "{name}");
        assert_eq!(entry["permission"].as_str().unwrap(), expected.1, "{name}");
        if expected.0 == "write" {
            assert_eq!(entry["fields"]["requestId"], "String");
            assert_eq!(entry["fields"]["expectedRevision"], "i64");
        }
    }
    assert_eq!(manifest["events"].as_object().unwrap().len(), 4);
    assert_eq!(manifest["objects"].as_object().unwrap().len(), 10);

    let db = Connection::open_in_memory().unwrap();
    init(&db).unwrap();
    init(&db).unwrap();
    let uv: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(uv, 0, "子目录 DDL 不得 bump user_version");
}

#[test]
fn t02_participation_six_combos_and_invalid_kinds() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    for (i, (sk, ck)) in [
        ("User", "Team"),
        ("Bot", "Team"),
        ("User", "Chat"),
        ("Bot", "Chat"),
        ("User", "Project"),
        ("Bot", "Project"),
    ]
    .iter()
    .enumerate()
    {
        let team_id = if *ck == "Team" {
            let bot = create_bot(&env, &a, "参与 Bot", "cfg-v1");
            let _ = bot;
            let t = d
                .save_team(
                    &a,
                    NOW,
                    &SaveTeam {
                        request_id: format!("team-req-{i}"),
                        team_id: None,
                        expected_revision: 0,
                        name: format!("T{i}"),
                    },
                )
                .unwrap();
            t.team.id
        } else {
            format!("{ck}-cid-{i}")
        };
        let subj = if *sk == "User" {
            "u2".to_string()
        } else {
            create_bot(&env, &a, &format!("PB{i}"), "cfg-v1").bot.id
        };
        let crev = if *ck == "Team" {
            1
        } else if *ck == "Project" {
            7
        } else {
            4
        };
        // container_id 需在 facts 或 Team 本地表中；Chat/Project 对特定 cid 注入事实
        if *ck != "Team" {
            env.facts.s.borrow_mut().containers.insert(
                (ck.to_string(), team_id.clone()),
                ContainerFact {
                    revision: crev,
                    deleted: false,
                },
            );
        }
        let r = add_participation(
            &d,
            &a,
            &format!("p-{i}"),
            sk,
            &subj,
            ck,
            &team_id,
            crev,
            true,
            0,
        )
        .unwrap();
        assert_eq!(r.participation.revision, 1);
        assert!(r.participation.present);
        assert!(!r.replayed);
    }
    let before = d.events().unwrap().len();
    let bad1 = add_participation(
        &d, &a, "bad-subj", "Team", "u1", "Project", "P1", 7, true, 0,
    )
    .unwrap_err();
    assert_eq!(bad1.code, code::INVALID);
    let bad2 =
        add_participation(&d, &a, "bad-cont", "Bot", "u1", "Task", "T1", 1, true, 0).unwrap_err();
    assert_eq!(bad2.code, code::INVALID);
    assert_eq!(d.events().unwrap().len(), before);
}

#[test]
fn t03_participation_revision_guards_and_present_false_keeps_revision() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    // manage=false -> denied (存在性不可区分)
    env.facts.s.borrow_mut().part_manage_ok = false;
    let e = add_participation(&d, &a, "j0", "Bot", "u1", "Project", "P1", 7, true, 0).unwrap_err();
    assert_eq!(e.code, code::NOT_PERMITTED);
    env.facts.s.borrow_mut().part_manage_ok = true;

    let b = create_bot(&env, &a, "成员 R", "cfg-v1");
    let key_subj = b.bot.id;
    // container_revision 过期
    let e = add_participation(&d, &a, "j1c", "Bot", &key_subj, "Project", "P1", 3, true, 0)
        .unwrap_err();
    assert_eq!(e.code, code::REVISION_MISMATCH);
    assert_eq!(
        add_participation(&d, &a, "join", "Bot", &key_subj, "Project", "P1", 7, true, 0)
            .unwrap()
            .participation
            .revision,
        1
    );
    // 同值不重复建边、不增修订、不发事件
    let ev_before = d.events().unwrap().len();
    let same = add_participation(
        &d, &a, "same", "Bot", &key_subj, "Project", "P1", 7, true, 1,
    )
    .unwrap();
    assert_eq!(same.participation.revision, 1);
    assert_eq!(d.events().unwrap().len(), ev_before);

    let leave = add_participation(
        &d, &a, "leave", "Bot", &key_subj, "Project", "P1", 7, false, 1,
    )
    .unwrap();
    assert!(!leave.participation.present);
    assert_eq!(leave.participation.revision, 2);

    // 旧窗口 expected=0 或 expected=1 均不可重新加入
    let stale0 = add_participation(
        &d,
        &a,
        "old-win-0",
        "Bot",
        &key_subj,
        "Project",
        "P1",
        7,
        true,
        0,
    )
    .unwrap_err();
    assert_eq!(stale0.code, code::REVISION_MISMATCH);
    let stale1 = add_participation(
        &d,
        &a,
        "old-win-1",
        "Bot",
        &key_subj,
        "Project",
        "P1",
        7,
        true,
        1,
    )
    .unwrap_err();
    assert_eq!(stale1.code, code::REVISION_MISMATCH);

    let rejoin = add_participation(
        &d, &a, "rejoin", "Bot", &key_subj, "Project", "P1", 7, true, 2,
    )
    .unwrap();
    assert_eq!(rejoin.participation.revision, 3);
    assert!(rejoin.participation.present);

    // 同号换参 -> conflict (request_mismatch)
    let conflict = add_participation(
        &d, &a, "join", "Bot", &key_subj, "Project", "P1", 7, false, 1,
    )
    .unwrap_err();
    assert_eq!(conflict.code, code::REQUEST_MISMATCH);
}

#[test]
fn t04_participation_project_projection_and_team_revision() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let b = create_bot(&env, &a, "项目成员", "cfg-v1");

    let t = d
        .save_team(
            &a,
            NOW,
            &SaveTeam {
                request_id: "t-new".into(),
                team_id: None,
                expected_revision: 0,
                name: "团队 A".into(),
            },
        )
        .unwrap();
    assert_eq!(t.team.owner_id, "u1");
    assert_eq!(t.team.revision, 1);
    add_participation(
        &d, &a, "pt1", "Bot", &b.bot.id, "Team", &t.team.id, 1, true, 0,
    )
    .unwrap();

    // 团队改名增加容器修订，旧 containerRevision 失效；非 owner 不可改名
    let u2 = ActorContext::user("u2");
    let denied = d
        .save_team(
            &u2,
            NOW,
            &SaveTeam {
                request_id: "t-rename-bad".into(),
                team_id: Some(t.team.id.clone()),
                expected_revision: 1,
                name: "改名".into(),
            },
        )
        .unwrap_err();
    assert_eq!(denied.code, code::NOT_PERMITTED);
    let renamed = d
        .save_team(
            &a,
            NOW,
            &SaveTeam {
                request_id: "t-rename".into(),
                team_id: Some(t.team.id.clone()),
                expected_revision: 1,
                name: "团队 A+".into(),
            },
        )
        .unwrap();
    assert_eq!(renamed.team.revision, 2);
    assert_eq!(renamed.team.owner_id, "u1");

    let e = add_participation(
        &d,
        &a,
        "pt-old-crev",
        "User",
        "u2",
        "Team",
        &t.team.id,
        1,
        true,
        0,
    )
    .unwrap_err();
    assert_eq!(e.code, code::REVISION_MISMATCH);
    add_participation(
        &d,
        &a,
        "pt-new-crev",
        "User",
        "u2",
        "Team",
        &t.team.id,
        2,
        true,
        0,
    )
    .unwrap();

    // Project 参与唯一写入点投影：01 只读同一条 Participation，不写 ProjectLink / TaskLink
    add_participation(&d, &a, "pp1", "Bot", &b.bot.id, "Project", "P1", 7, true, 0).unwrap();
    let proj = d.project_participation_projection(&a, "P1").unwrap();
    assert_eq!(proj.len(), 1);
    assert_eq!(proj[0].subject_id, b.bot.id);
    // 参与不带来 TaskLink / 文件权：facts 可见对象与权限完全未变
    assert_eq!(a.permissions, vec!["read".to_string(), "write".to_string()]);
}

#[test]
fn t05_deleted_container_hidden_and_impact_cleanup() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    add_participation(&d, &a, "pc1", "User", "u1", "Chat", "C1", 4, true, 0).unwrap();
    add_participation(&d, &a, "pc2", "User", "u2", "Chat", "C1", 4, true, 0).unwrap();

    // 容器删除后不再显示孤立关系
    env.facts
        .s
        .borrow_mut()
        .containers
        .get_mut(&("Chat".into(), "C1".into()))
        .unwrap()
        .deleted = true;
    let view = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "participants".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap();
    assert!(view
        .participations
        .iter()
        .all(|p| !(p.container_kind == "Chat" && p.container_id == "C1")));
    assert!(view.gaps.contains(&"container-deleted".to_string()));

    // 清理须凭影响预览
    let e = d
        .cleanup_deleted_container(&a, NOW, "Chat", "C1", "nonexistent")
        .unwrap_err();
    assert_eq!(e.code, code::TARGET_MISMATCH);
    let impact = d.preview_container_cleanup(&a, NOW, "Chat", "C1").unwrap();
    assert_eq!(impact.active_participations.len(), 2);
    let cleaned = d
        .cleanup_deleted_container(&a, NOW, "Chat", "C1", &impact.impact_ref)
        .unwrap();
    assert_eq!(cleaned, 2);
    let rev_e =
        add_participation(&d, &a, "pc3-stale", "User", "u3", "Chat", "C1", 4, true, 0).unwrap_err();
    assert_eq!(rev_e.code, code::NOT_PERMITTED);

    // 若预览后关系变化则影响指纹变化 -> 整笔拒绝
    env.facts.s.borrow_mut().containers.insert(
        ("Chat".into(), "C9".into()),
        ContainerFact {
            revision: 1,
            deleted: false,
        },
    );
    add_participation(&d, &a, "pc-c9-1", "User", "u1", "Chat", "C9", 1, true, 0).unwrap();
    let imp2 = d.preview_container_cleanup(&a, NOW, "Chat", "C9").unwrap();
    add_participation(&d, &a, "pc-c9-2", "User", "u2", "Chat", "C9", 1, true, 0).unwrap();
    env.facts
        .s
        .borrow_mut()
        .containers
        .get_mut(&("Chat".into(), "C9".into()))
        .unwrap()
        .deleted = true;
    let stale_err = d
        .cleanup_deleted_container(&a, NOW, "Chat", "C9", &imp2.impact_ref)
        .unwrap_err();
    assert_eq!(stale_err.code, code::REVISION_MISMATCH);
}

#[test]
fn t06_request_id_dedup_conflict_and_cross_principal_no_leak() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let req = SaveBot {
        request_id: "same-key-1".into(),
        bot_id: None,
        expected_revision: 0,
        name: "Alpha Bot".into(),
        config_ref: "cfg-v1".into(),
    };
    let r1 = d.save_bot(&a, NOW, &req).unwrap();
    let ev_count = d.events().unwrap().len();
    let r2 = d.save_bot(&a, "2026-12-25T10:05:00Z", &req).unwrap();
    assert!(r2.replayed);
    assert_eq!(r1.bot.id, r2.bot.id);
    assert_eq!(d.events().unwrap().len(), ev_count);

    // 同号换参
    let mut changed = req.clone();
    changed.name = "Different Name".into();
    let e = d.save_bot(&a, NOW, &changed).unwrap_err();
    assert_eq!(e.code, code::REQUEST_MISMATCH);

    // 跨主体同号 -> conflict 且不泄露 u1 的对象/参数信息
    let u2 = ActorContext::user("u2");
    let e2 = d.save_bot(&u2, NOW, &req).unwrap_err();
    assert_eq!(e2.code, code::REQUEST_MISMATCH);
    assert!(!e2.reason.contains("Alpha Bot") && !e2.reason.contains(&r1.bot.id));
}

#[test]
fn t07_permission_and_identity_before_dedup_cache() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let req = SaveBot {
        request_id: "perm-cache-1".into(),
        bot_id: None,
        expected_revision: 0,
        name: "PermBot".into(),
        config_ref: "cfg-v1".into(),
    };
    let r1 = d.save_bot(&a, NOW, &req).unwrap();

    let mut no_write = a.clone();
    no_write.permissions = vec!["read".into()];
    let e = d.save_bot(&no_write, NOW, &req).unwrap_err();
    assert_eq!(e.code, code::NOT_PERMITTED);

    env.facts.s.borrow_mut().allow_create_bot = false;
    let e2 = d.save_bot(&a, NOW, &req).unwrap_err();
    assert_eq!(e2.code, code::NOT_PERMITTED);
    env.facts.s.borrow_mut().allow_create_bot = true;

    let mut unverified = a.clone();
    unverified.verified = false;
    let e3 = d.save_bot(&unverified, NOW, &req).unwrap_err();
    assert_eq!(e3.code, code::SENDER);

    // 撤权后即使知道结果对象也不能通过重放拿缓存
    let mut known_target = a.clone();
    known_target.permissions = vec!["read".into()];
    let e4 = d
        .set_participation(
            &known_target,
            NOW,
            &SetParticipation {
                request_id: "w-only".into(),
                subject_kind: "User".into(),
                subject_id: "u1".into(),
                container_kind: "Chat".into(),
                container_id: "C1".into(),
                container_revision: 4,
                present: true,
                expected_revision: 0,
            },
        )
        .unwrap_err();
    assert_eq!(e4.code, code::NOT_PERMITTED);

    let r_again = d.save_bot(&a, NOW, &req).unwrap();
    assert!(r_again.replayed && r_again.bot.id == r1.bot.id);
}

#[test]
fn t08_bot_config_versions_identity_and_model_ownership() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let b1 = d
        .save_bot(
            &a,
            NOW,
            &SaveBot {
                request_id: "b1".into(),
                bot_id: None,
                expected_revision: 0,
                name: "同名".into(),
                config_ref: "cfg-v1".into(),
            },
        )
        .unwrap();
    let b2 = d
        .save_bot(
            &a,
            NOW,
            &SaveBot {
                request_id: "b2".into(),
                bot_id: None,
                expected_revision: 0,
                name: "同名".into(),
                config_ref: "cfg-v1".into(),
            },
        )
        .unwrap();
    assert_ne!(b1.bot.id, b2.bot.id, "同名同技能同模型不合并 Bot 身份");
    assert_eq!(b1.bot.config_version, 1);
    assert_eq!(b1.config.skill_refs.len(), 1, "skillRefs 去重");

    // 仅改名不改配置版本
    let r2 = d
        .save_bot(
            &a,
            NOW,
            &SaveBot {
                request_id: "b1-rename".into(),
                bot_id: Some(b1.bot.id.clone()),
                expected_revision: 1,
                name: "新名".into(),
                config_ref: "cfg-v1".into(),
            },
        )
        .unwrap();
    assert_eq!(r2.bot.revision, 2);
    assert_eq!(r2.bot.config_version, 1);

    // 配置变更追加不可变版本
    let r3 = d
        .save_bot(
            &a,
            NOW,
            &SaveBot {
                request_id: "b1-cfg2".into(),
                bot_id: Some(b1.bot.id.clone()),
                expected_revision: 2,
                name: "新名".into(),
                config_ref: "cfg-v2".into(),
            },
        )
        .unwrap();
    assert_eq!(r3.bot.revision, 3);
    assert_eq!(r3.bot.config_version, 2);
    let hist = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: Some(b1.bot.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(hist.configs.len(), 2);
    assert_eq!(hist.configs[0].version, 1);
    assert_eq!(hist.configs[0].duty, "独立复核");
    assert_eq!(hist.configs[1].version, 2);
    assert_eq!(hist.configs[1].duty, "深度复核");

    // 无变化 SaveBot 不增修订不发事件
    let ev = d.events().unwrap().len();
    let noop = d
        .save_bot(
            &a,
            NOW,
            &SaveBot {
                request_id: "b1-noop".into(),
                bot_id: Some(b1.bot.id.clone()),
                expected_revision: 3,
                name: "新名".into(),
                config_ref: "cfg-v2".into(),
            },
        )
        .unwrap();
    assert_eq!(noop.bot.revision, 3);
    assert_eq!(d.events().unwrap().len(), ev);

    // 模型与 harness 无归属拒绝
    let bad_model = d
        .save_bot(
            &a,
            NOW,
            &SaveBot {
                request_id: "b-bad-m".into(),
                bot_id: None,
                expected_revision: 0,
                name: "BM".into(),
                config_ref: "cfg-bad-model".into(),
            },
        )
        .unwrap_err();
    assert_eq!(bad_model.code, code::INVALID);

    // 非 owner 无管理权
    let u2 = ActorContext::user("u2");
    let e = d
        .save_bot(
            &u2,
            NOW,
            &SaveBot {
                request_id: "u2-edit".into(),
                bot_id: Some(b1.bot.id),
                expected_revision: 3,
                name: "越权".into(),
                config_ref: "cfg-v2".into(),
            },
        )
        .unwrap_err();
    assert_eq!(e.code, code::NOT_PERMITTED);
}

#[test]
fn t09_bot_disable_enable_pauses_director_stales_proposals_keeps_runs() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let bot = create_bot(&env, &a, "Director Bot D", "cfg-v1").bot;
    let seat = d
        .set_director(
            &a,
            NOW,
            &set_director_req(
                "sd1",
                "u1",
                "scope-A",
                0,
                Some(&bot.id),
                Some("2026-12-25T12:00:00Z"),
            ),
        )
        .unwrap()
        .director;

    let draft = ProposalDraft {
        origin_kind: "director".into(),
        origin_ref: "run-C0".into(),
        bot_id: Some(bot.id.clone()),
        config_version: Some(bot.config_version),
        director_revision: Some(seat.revision),
        ..base_tool_draft()
    };
    env.facts
        .s
        .borrow_mut()
        .proposal_drafts
        .insert("pd-dir".into(), draft.clone());

    let prop = d
        .propose_coordination(&a, NOW, &propose_req("pd1", "pd-dir", None, 0))
        .unwrap();
    assert_eq!(prop.proposal.state, PROP_OPEN);

    // 在途 Run 与待办记录
    {
        let mut s = env.facts.s.borrow_mut();
        s.inflight_runs
            .insert(bot.id.clone(), vec!["run-inflight-1".into()]);
        s.unhandled_tasks
            .insert(bot.id.clone(), vec!["task-unassigned-1".into()]);
    }

    let dis = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "dis1".into(),
                bot_id: bot.id.clone(),
                expected_revision: 1,
                state: BOT_DISABLED.into(),
                impact_ref: None,
            },
        )
        .unwrap();
    assert_eq!(dis.bot.state, BOT_DISABLED);
    assert_eq!(dis.unhandled_tasks, vec!["task-unassigned-1".to_string()]);
    assert_eq!(dis.inflight_runs, vec!["run-inflight-1".to_string()]);

    // 停用暂停角色：Director 修订递增，botId 保留但旧角色修订失效；提议已 stale
    let seat_after = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "director".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap()
        .directors
        .pop()
        .unwrap();
    assert_eq!(seat_after.bot_id.as_deref(), Some(bot.id.as_str()));
    assert!(seat_after.revision > seat.revision);

    let p_after = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: Some(prop.proposal.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(p_after.proposals[0].state, PROP_STALE);

    // disabled Bot 不能新任命 Director 或新提议
    let e = d
        .set_director(
            &a,
            NOW,
            &set_director_req(
                "sd-bad",
                "u1",
                "scope-B",
                0,
                Some(&bot.id),
                Some("2026-12-25T12:00:00Z"),
            ),
        )
        .unwrap_err();
    assert_eq!(e.code, code::NOT_PERMITTED);

    // 重新启用沿用身份、重验配置，旧提议不复活、不补发积压
    let en = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "en1".into(),
                bot_id: bot.id.clone(),
                expected_revision: dis.bot.revision,
                state: BOT_ENABLED.into(),
                impact_ref: None,
            },
        )
        .unwrap();
    assert_eq!(en.bot.id, bot.id);
    assert_eq!(en.bot.state, BOT_ENABLED);
    let seat_re = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "director".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap()
        .directors
        .pop()
        .unwrap();
    assert!(
        seat_re.revision > seat_after.revision,
        "重新启用再次推进角色修订"
    );
    let p_still = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: Some(prop.proposal.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(p_still.proposals[0].state, PROP_STALE);

    // 重验失败拒绝启用
    let dis2 = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "dis2".into(),
                bot_id: bot.id.clone(),
                expected_revision: en.bot.revision,
                state: BOT_DISABLED.into(),
                impact_ref: None,
            },
        )
        .unwrap();
    env.facts
        .s
        .borrow_mut()
        .deny_enable_bots
        .insert(bot.id.clone());
    let e_en = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "en-fail".into(),
                bot_id: bot.id.clone(),
                expected_revision: dis2.bot.revision,
                state: BOT_ENABLED.into(),
                impact_ref: None,
            },
        )
        .unwrap_err();
    assert_eq!(e_en.code, code::NOT_PERMITTED);
}

#[test]
fn t10_bot_delete_requires_preview_roles_and_is_terminal() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let bot = create_bot(&env, &a, "待删 Bot", "cfg-v1").bot;
    seed_memory_source(&env, &bot.id);
    let m = d
        .change_bot_memory(
            &a,
            NOW,
            &ChangeBotMemory {
                request_id: "m-save-del".into(),
                bot_id: bot.id.clone(),
                memory_id: None,
                expected_revision: 0,
                operation: "save".into(),
                draft_ref: Some("md-1".into()),
            },
        )
        .unwrap()
        .memory;
    assert!(m.content_ref.is_some());
    d.populate_memory_cache(&a, NOW, &bot.id).unwrap();
    assert_eq!(d.cached_memory_count(Some(&bot.id)).unwrap(), 1);
    let _seat = d
        .set_director(
            &a,
            NOW,
            &set_director_req(
                "sd-del",
                "u1",
                "scope-B",
                0,
                Some(&bot.id),
                Some("2026-12-25T12:00:00Z"),
            ),
        )
        .unwrap()
        .director;

    // 未停用不可删
    let p0 = d.preview_bot_impact(&a, NOW, &bot.id).unwrap();
    let e = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "del0".into(),
                bot_id: bot.id.clone(),
                expected_revision: bot.revision,
                state: BOT_DELETED.into(),
                impact_ref: Some(p0.impact_ref.clone()),
            },
        )
        .unwrap_err();
    assert_eq!(e.code, code::TARGET_MISMATCH);

    // 停用后仍任 Director 不可删
    let dis = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "del-dis".into(),
                bot_id: bot.id.clone(),
                expected_revision: bot.revision,
                state: BOT_DISABLED.into(),
                impact_ref: None,
            },
        )
        .unwrap();
    let e = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "del-no-impact".into(),
                bot_id: bot.id.clone(),
                expected_revision: dis.bot.revision,
                state: BOT_DELETED.into(),
                impact_ref: None,
            },
        )
        .unwrap_err();
    assert_eq!(e.code, code::TARGET_MISMATCH);

    let imp1 = d.preview_bot_impact(&a, NOW, &bot.id).unwrap();
    assert!(!imp1.can_delete);
    assert_eq!(imp1.director_scopes.len(), 1);
    let e = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "del-still-seat".into(),
                bot_id: bot.id.clone(),
                expected_revision: dis.bot.revision,
                state: BOT_DELETED.into(),
                impact_ref: Some(imp1.impact_ref.clone()),
            },
        )
        .unwrap_err();
    assert_eq!(e.code, code::TARGET_MISMATCH);

    // 解除角色后用新预览删除成功
    let cur_seat_rev = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-B".into(),
                view: "director".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap()
        .directors[0]
        .revision;
    let after_clear = d
        .set_director(
            &a,
            NOW,
            &set_director_req("sd-clear", "u1", "scope-B", cur_seat_rev, None, None),
        )
        .unwrap()
        .director;
    assert!(after_clear.bot_id.is_none() && after_clear.expires_at.is_none());
    let imp2 = d.preview_bot_impact(&a, NOW, &bot.id).unwrap();
    assert!(imp2.can_delete);

    // 过期预览拒绝
    let imp_old = d.preview_bot_impact(&a, NOW, &bot.id).unwrap();
    let e_exp = d
        .change_bot_state(
            &a,
            "2026-12-25T11:00:00Z",
            &ChangeBotState {
                request_id: "del-expired-prev".into(),
                bot_id: bot.id.clone(),
                expected_revision: dis.bot.revision,
                state: BOT_DELETED.into(),
                impact_ref: Some(imp_old.impact_ref.clone()),
            },
        )
        .unwrap_err();
    assert_eq!(e_exp.code, code::REVISION_MISMATCH);

    let del = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "del-ok".into(),
                bot_id: bot.id.clone(),
                expected_revision: dis.bot.revision,
                state: BOT_DELETED.into(),
                impact_ref: Some(imp2.impact_ref.clone()),
            },
        )
        .unwrap();
    assert_eq!(del.bot.state, BOT_DELETED);
    assert!(del.bot.revision > dis.bot.revision);
    assert_eq!(
        d.cached_memory_count(Some(&bot.id)).unwrap(),
        0,
        "删除清理派生缓存"
    );

    // 内存正文不可从历史读出，BotConfig 不回显
    let mems = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "memory".into(),
                target_ref: Some(bot.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert!(mems.memories.is_empty());
    let _ = m;
    let cfg = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: Some(bot.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert!(cfg.configs.is_empty());
    assert_eq!(cfg.bots[0].state, BOT_DELETED);
    assert!(cfg
        .gaps
        .contains(&"deleted-bot-config-redacted".to_string()));

    // 不可复活、不可再改
    let e_en = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "revive".into(),
                bot_id: bot.id.clone(),
                expected_revision: del.bot.revision,
                state: BOT_ENABLED.into(),
                impact_ref: None,
            },
        )
        .unwrap_err();
    assert_eq!(e_en.code, code::INVALID);
    let e_edit = d
        .save_bot(
            &a,
            NOW,
            &SaveBot {
                request_id: "edit-deleted".into(),
                bot_id: Some(bot.id.clone()),
                expected_revision: del.bot.revision,
                name: "复活".into(),
                config_ref: "cfg-v1".into(),
            },
        )
        .unwrap_err();
    assert_eq!(e_edit.code, code::INVALID);
    // 删除重放仍返回首次删除结果
    let del_re = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "del-ok".into(),
                bot_id: bot.id.clone(),
                expected_revision: dis.bot.revision,
                state: BOT_DELETED.into(),
                impact_ref: Some(imp2.impact_ref.clone()),
            },
        )
        .unwrap();
    assert!(del_re.replayed);
}

#[test]
fn t11_bot_memory_crud_expiry_scope_and_source_revocation() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let bot = create_bot(&env, &a, "记忆 Bot", "cfg-v1").bot;
    seed_memory_source(&env, &bot.id);

    // save 带 memoryId 拒绝；correct 缺 memoryId 拒绝；delete 带 draftRef 拒绝
    for (req, label) in [
        (
            ChangeBotMemory {
                request_id: "m-bad-1".into(),
                bot_id: bot.id.clone(),
                memory_id: Some("m-x".into()),
                expected_revision: 0,
                operation: "save".into(),
                draft_ref: Some("md-1".into()),
            },
            "save with id",
        ),
        (
            ChangeBotMemory {
                request_id: "m-bad-2".into(),
                bot_id: bot.id.clone(),
                memory_id: None,
                expected_revision: 0,
                operation: "correct".into(),
                draft_ref: Some("md-1".into()),
            },
            "correct missing id",
        ),
        (
            ChangeBotMemory {
                request_id: "m-bad-3".into(),
                bot_id: bot.id.clone(),
                memory_id: Some("m-x".into()),
                expected_revision: 0,
                operation: "delete".into(),
                draft_ref: Some("md-1".into()),
            },
            "delete with draft",
        ),
    ] {
        let e = d.change_bot_memory(&a, NOW, &req).unwrap_err();
        assert_eq!(e.code, code::INVALID, "{label}");
    }

    let saved = d
        .change_bot_memory(
            &a,
            NOW,
            &ChangeBotMemory {
                request_id: "m-save".into(),
                bot_id: bot.id.clone(),
                memory_id: None,
                expected_revision: 0,
                operation: "save".into(),
                draft_ref: Some("md-1".into()),
            },
        )
        .unwrap()
        .memory;
    assert_eq!(saved.revision, 1);

    d.populate_memory_cache(&a, NOW, &bot.id).unwrap();
    assert_eq!(d.cached_memory_count(Some(&bot.id)).unwrap(), 1);

    // 错 bot 目标纠正 -> hidden
    let bot2 = create_bot(&env, &a, "另一个 Bot", "cfg-v1").bot;
    let e_wrong_bot = d
        .change_bot_memory(
            &a,
            NOW,
            &ChangeBotMemory {
                request_id: "m-wrong-bot".into(),
                bot_id: bot2.id.clone(),
                memory_id: Some(saved.id.clone()),
                expected_revision: 1,
                operation: "correct".into(),
                draft_ref: Some("md-2".into()),
            },
        )
        .unwrap_err();
    assert_eq!(e_wrong_bot.code, code::NOT_PERMITTED);

    let corrected = d
        .change_bot_memory(
            &a,
            NOW,
            &ChangeBotMemory {
                request_id: "m-correct".into(),
                bot_id: bot.id.clone(),
                memory_id: Some(saved.id.clone()),
                expected_revision: 1,
                operation: "correct".into(),
                draft_ref: Some("md-2".into()),
            },
        )
        .unwrap()
        .memory;
    assert_eq!(corrected.revision, 2);
    assert_eq!(corrected.content_ref.as_deref(), Some("content-ref-2"));
    assert_eq!(
        d.cached_memory_count(Some(&bot.id)).unwrap(),
        0,
        "纠正清除旧缓存"
    );

    // 范围交集不匹配读不到：memory 在 scope-A，req scope-B
    let cross_scope = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-B".into(),
                view: "memory".into(),
                target_ref: Some(bot.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert!(cross_scope.memories.is_empty());

    // 到期瞬间失效（now == expiresAt）
    env.facts.s.borrow_mut().memory_drafts.insert(
        "md-exp".into(),
        memory_draft(&bot.id, "2026-12-25T10:00:00Z"),
    );
    let e_exp = d
        .change_bot_memory(
            &a,
            NOW,
            &ChangeBotMemory {
                request_id: "m-exp".into(),
                bot_id: bot.id.clone(),
                memory_id: None,
                expected_revision: 0,
                operation: "save".into(),
                draft_ref: Some("md-exp".into()),
            },
        )
        .unwrap_err();
    assert_eq!(e_exp.code, code::AUTHORIZATION_EXPIRED);

    // 非版本化 sourceRef 拒绝
    env.facts.s.borrow_mut().sources.insert(
        ("src-C@v1".into(), "scope-A".into()),
        SourceAccess {
            readable: true,
            versioned: false,
            revoked: false,
        },
    );
    let e_unv = d
        .change_bot_memory(
            &a,
            NOW,
            &ChangeBotMemory {
                request_id: "m-unv".into(),
                bot_id: bot.id.clone(),
                memory_id: None,
                expected_revision: 0,
                operation: "save".into(),
                draft_ref: Some("md-2".into()),
            },
        )
        .unwrap_err();
    assert_eq!(e_unv.code, code::TARGET_MISMATCH);
    // 恢复版本化
    env.facts
        .s
        .borrow_mut()
        .sources
        .get_mut(&("src-C@v1".into(), "scope-A".into()))
        .unwrap()
        .versioned = true;

    // 先测正常 delete 只返回失效记录
    let m_del = d
        .change_bot_memory(
            &a,
            NOW,
            &ChangeBotMemory {
                request_id: "m-save-todel".into(),
                bot_id: bot.id.clone(),
                memory_id: None,
                expected_revision: 0,
                operation: "save".into(),
                draft_ref: Some("md-2".into()),
            },
        )
        .unwrap()
        .memory;
    d.populate_memory_cache(&a, NOW, &bot.id).unwrap();
    let del_m = d
        .change_bot_memory(
            &a,
            NOW,
            &ChangeBotMemory {
                request_id: "m-del-ok".into(),
                bot_id: bot.id.clone(),
                memory_id: Some(m_del.id.clone()),
                expected_revision: m_del.revision,
                operation: "delete".into(),
                draft_ref: None,
            },
        )
        .unwrap();
    assert_eq!(del_m.memory.content_ref, None);
    assert_eq!(del_m.memory.revision, m_del.revision + 1);

    // 来源撤回：立即使读不可用并清缓存、只留失效出处
    d.populate_memory_cache(&a, NOW, &bot.id).unwrap();
    assert!(d.cached_memory_count(Some(&bot.id)).unwrap() >= 1);
    let n = d.invalidate_source(NOW, "src-C@v1").unwrap();
    assert_eq!(n, 1);
    assert_eq!(d.cached_memory_count(Some(&bot.id)).unwrap(), 0);
    let ev_after_inv = d.events().unwrap().len();
    assert_eq!(
        d.invalidate_source(NOW, "src-C@v1").unwrap(),
        0,
        "重复撤源不重复发事件"
    );
    assert_eq!(d.events().unwrap().len(), ev_after_inv);

    // 撤源后新增记忆同样拒绝（authorization_withdrawn）
    let e_rev = d
        .change_bot_memory(
            &a,
            NOW,
            &ChangeBotMemory {
                request_id: "m-after-rev".into(),
                bot_id: bot.id.clone(),
                memory_id: None,
                expected_revision: 0,
                operation: "save".into(),
                draft_ref: Some("md-1".into()),
            },
        )
        .unwrap_err();
    assert_eq!(e_rev.code, code::AUTHORIZATION_WITHDRAWN);

    assert!(d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "memory".into(),
                target_ref: Some(bot.id.clone()),
                page_ref: None,
            }
        )
        .unwrap()
        .memories
        .is_empty());
}

#[test]
fn t12_director_appointment_vacancy_scope_and_human_rules() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let b1 = create_bot(&env, &a, "Bot A", "cfg-v1").bot;
    let b2 = create_bot(&env, &a, "Bot B", "cfg-v1").bot;

    // 非人类主体不可任命
    let mut bot_actor = a.clone();
    bot_actor.actor_kind = "bot".into();
    assert_eq!(
        d.set_director(
            &bot_actor,
            NOW,
            &set_director_req(
                "sd-x1",
                "u1",
                "scope-A",
                0,
                Some(&b1.id),
                Some("2026-12-25T12:00:00Z")
            )
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );
    // 不可为他人任命
    assert_eq!(
        d.set_director(
            &a,
            NOW,
            &set_director_req(
                "sd-x2",
                "u2",
                "scope-A",
                0,
                Some(&b1.id),
                Some("2026-12-25T12:00:00Z")
            )
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );
    // 参数组合不完整
    assert_eq!(
        d.set_director(
            &a,
            NOW,
            &set_director_req("sd-x3", "u1", "scope-A", 0, Some(&b1.id), None)
        )
        .unwrap_err()
        .code,
        code::INVALID
    );
    assert_eq!(
        d.set_director(
            &a,
            NOW,
            &set_director_req(
                "sd-x4",
                "u1",
                "scope-A",
                0,
                None,
                Some("2026-12-25T12:00:00Z")
            )
        )
        .unwrap_err()
        .code,
        code::INVALID
    );
    // 截止时间须晚于 now
    assert_eq!(
        d.set_director(
            &a,
            NOW,
            &set_director_req("sd-x5", "u1", "scope-A", 0, Some(&b1.id), Some(NOW))
        )
        .unwrap_err()
        .code,
        code::AUTHORIZATION_EXPIRED
    );

    // 任命并验证范围不自动扩大
    let s_a = d
        .set_director(
            &a,
            NOW,
            &set_director_req(
                "sd-a",
                "u1",
                "scope-A",
                0,
                Some(&b1.id),
                Some("2026-12-25T12:00:00Z"),
            ),
        )
        .unwrap()
        .director;
    assert_eq!(s_a.revision, 1);
    let s_b = d
        .set_director(
            &a,
            NOW,
            &set_director_req(
                "sd-b",
                "u1",
                "scope-B",
                0,
                Some(&b2.id),
                Some("2026-12-25T12:30:00Z"),
            ),
        )
        .unwrap()
        .director;
    assert_eq!(s_b.revision, 1);

    // scope-A 换任只影响 scope-A
    let s_a2 = d
        .set_director(
            &a,
            NOW,
            &set_director_req(
                "sd-a2",
                "u1",
                "scope-A",
                1,
                Some(&b2.id),
                Some("2026-12-25T13:00:00Z"),
            ),
        )
        .unwrap()
        .director;
    assert_eq!(s_a2.revision, 2);
    assert_eq!(s_a2.bot_id.as_deref(), Some(b2.id.as_str()));
    let list_b = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-B".into(),
                view: "director".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap()
        .directors;
    assert_eq!(list_b.len(), 1);
    assert_eq!(list_b[0].bot_id.as_deref(), Some(b2.id.as_str()));
    assert_eq!(list_b[0].revision, 1);

    // 退出清空 botId 与 expiresAt 且保留席位修订
    let cleared = d
        .set_director(
            &a,
            NOW,
            &set_director_req("sd-clear-a", "u1", "scope-A", 2, None, None),
        )
        .unwrap()
        .director;
    assert!(cleared.bot_id.is_none() && cleared.expires_at.is_none());
    assert_eq!(cleared.revision, 3);

    // 同一修订无变化 -> 不 bump、不发事件
    let ev = d.events().unwrap().len();
    let same = d
        .set_director(
            &a,
            NOW,
            &set_director_req("sd-noop", "u1", "scope-A", 3, None, None),
        )
        .unwrap();
    assert_eq!(same.director.revision, 3);
    assert_eq!(d.events().unwrap().len(), ev);
}

#[test]
fn t13_director_change_stales_dependent_proposals_and_no_memory_copy() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let bd = create_bot(&env, &a, "Director D", "cfg-v1").bot;
    let br = create_bot(&env, &a, "接任 R", "cfg-v1").bot;
    seed_memory_source(&env, &bd.id);

    let seat = d
        .set_director(
            &a,
            NOW,
            &set_director_req(
                "sd-d",
                "u1",
                "scope-A",
                0,
                Some(&bd.id),
                Some("2026-12-25T12:00:00Z"),
            ),
        )
        .unwrap()
        .director;
    let dir_draft = ProposalDraft {
        user_id: "u1".into(),
        scope_ref: "scope-A".into(),
        origin_kind: "director".into(),
        origin_ref: "run-C0".into(),
        bot_id: Some(bd.id.clone()),
        config_version: Some(bd.config_version),
        director_revision: Some(seat.revision),
        chat_id: None,
        task_id: None,
        reason: "协调分工".into(),
        impact: "分步执行".into(),
        uncertainty: None,
        evidence_refs: vec!["ev-1".into()],
        as_of: NOW.into(),
        expires_at: "2026-12-25T11:00:00Z".into(),
        steps: vec![],
    };
    env.facts
        .s
        .borrow_mut()
        .proposal_drafts
        .insert("pd-d".into(), dir_draft);
    let p = d
        .propose_coordination(&a, NOW, &propose_req("p-d1", "pd-d", None, 0))
        .unwrap();

    // 换任 Director：受影响建议原子转 stale 并在结果列出
    let res = d
        .set_director(
            &a,
            NOW,
            &set_director_req(
                "sd-r",
                "u1",
                "scope-A",
                seat.revision,
                Some(&br.id),
                Some("2026-12-25T12:30:00Z"),
            ),
        )
        .unwrap();
    assert_eq!(res.affected_proposals, vec![p.proposal.id.clone()]);
    assert_eq!(res.director.revision, seat.revision + 1);

    let old_p = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: Some(p.proposal.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(old_p.proposals[0].state, PROP_STALE);

    // 换任不复制旧 Bot 私人记忆（记忆仍属 bd，新 Bot 名下没有）
    let m_new = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "memory".into(),
                target_ref: Some(br.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert!(m_new.memories.is_empty());

    // 旧 directorRevision 不可再用于新提议
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-old-dir".into(),
        ProposalDraft {
            bot_id: Some(bd.id.clone()),
            config_version: Some(bd.config_version),
            director_revision: Some(seat.revision),
            ..base_tool_draft()
        },
    );
    // bd 仍在启用，但 director_revision 与现任座位不符
    env.facts
        .s
        .borrow_mut()
        .proposal_drafts
        .get_mut("pd-old-dir")
        .unwrap()
        .origin_kind = "director".into();
    env.facts
        .s
        .borrow_mut()
        .proposal_drafts
        .get_mut("pd-old-dir")
        .unwrap()
        .origin_ref = "run-C0".into();
    let e_old = d
        .propose_coordination(&a, NOW, &propose_req("p-old", "pd-old-dir", None, 0))
        .unwrap_err();
    assert!(matches!(
        e_old.code.as_str(),
        code::REVISION_MISMATCH | code::TARGET_MISMATCH
    ));

    // 无现任 Director 时仍可查原记录
    d.set_director(
        &a,
        NOW,
        &set_director_req(
            "sd-none",
            "u1",
            "scope-A",
            res.director.revision,
            None,
            None,
        ),
    )
    .unwrap();
    let hist = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: Some(p.proposal.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(hist.proposals.len(), 1);
}

#[test]
fn t14_proposal_pairing_origin_and_director_snapshot_validation() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let bot = create_bot(&env, &a, "提议 Bot", "cfg-v1").bot;

    // botId/configVersion 不成对
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-pair".into(),
        ProposalDraft {
            bot_id: Some(bot.id.clone()),
            config_version: None,
            ..base_tool_draft()
        },
    );
    assert_eq!(
        d.propose_coordination(&a, NOW, &propose_req("pp1", "pd-pair", None, 0))
            .unwrap_err()
            .code,
        code::INVALID
    );

    // configVersion 不是当前版
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-cv".into(),
        ProposalDraft {
            bot_id: Some(bot.id.clone()),
            config_version: Some(99),
            ..base_tool_draft()
        },
    );
    assert_eq!(
        d.propose_coordination(&a, NOW, &propose_req("pp2", "pd-cv", None, 0))
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );

    // 伪造来源 originRef 未核实 -> 拒绝
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-forge".into(),
        ProposalDraft {
            origin_ref: "self-claimed-run".into(),
            ..base_tool_draft()
        },
    );
    assert_eq!(
        d.propose_coordination(&a, NOW, &propose_req("pp3", "pd-forge", None, 0))
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );

    // 未知 originKind
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-kind".into(),
        ProposalDraft {
            origin_kind: "magic".into(),
            ..base_tool_draft()
        },
    );
    assert_eq!(
        d.propose_coordination(&a, NOW, &propose_req("pp4", "pd-kind", None, 0))
            .unwrap_err()
            .code,
        code::INVALID
    );

    // 仅文本“请复核”式 uncertainty 可保存但停在澄清，不可 select
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-unc".into(),
        ProposalDraft {
            uncertainty: Some("缺目标产物版本".into()),
            steps: vec![],
            ..base_tool_draft()
        },
    );
    let p = d
        .propose_coordination(&a, NOW, &propose_req("pp-unc", "pd-unc", None, 0))
        .unwrap();
    assert_eq!(p.proposal.state, PROP_OPEN);
    assert_eq!(p.proposal.uncertainty.as_deref(), Some("缺目标产物版本"));
    let e_sel = d
        .select_coordination(
            &a,
            NOW,
            &SelectCoordination {
                request_id: "sel-unc".into(),
                proposal_id: p.proposal.id.clone(),
                expected_revision: 1,
                choice: "select".into(),
            },
        )
        .unwrap_err();
    assert_eq!(e_sel.code, code::TARGET_MISMATCH);

    // 停用 Bot 不可发起提议
    d.change_bot_state(
        &a,
        NOW,
        &ChangeBotState {
            request_id: "dis-p-bot".into(),
            bot_id: bot.id.clone(),
            expected_revision: 1,
            state: BOT_DISABLED.into(),
            impact_ref: None,
        },
    )
    .unwrap();
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-dis-bot".into(),
        ProposalDraft {
            bot_id: Some(bot.id.clone()),
            config_version: Some(1),
            ..base_tool_draft()
        },
    );
    assert_eq!(
        d.propose_coordination(&a, NOW, &propose_req("pp-dis", "pd-dis-bot", None, 0))
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
}

#[test]
fn t15_proposal_chat_task_independence_and_evidence_dedup() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-c-only".into(),
        ProposalDraft {
            chat_id: Some("C1".into()),
            task_id: None,
            evidence_refs: vec!["ev-1".into(), "ev-1".into(), "ev-2".into()],
            ..base_tool_draft()
        },
    );
    let p1 = d
        .propose_coordination(&a, NOW, &propose_req("pc1", "pd-c-only", None, 0))
        .unwrap();
    assert_eq!(p1.proposal.chat_id.as_deref(), Some("C1"));
    assert_eq!(p1.proposal.task_id, None, "chatId 不得推导 taskId");
    assert_eq!(
        p1.proposal.evidence_refs,
        vec!["ev-1".to_string(), "ev-2".to_string()]
    );

    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-t-only".into(),
        ProposalDraft {
            chat_id: None,
            task_id: Some("T1".into()),
            ..base_tool_draft()
        },
    );
    let p2 = d
        .propose_coordination(&a, NOW, &propose_req("pt1", "pd-t-only", None, 0))
        .unwrap();
    assert_eq!(p2.proposal.task_id.as_deref(), Some("T1"));
    assert_eq!(p2.proposal.chat_id, None, "taskId 不得推导 chatId");

    // 过期提议拒绝且零写入
    let before = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap()
        .proposals
        .len();
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-exp".into(),
        ProposalDraft {
            expires_at: "2026-12-25T10:00:00Z".into(),
            ..base_tool_draft()
        },
    );
    assert_eq!(
        d.propose_coordination(&a, NOW, &propose_req("pexp", "pd-exp", None, 0))
            .unwrap_err()
            .code,
        code::AUTHORIZATION_EXPIRED
    );
    let after = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap()
        .proposals
        .len();
    assert_eq!(before, after);

    // 空白 reason/impact 拒绝
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-blank".into(),
        ProposalDraft {
            reason: "   ".into(),
            ..base_tool_draft()
        },
    );
    assert_eq!(
        d.propose_coordination(&a, NOW, &propose_req("pblank", "pd-blank", None, 0))
            .unwrap_err()
            .code,
        code::INVALID
    );
}

#[test]
fn t16_steps_after_dag_versioned_inputs_limits_and_scope() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();

    for (label, mut steps) in [
        (
            "missing",
            vec![StepDraft {
                key: "a".into(),
                after: vec!["not-there".into()],
                ..base_tool_draft().steps[0].clone()
            }],
        ),
        (
            "self",
            vec![StepDraft {
                key: "a".into(),
                after: vec!["a".into()],
                ..base_tool_draft().steps[0].clone()
            }],
        ),
        (
            "cycle",
            vec![
                StepDraft {
                    key: "a".into(),
                    after: vec!["b".into()],
                    ..base_tool_draft().steps[0].clone()
                },
                StepDraft {
                    key: "b".into(),
                    after: vec!["a".into()],
                    ..base_tool_draft().steps[0].clone()
                },
            ],
        ),
    ] {
        let mut pd = base_tool_draft();
        pd.steps.append(&mut steps);
        pd.steps = pd.steps.drain(1..).collect();
        env.facts
            .s
            .borrow_mut()
            .proposal_drafts
            .insert(format!("pd-{label}"), pd);
        let e = d
            .propose_coordination(
                &a,
                NOW,
                &propose_req(&format!("r-{label}"), &format!("pd-{label}"), None, 0),
            )
            .unwrap_err();
        assert_eq!(e.code, code::INVALID, "{label} after 必须拒绝");
    }

    // 有效 DAG：s3 依赖 s1、s2 -> 映射为同提议内持久化 step id
    let s_base = base_tool_draft().steps[0].clone();
    let mut pd_ok = base_tool_draft();
    pd_ok.steps = vec![
        StepDraft {
            key: "s1".into(),
            ..s_base.clone()
        },
        StepDraft {
            key: "s2".into(),
            ..s_base.clone()
        },
        StepDraft {
            key: "s3".into(),
            after: vec!["s1".into(), "s2".into()],
            ..s_base.clone()
        },
    ];
    env.facts
        .s
        .borrow_mut()
        .proposal_drafts
        .insert("pd-dag".into(), pd_ok);
    let ok = d
        .propose_coordination(&a, NOW, &propose_req("dag1", "pd-dag", None, 0))
        .unwrap();
    assert_eq!(ok.proposal.step_ids.len(), 3);
    assert_eq!(
        ok.steps[2].after,
        vec![ok.steps[0].id.clone(), ok.steps[1].id.clone()]
    );
    assert!(ok.steps.iter().all(|s| s.proposal_id == ok.proposal.id));

    // 未版本化 inputRef 拒绝
    let mut pd_bad_in = base_tool_draft();
    pd_bad_in.steps[0].input_refs = vec!["ref-unversioned".into()];
    env.facts
        .s
        .borrow_mut()
        .proposal_drafts
        .insert("pd-badin".into(), pd_bad_in);
    assert_eq!(
        d.propose_coordination(&a, NOW, &propose_req("badin", "pd-badin", None, 0))
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );

    // 步骤期限超过提议期限拒绝
    let mut pd_step_exp = base_tool_draft();
    pd_step_exp.steps[0].expires_at = "2026-12-25T12:00:00Z".into();
    env.facts
        .s
        .borrow_mut()
        .proposal_drafts
        .insert("pd-stepexp".into(), pd_step_exp);
    assert_eq!(
        d.propose_coordination(&a, NOW, &propose_req("stepexp", "pd-stepexp", None, 0))
            .unwrap_err()
            .code,
        code::INVALID
    );

    // 无效 limitRef / returnScopeRef 拒绝
    let mut pd_lim = base_tool_draft();
    pd_lim.steps[0].limit_ref = "limit-missing".into();
    env.facts
        .s
        .borrow_mut()
        .proposal_drafts
        .insert("pd-lim".into(), pd_lim);
    assert_eq!(
        d.propose_coordination(&a, NOW, &propose_req("lim", "pd-lim", None, 0))
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );

    let mut pd_rs = base_tool_draft();
    pd_rs.steps[0].return_scope_ref = "rs-unknown".into();
    env.facts
        .s
        .borrow_mut()
        .proposal_drafts
        .insert("pd-rs".into(), pd_rs);
    assert_eq!(
        d.propose_coordination(&a, NOW, &propose_req("rs", "pd-rs", None, 0))
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
}

#[test]
fn t17_select_withdraw_machine_and_no_dispatch_or_cancel() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let p = d
        .propose_coordination(&a, NOW, &propose_req("sp1", "pd-tool", None, 0))
        .unwrap()
        .proposal;

    // 非本人或非人类拒绝
    let u2 = ActorContext::user("u2");
    assert_eq!(
        d.select_coordination(
            &u2,
            NOW,
            &SelectCoordination {
                request_id: "sel-u2".into(),
                proposal_id: p.id.clone(),
                expected_revision: 1,
                choice: "select".into()
            }
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );
    let mut tool_a = a.clone();
    tool_a.actor_kind = "tool".into();
    assert_eq!(
        d.select_coordination(
            &tool_a,
            NOW,
            &SelectCoordination {
                request_id: "sel-tool".into(),
                proposal_id: p.id.clone(),
                expected_revision: 1,
                choice: "select".into()
            }
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );

    // 错误修订
    assert_eq!(
        d.select_coordination(
            &a,
            NOW,
            &SelectCoordination {
                request_id: "sel-stale".into(),
                proposal_id: p.id.clone(),
                expected_revision: 0,
                choice: "select".into()
            }
        )
        .unwrap_err()
        .code,
        code::REVISION_MISMATCH
    );

    let exec = MockExec::new(&env.db);
    let s0 = d
        .select_coordination(
            &a,
            NOW,
            &SelectCoordination {
                request_id: "sel-1".into(),
                proposal_id: p.id.clone(),
                expected_revision: 1,
                choice: "select".into(),
            },
        )
        .unwrap();
    assert_eq!(s0.proposal.state, PROP_SELECTED);
    assert!(!s0.dispatched);
    assert_eq!(exec.external_sends.get(), 0, "select 不派发模型");

    // selected -> select 非法（README 只允许 open -> selected）
    assert_eq!(
        d.select_coordination(
            &a,
            NOW,
            &SelectCoordination {
                request_id: "sel-again".into(),
                proposal_id: p.id.clone(),
                expected_revision: 2,
                choice: "select".into()
            }
        )
        .unwrap_err()
        .code,
        code::INVALID
    );

    // selected -> withdraw 合法，且不取消已关联尝试
    exec.insert_run(make_run("run-linked", "u1", "unknown", None));
    let w = d
        .select_coordination(
            &a,
            NOW,
            &SelectCoordination {
                request_id: "wd-1".into(),
                proposal_id: p.id.clone(),
                expected_revision: 2,
                choice: "withdraw".into(),
            },
        )
        .unwrap();
    assert_eq!(w.proposal.state, PROP_WITHDRAWN);
    assert_eq!(
        exec.runs.borrow().get("run-linked").unwrap().state,
        "unknown"
    );

    // 终态不可再迁移
    assert_eq!(
        d.select_coordination(
            &a,
            NOW,
            &SelectCoordination {
                request_id: "sel-term".into(),
                proposal_id: p.id.clone(),
                expected_revision: 3,
                choice: "select".into()
            }
        )
        .unwrap_err()
        .code,
        code::INVALID
    );
    assert_eq!(
        d.select_coordination(
            &a,
            NOW,
            &SelectCoordination {
                request_id: "wd-term".into(),
                proposal_id: p.id.clone(),
                expected_revision: 3,
                choice: "withdraw".into()
            }
        )
        .unwrap_err()
        .code,
        code::INVALID
    );

    // open -> withdraw 合法；choice 非法值报 invalid
    let p2 = d
        .propose_coordination(&a, NOW, &propose_req("sp2", "pd-tool", None, 0))
        .unwrap()
        .proposal;
    assert_eq!(
        d.select_coordination(
            &a,
            NOW,
            &SelectCoordination {
                request_id: "bad-choice".into(),
                proposal_id: p2.id.clone(),
                expected_revision: 1,
                choice: "approve".into()
            }
        )
        .unwrap_err()
        .code,
        code::INVALID
    );
    assert_eq!(
        d.select_coordination(
            &a,
            NOW,
            &SelectCoordination {
                request_id: "wd-open".into(),
                proposal_id: p2.id.clone(),
                expected_revision: 1,
                choice: "withdraw".into()
            }
        )
        .unwrap()
        .proposal
        .state,
        PROP_WITHDRAWN
    );
}

#[test]
fn t18_select_blocks_missing_version_limit_or_uncertainty_keeps_open() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();

    // 缺具体目标/产物版本 -> select 拒绝且保持 open 零事件
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-nov".into(),
        ProposalDraft {
            steps: vec![StepDraft {
                target_ref: "target-no-version".into(),
                ..base_tool_draft().steps[0].clone()
            }],
            ..base_tool_draft()
        },
    );
    let p = d
        .propose_coordination(&a, NOW, &propose_req("nov", "pd-nov", None, 0))
        .unwrap()
        .proposal;
    let ev = d.events().unwrap().len();
    assert_eq!(
        d.select_coordination(
            &a,
            NOW,
            &SelectCoordination {
                request_id: "sel-nov".into(),
                proposal_id: p.id.clone(),
                expected_revision: 1,
                choice: "select".into()
            }
        )
        .unwrap_err()
        .code,
        code::TARGET_MISMATCH
    );
    let reread = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: Some(p.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(reread.proposals[0].state, PROP_OPEN);
    assert_eq!(reread.proposals[0].revision, 1);
    assert_eq!(d.events().unwrap().len(), ev);

    // 限额耗尽禁发
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-l0".into(),
        ProposalDraft {
            steps: vec![StepDraft {
                limit_ref: "limit-zero".into(),
                ..base_tool_draft().steps[0].clone()
            }],
            ..base_tool_draft()
        },
    );
    // limit-zero 在 propose 时 limit_fact valid 即通过
    let pl = d
        .propose_coordination(&a, NOW, &propose_req("l0", "pd-l0", None, 0))
        .unwrap()
        .proposal;
    assert_eq!(
        d.select_coordination(
            &a,
            NOW,
            &SelectCoordination {
                request_id: "sel-l0".into(),
                proposal_id: pl.id.clone(),
                expected_revision: 1,
                choice: "select".into()
            }
        )
        .unwrap_err()
        .code,
        code::TARGET_MISMATCH
    );

    // 输入引用被撤回后禁发
    env.facts
        .s
        .borrow_mut()
        .inputs
        .get_mut("ref-C@v1")
        .unwrap()
        .revoked = true;
    assert_eq!(
        d.select_coordination(
            &a,
            NOW,
            &SelectCoordination {
                request_id: "sel-revin".into(),
                proposal_id: p.id.clone(),
                expected_revision: 1,
                choice: "select".into()
            }
        )
        .unwrap_err()
        .code,
        code::TARGET_MISMATCH
    );
}

#[test]
fn t19_proposal_expiry_marks_stale_once_and_emits_once() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-short".into(),
        ProposalDraft {
            expires_at: "2026-12-25T10:05:00Z".into(),
            steps: vec![StepDraft {
                expires_at: "2026-12-25T10:04:00Z".into(),
                ..base_tool_draft().steps[0].clone()
            }],
            ..base_tool_draft()
        },
    );
    let p = d
        .propose_coordination(&a, NOW, &propose_req("pshort", "pd-short", None, 0))
        .unwrap()
        .proposal;
    let ev_before = d.events().unwrap().len();

    let at_expiry = "2026-12-25T10:05:00Z";
    let e = d
        .select_coordination(
            &a,
            at_expiry,
            &SelectCoordination {
                request_id: "sel-at-exp".into(),
                proposal_id: p.id.clone(),
                expected_revision: 1,
                choice: "select".into(),
            },
        )
        .unwrap_err();
    assert_eq!(e.code, code::REVISION_MISMATCH);

    let r = d
        .read_coordination(
            &a,
            at_expiry,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: Some(p.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(r.proposals[0].state, PROP_STALE);
    assert_eq!(r.proposals[0].revision, 2);
    assert_eq!(
        d.events().unwrap().len(),
        ev_before + 1,
        "首次落账失效只发一次变化事件"
    );

    let e2 = d
        .select_coordination(
            &a,
            "2026-12-25T10:06:00Z",
            &SelectCoordination {
                request_id: "sel-at-exp-2".into(),
                proposal_id: p.id.clone(),
                expected_revision: 2,
                choice: "select".into(),
            },
        )
        .unwrap_err();
    assert_eq!(e2.code, code::INVALID);
    assert_eq!(
        d.events().unwrap().len(),
        ev_before + 1,
        "已 stale 不重复发事件"
    );
}

#[test]
fn t20_propose_supersedes_atomic_stale_and_history_preserved() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let p1 = d
        .propose_coordination(&a, NOW, &propose_req("s1", "pd-tool", None, 0))
        .unwrap();
    assert_eq!(p1.proposal.revision, 1);

    // 取代修订不匹配 -> 零变化
    let e = d
        .propose_coordination(
            &a,
            NOW,
            &propose_req("s2-bad", "pd-tool", Some(&p1.proposal.id), 0),
        )
        .unwrap_err();
    assert_eq!(e.code, code::REVISION_MISMATCH);
    assert_eq!(
        d.read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: Some(p1.proposal.id.clone()),
                page_ref: None
            }
        )
        .unwrap()
        .proposals[0]
            .state,
        PROP_OPEN
    );

    // 正确取代：旧提议原子 stale，新提议新 id open，历史与步骤保留
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-tool-2".into(),
        ProposalDraft {
            reason: "澄清后的复核理由".into(),
            ..base_tool_draft()
        },
    );
    let p2 = d
        .propose_coordination(
            &a,
            "2026-12-25T10:01:00Z",
            &propose_req("s2-ok", "pd-tool-2", Some(&p1.proposal.id), 1),
        )
        .unwrap();
    assert_ne!(p1.proposal.id, p2.proposal.id);
    assert_eq!(p2.proposal.revision, 1);
    assert_eq!(p2.proposal.state, PROP_OPEN);

    let old_view = d
        .read_coordination(
            &a,
            "2026-12-25T10:01:00Z",
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: Some(p1.proposal.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(old_view.proposals[0].state, PROP_STALE);
    assert_eq!(old_view.proposals[0].revision, 2);
    assert_eq!(
        old_view.steps.len(),
        p1.steps.len(),
        "被取代提议的步骤历史保留"
    );

    // 终态（withdrawn）不可被当作 open 取代
    let p3 = d
        .propose_coordination(&a, NOW, &propose_req("s3", "pd-tool", None, 0))
        .unwrap()
        .proposal;
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "wd-p3".into(),
            proposal_id: p3.id.clone(),
            expected_revision: 1,
            choice: "withdraw".into(),
        },
    )
    .unwrap();
    assert!(d
        .propose_coordination(
            &a,
            NOW,
            &propose_req("sup-wd", "pd-tool-2", Some(&p3.id), 2)
        )
        .is_err());
}

#[test]
fn t21_propose_and_select_dedup_and_mutable_draft_conflict() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let req = propose_req("prop-dedup-1", "pd-tool", None, 0);
    let r1 = d.propose_coordination(&a, NOW, &req).unwrap();
    let ev = d.events().unwrap().len();
    let r2 = d
        .propose_coordination(&a, "2026-12-25T10:02:00Z", &req)
        .unwrap();
    assert!(r2.replayed);
    assert_eq!(r1.proposal.id, r2.proposal.id);
    assert_eq!(d.events().unwrap().len(), ev);

    // 同一 draftRef 内容改变但 requestId 相同 -> conflict
    env.facts
        .s
        .borrow_mut()
        .proposal_drafts
        .get_mut("pd-tool")
        .unwrap()
        .reason = "修改后的内容".into();
    assert_eq!(
        d.propose_coordination(&a, NOW, &req).unwrap_err().code,
        code::REQUEST_MISMATCH
    );
    env.facts
        .s
        .borrow_mut()
        .proposal_drafts
        .get_mut("pd-tool")
        .unwrap()
        .reason = base_tool_draft().reason;

    // Select 重放只回首次结果
    let sreq = SelectCoordination {
        request_id: "sel-dedup-1".into(),
        proposal_id: r1.proposal.id.clone(),
        expected_revision: 1,
        choice: "select".into(),
    };
    let s1 = d.select_coordination(&a, NOW, &sreq).unwrap();
    let ev_after_s = d.events().unwrap().len();
    let s2 = d
        .select_coordination(&a, "2026-12-25T10:03:00Z", &sreq)
        .unwrap();
    assert!(s2.replayed);
    assert_eq!(s2.proposal.revision, s1.proposal.revision);
    assert_eq!(d.events().unwrap().len(), ev_after_s);

    let mut s_changed = sreq.clone();
    s_changed.choice = "withdraw".into();
    assert_eq!(
        d.select_coordination(&a, NOW, &s_changed).unwrap_err().code,
        code::REQUEST_MISMATCH
    );
}

#[test]
fn t22_invitation_timing_mute_prompt_once_and_backlog() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let p = d
        .propose_coordination(&a, NOW, &propose_req("inv-p", "pd-tool", None, 0))
        .unwrap()
        .proposal;

    // not_before 未到
    let inv1 = d
        .set_invitation(
            &a,
            NOW,
            &SetInvitation {
                request_id: "inv-1".into(),
                proposal_id: p.id.clone(),
                expected_revision: 0,
                not_before: "2026-12-25T10:30:00Z".into(),
                muted: false,
            },
        )
        .unwrap();
    assert_eq!(inv1.invitation.revision, 1);
    assert!(!inv1.should_notify_now);
    assert_eq!(inv1.notice_reason, "before-not-before");

    let at_due = "2026-12-25T10:30:00Z";
    let view_due = d
        .read_coordination(
            &a,
            at_due,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "invitations".into(),
                target_ref: Some(p.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert!(view_due.notices[0].should_notify);

    // 记录一次提示后同一提议修订不再打断，且不增邀请修订/不发事件
    let ev_before = d.events().unwrap().len();
    let prompted = d.record_invitation_prompt(&a, at_due, &p.id).unwrap();
    assert_eq!(prompted.revision, 1);
    assert_eq!(d.events().unwrap().len(), ev_before);
    let view_after = d
        .read_coordination(
            &a,
            at_due,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "invitations".into(),
                target_ref: Some(p.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert!(!view_after.notices[0].should_notify);
    assert_eq!(view_after.notices[0].reason, "already-prompted");

    // 静音即使到点也不提示
    let muted = d
        .set_invitation(
            &a,
            at_due,
            &SetInvitation {
                request_id: "inv-mute".into(),
                proposal_id: p.id.clone(),
                expected_revision: 1,
                not_before: "2026-12-25T10:25:00Z".into(),
                muted: true,
            },
        )
        .unwrap();
    assert!(muted.invitation.muted);
    assert_eq!(muted.notice_reason, "muted");
    assert_eq!(muted.invitation.revision, 2);

    // 修订冲突
    assert_eq!(
        d.set_invitation(
            &a,
            at_due,
            &SetInvitation {
                request_id: "inv-stale".into(),
                proposal_id: p.id.clone(),
                expected_revision: 1,
                not_before: "2026-12-25T10:25:00Z".into(),
                muted: false,
            }
        )
        .unwrap_err()
        .code,
        code::REVISION_MISMATCH
    );

    // 新提议：静音=false 到点后遇到积压或暂缓 DecisionPoint 时无需打扰
    let p2 = d
        .propose_coordination(&a, at_due, &propose_req("inv-p2", "pd-tool", None, 0))
        .unwrap()
        .proposal;
    d.set_invitation(
        &a,
        at_due,
        &SetInvitation {
            request_id: "inv-p2-s".into(),
            proposal_id: p2.id.clone(),
            expected_revision: 0,
            not_before: "2026-12-25T10:00:00Z".into(),
            muted: false,
        },
    )
    .unwrap();
    env.facts
        .s
        .borrow_mut()
        .reminder_blocks
        .insert(p2.id.clone(), "backlog-exceeded".into());
    let v2 = d
        .read_coordination(
            &a,
            at_due,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "invitations".into(),
                target_ref: Some(p2.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert!(!v2.notices[0].should_notify);
    assert_eq!(v2.notices[0].reason, "backlog-exceeded");

    // 跨主体或撤 scope 读权不返回目标信息
    let u2 = ActorContext::user("u2");
    assert_eq!(
        d.set_invitation(
            &u2,
            at_due,
            &SetInvitation {
                request_id: "inv-u2".into(),
                proposal_id: p2.id.clone(),
                expected_revision: 0,
                not_before: "2026-12-25T10:00:00Z".into(),
                muted: false,
            }
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );
}

#[test]
fn t23_read_views_permission_redaction_and_evidence_trim() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let b = create_bot(&env, &a, "视图 Bot", "cfg-v1").bot;
    seed_memory_source(&env, &b.id);
    add_participation(&d, &a, "rv-p1", "Bot", &b.id, "Chat", "C1", 4, true, 0).unwrap();
    d.change_bot_memory(
        &a,
        NOW,
        &ChangeBotMemory {
            request_id: "rv-m1".into(),
            bot_id: b.id.clone(),
            memory_id: None,
            expected_revision: 0,
            operation: "save".into(),
            draft_ref: Some("md-1".into()),
        },
    )
    .unwrap();
    d.set_director(
        &a,
        NOW,
        &set_director_req(
            "rv-sd",
            "u1",
            "scope-A",
            0,
            Some(&b.id),
            Some("2026-12-25T12:00:00Z"),
        ),
    )
    .unwrap();

    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-ev2".into(),
        ProposalDraft {
            evidence_refs: vec!["ev-1".into(), "ev-2".into()],
            ..base_tool_draft()
        },
    );
    let p = d
        .propose_coordination(&a, NOW, &propose_req("rv-pp", "pd-ev2", None, 0))
        .unwrap()
        .proposal;
    d.set_invitation(
        &a,
        NOW,
        &SetInvitation {
            request_id: "rv-inv".into(),
            proposal_id: p.id.clone(),
            expected_revision: 0,
            not_before: NOW.into(),
            muted: false,
        },
    )
    .unwrap();

    for view in [
        "participants",
        "config",
        "memory",
        "director",
        "proposals",
        "invitations",
    ] {
        let r = d
            .read_coordination(
                &a,
                NOW,
                &ReadCoordination {
                    scope_ref: "scope-A".into(),
                    view: view.into(),
                    target_ref: None,
                    page_ref: None,
                },
            )
            .unwrap();
        assert_eq!(r.view, view);
        assert_eq!(r.allowed.iter().any(|x| x == "SaveBot"), view == "config");
        match view {
            "participants" => assert!(r.participations.iter().any(|x| x.subject_id == b.id)),
            "config" => assert!(r.bots.iter().any(|x| x.id == b.id) && !r.configs.is_empty()),
            "memory" => assert_eq!(r.memories.len(), 1),
            "director" => assert_eq!(r.directors.len(), 1),
            "proposals" => assert!(r.proposals.iter().any(|x| x.id == p.id) && !r.steps.is_empty()),
            "invitations" => assert_eq!(r.invitations.len(), 1),
            _ => unreachable!(),
        }
    }

    // 证据引用撤权后只裁剪越权项而不删库内原记录，并给出缺口
    env.facts.s.borrow_mut().evidence_ok.remove("ev-2");
    let r_ev = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: Some(p.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(r_ev.proposals[0].evidence_refs, vec!["ev-1".to_string()]);
    assert!(r_ev.gaps.contains(&"evidence-trimmed".to_string()));

    // impact 视图返回 Bot 影响预览
    let r_imp = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "impact".into(),
                target_ref: Some(b.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    match r_imp.impact.unwrap() {
        ImpactView::Bot(v) => assert_eq!(v.bot_id, b.id),
        _ => panic!("expected bot impact"),
    }

    // read 权限缺失、scope 读权缺失
    let mut ro = a.clone();
    ro.permissions = vec!["read".into()];
    let r_ro = d
        .read_coordination(
            &ro,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(r_ro.allowed, vec!["ReadCoordination".to_string()]);
    env.facts.s.borrow_mut().read_scopes.remove("scope-A");
    assert_eq!(
        d.read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: None,
                page_ref: None,
            }
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );
    env.facts
        .s
        .borrow_mut()
        .read_scopes
        .insert("scope-A".into());
    assert_eq!(
        d.read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "bogus".into(),
                target_ref: None,
                page_ref: None,
            }
        )
        .unwrap_err()
        .code,
        code::INVALID
    );
}

#[test]
fn t24_pagination_watermark_tiebreak_tamper_and_expiry() {
    let env = Env::new();
    let mut d = env.domain();
    d.set_page_size(2);
    d.set_page_ttl_ms(5_000);
    let a = env.actor();

    // 同一 updated_ms 下 5 个 Bot 以稳定键排序
    for i in 1..=5 {
        create_bot(&env, &a, &format!("PageBot{i}"), "cfg-v1");
    }
    let p1 = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(p1.bots.len(), 2);
    assert!(p1.bots[0].id < p1.bots[1].id);
    assert!(p1.next_page_ref.is_some());

    // 第一页之后新增数据不混入后续页（watermark 隔离）
    let extra = create_bot(&env, &a, "AfterFirstPage", "cfg-v1").bot;

    let mut collected: Vec<String> = p1.bots.iter().map(|b| b.id.clone()).collect();
    let mut page_ref = p1.next_page_ref.clone();
    while let Some(pr) = page_ref.take() {
        let page = d
            .read_coordination(
                &a,
                NOW,
                &ReadCoordination {
                    scope_ref: "scope-A".into(),
                    view: "config".into(),
                    target_ref: None,
                    page_ref: Some(pr),
                },
            )
            .unwrap();
        collected.extend(page.bots.iter().map(|b| b.id.clone()));
        page_ref = page.next_page_ref;
    }
    assert_eq!(collected.len(), 5);
    assert!(!collected.contains(&extra.id));
    let unique: std::collections::HashSet<_> = collected.iter().collect();
    assert_eq!(unique.len(), 5, "跨页无重复");

    // 篡改游标 -> 拒绝
    let mut tampered = p1.next_page_ref.clone().unwrap();
    tampered.push_str("00");
    assert!(d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: None,
                page_ref: Some(tampered),
            }
        )
        .is_err());

    // 游标跨 scope 使用 -> revision_mismatch
    assert_eq!(
        d.read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-B".into(),
                view: "config".into(),
                target_ref: None,
                page_ref: p1.next_page_ref.clone(),
            }
        )
        .unwrap_err()
        .code,
        code::REVISION_MISMATCH
    );

    // 游标过期（now 达到 expires_ms）-> revision_mismatch 须重读
    let exp_err = d
        .read_coordination(
            &a,
            "2026-12-25T10:00:05Z",
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: None,
                page_ref: p1.next_page_ref.clone(),
            },
        )
        .unwrap_err();
    assert_eq!(exp_err.code, code::REVISION_MISMATCH);

    // 到期重读首页正常
    assert_eq!(
        d.read_coordination(
            &a,
            "2026-12-25T10:00:05Z",
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: None,
                page_ref: None,
            }
        )
        .unwrap()
        .bots
        .len(),
        2
    );
}

#[test]
fn t25_events_exact_four_kinds_field_sets_and_no_unknown() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    add_participation(&d, &a, "ev-p1", "User", "u2", "Chat", "C1", 4, true, 0).unwrap();
    let b = create_bot(&env, &a, "事件 Bot", "cfg-v1").bot;
    d.set_director(
        &a,
        NOW,
        &set_director_req(
            "ev-sd",
            "u1",
            "scope-A",
            0,
            Some(&b.id),
            Some("2026-12-25T12:00:00Z"),
        ),
    )
    .unwrap();
    let p = d
        .propose_coordination(&a, NOW, &propose_req("ev-pp", "pd-tool", None, 0))
        .unwrap()
        .proposal;
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "ev-sel".into(),
            proposal_id: p.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    d.set_invitation(
        &a,
        NOW,
        &SetInvitation {
            request_id: "ev-inv".into(),
            proposal_id: p.id.clone(),
            expected_revision: 0,
            not_before: NOW.into(),
            muted: false,
        },
    )
    .unwrap();

    let events = d.events().unwrap();
    let mut kinds = std::collections::HashSet::new();
    let mut ids = std::collections::HashSet::new();
    for stored in &events {
        let val = match &stored.event {
            CoordinationEvent::ParticipantChanged(ev) => {
                kinds.insert("ParticipantChanged");
                ids.insert(ev.event_id.clone());
                serde_json::to_value(ev).unwrap()
            }
            CoordinationEvent::DirectorChanged(ev) => {
                kinds.insert("DirectorChanged");
                ids.insert(ev.event_id.clone());
                serde_json::to_value(ev).unwrap()
            }
            CoordinationEvent::CoordinationChanged(ev) => {
                kinds.insert("CoordinationChanged");
                ids.insert(ev.event_id.clone());
                serde_json::to_value(ev).unwrap()
            }
            CoordinationEvent::InvitationChanged(ev) => {
                kinds.insert("InvitationChanged");
                ids.insert(ev.event_id.clone());
                serde_json::to_value(ev).unwrap()
            }
        };
        let keys: std::collections::HashSet<&str> = val
            .as_object()
            .unwrap()
            .keys()
            .map(|s| s.as_str())
            .collect();
        let expected: std::collections::HashSet<&str> = match &stored.event {
            CoordinationEvent::ParticipantChanged(_) => {
                ["eventId", "kind", "targetRef", "revision", "at"]
                    .into_iter()
                    .collect()
            }
            CoordinationEvent::DirectorChanged(_) => {
                ["eventId", "userId", "scopeRef", "revision", "at"]
                    .into_iter()
                    .collect()
            }
            CoordinationEvent::CoordinationChanged(_) => {
                ["eventId", "proposalId", "revision", "state", "at"]
                    .into_iter()
                    .collect()
            }
            CoordinationEvent::InvitationChanged(_) => {
                ["eventId", "proposalId", "userId", "revision", "at"]
                    .into_iter()
                    .collect()
            }
        };
        assert_eq!(keys, expected, "事件字段集必须与契约完全一致");
        let raw = serde_json::to_string(&val).unwrap();
        assert!(
            !raw.contains("contentRef") && !raw.contains("\"reason\"") && !raw.contains("\"duty\"")
        );
    }
    assert_eq!(kinds.len(), 4);
    assert_eq!(ids.len(), events.len());

    // 人为塞入未知事件 kind -> events() 拒绝而不是泄漏未知 kind
    env.db.execute("INSERT INTO coordination_event(event_id,kind,payload,created_at) VALUES('ev-bad','UnknownKind','{}',?1)", [NOW]).unwrap();
    assert!(d.events().is_err());
}

#[test]
fn t26_atomic_rollback_on_mid_tx_failure_preserves_old_and_ledger() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let p1 = d
        .propose_coordination(&a, NOW, &propose_req("rb-p1", "pd-tool", None, 0))
        .unwrap()
        .proposal;

    // 1. SaveBot 在事件写入处注入失败 -> 整笔回滚且 requestId 不残留
    let bots_before = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap()
        .bots
        .len();
    env.db.execute_batch("CREATE TRIGGER inj_ev BEFORE INSERT ON coordination_event BEGIN SELECT RAISE(ABORT,'inj'); END;").unwrap();
    let e1 = d
        .save_bot(
            &a,
            NOW,
            &SaveBot {
                request_id: "rb-bot-1".into(),
                bot_id: None,
                expected_revision: 0,
                name: "RB".into(),
                config_ref: "cfg-v1".into(),
            },
        )
        .unwrap_err();
    assert_eq!(e1.code, code::TEMPORARILY_UNAVAILABLE);
    assert_eq!(
        d.read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: None,
                page_ref: None
            }
        )
        .unwrap()
        .bots
        .len(),
        bots_before
    );

    // 2. SetParticipation 注入失败 -> 参与边不落地
    assert!(
        add_participation(&d, &a, "rb-part-1", "User", "u2", "Chat", "C2", 2, true, 0).is_err()
    );
    env.db.execute_batch("DROP TRIGGER inj_ev;").unwrap();

    // 撤掉触发器后同 requestId 可正常重试成功（失败未写去重台账）
    let rb_ok = d
        .save_bot(
            &a,
            NOW,
            &SaveBot {
                request_id: "rb-bot-1".into(),
                bot_id: None,
                expected_revision: 0,
                name: "RB".into(),
                config_ref: "cfg-v1".into(),
            },
        )
        .unwrap();
    assert_eq!(rb_ok.bot.name, "RB");

    // 3. 取代过程中步骤插入失败 -> 旧提议保持 open 原修订、零新提议
    env.db.execute_batch("CREATE TRIGGER inj_step BEFORE INSERT ON coordination_step BEGIN SELECT RAISE(ABORT,'inj-step'); END;").unwrap();
    let e_sup = d
        .propose_coordination(
            &a,
            NOW,
            &propose_req("rb-sup-fail", "pd-tool", Some(&p1.id), 1),
        )
        .unwrap_err();
    assert_eq!(e_sup.code, code::TEMPORARILY_UNAVAILABLE);
    env.db.execute_batch("DROP TRIGGER inj_step;").unwrap();

    let old_p = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: Some(p1.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(old_p.proposals[0].state, PROP_OPEN);
    assert_eq!(old_p.proposals[0].revision, 1);

    // 4. 记忆纠正失败 -> 旧内容与修订保持
    let b = create_bot(&env, &a, "RB记忆", "cfg-v1").bot;
    seed_memory_source(&env, &b.id);
    let m1 = d
        .change_bot_memory(
            &a,
            NOW,
            &ChangeBotMemory {
                request_id: "rb-m1".into(),
                bot_id: b.id.clone(),
                memory_id: None,
                expected_revision: 0,
                operation: "save".into(),
                draft_ref: Some("md-1".into()),
            },
        )
        .unwrap()
        .memory;
    env.db.execute_batch("CREATE TRIGGER inj_memev BEFORE INSERT ON coordination_event BEGIN SELECT RAISE(ABORT,'inj-mem'); END;").unwrap();
    assert!(d
        .change_bot_memory(
            &a,
            NOW,
            &ChangeBotMemory {
                request_id: "rb-m-corr".into(),
                bot_id: b.id.clone(),
                memory_id: Some(m1.id.clone()),
                expected_revision: 1,
                operation: "correct".into(),
                draft_ref: Some("md-2".into()),
            }
        )
        .is_err());
    env.db.execute_batch("DROP TRIGGER inj_memev;").unwrap();
    let m_still = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "memory".into(),
                target_ref: Some(b.id.clone()),
                page_ref: None,
            },
        )
        .unwrap()
        .memories
        .into_iter()
        .find(|m| m.id == m1.id)
        .unwrap();
    assert_eq!(m_still.revision, 1);
    assert_eq!(m_still.content_ref.as_deref(), Some("content-ref-1"));
}

#[test]
fn t27_link_step_run_origins_and_idempotency() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let mut exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));
    exec.insert_run(make_run("run-B2", "u1", "unknown", None));

    let p1 = d
        .propose_coordination(&a, NOW, &propose_req("lk-p1", "pd-tool", None, 0))
        .unwrap();
    assert!(
        d.link_step_run(
            &a,
            NOW,
            &p1.proposal.id,
            &p1.steps[0].id,
            "run-B2",
            &mut exec
        )
        .is_err(),
        "未 selected 不可关联新 Run"
    );
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "lk-sel1".into(),
            proposal_id: p1.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();

    let l1 = d
        .link_step_run(
            &a,
            NOW,
            &p1.proposal.id,
            &p1.steps[0].id,
            "run-B2",
            &mut exec,
        )
        .unwrap();
    assert_eq!(l1.parent_run_id.as_deref(), Some("run-B1"));
    assert_eq!(exec.link_calls.get(), 1);
    assert_eq!(
        exec.runs
            .borrow()
            .get("run-B2")
            .unwrap()
            .parent_run_id
            .as_deref(),
        Some("run-B1")
    );

    let l2 = d
        .link_step_run(
            &a,
            NOW,
            &p1.proposal.id,
            &p1.steps[0].id,
            "run-B2",
            &mut exec,
        )
        .unwrap();
    assert!(l2.replayed);
    assert_eq!(exec.link_calls.get(), 1, "同一步骤重复关联不重复写父关系");

    // 同一 childRunId 不能认领给另一步骤
    env.facts
        .s
        .borrow_mut()
        .proposal_drafts
        .insert("pd-tool-b".into(), base_tool_draft());
    let pb = d
        .propose_coordination(&a, NOW, &propose_req("lk-pb", "pd-tool-b", None, 0))
        .unwrap();
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "lk-selb".into(),
            proposal_id: pb.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    assert_eq!(
        d.link_step_run(
            &a,
            NOW,
            &pb.proposal.id,
            &pb.steps[0].id,
            "run-B2",
            &mut exec
        )
        .unwrap_err()
        .code,
        code::REQUEST_MISMATCH
    );
    assert_eq!(exec.link_calls.get(), 1);

    // 用户流程 / 本地提议无直接父 Run（不虚构发起 Run）
    exec.insert_run(make_run("run-D1", "u1", "accepted", None));
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-flow".into(),
        ProposalDraft {
            origin_kind: "flow".into(),
            origin_ref: "rule:7:tick:3".into(),
            chat_id: None,
            task_id: None,
            ..base_tool_draft()
        },
    );
    let pf = d
        .propose_coordination(&a, NOW, &propose_req("lk-pf", "pd-flow", None, 0))
        .unwrap();
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "lk-sel-f".into(),
            proposal_id: pf.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    let lf = d
        .link_step_run(
            &a,
            NOW,
            &pf.proposal.id,
            &pf.steps[0].id,
            "run-D1",
            &mut exec,
        )
        .unwrap();
    assert_eq!(lf.parent_run_id, None);
    assert_eq!(exec.link_calls.get(), 1);

    // 跨提议传错步骤 -> 拒绝
    assert_eq!(
        d.link_step_run(
            &a,
            NOW,
            &p1.proposal.id,
            &pb.steps[0].id,
            "run-D1",
            &mut exec
        )
        .unwrap_err()
        .code,
        code::TARGET_MISMATCH
    );
}

#[test]
fn t28_link_blocks_unverified_delivery_cycle_and_stale_director() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let mut exec = MockExec::new(&env.db);

    let s0 = base_tool_draft().steps[0].clone();
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-chain".into(),
        ProposalDraft {
            steps: vec![
                StepDraft {
                    key: "s1".into(),
                    target_ref: "target-opencode".into(),
                    ..s0.clone()
                },
                StepDraft {
                    key: "s2".into(),
                    after: vec!["s1".into()],
                    target_ref: "target-opencode".into(),
                    ..s0.clone()
                },
            ],
            ..base_tool_draft()
        },
    );
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));
    exec.insert_run(make_run("run-C1", "u1", "unknown", Some("run-B1")));

    let pc = d
        .propose_coordination(&a, NOW, &propose_req("ch-p", "pd-chain", None, 0))
        .unwrap();
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "ch-sel".into(),
            proposal_id: pc.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    // 先关联 s1 的子 Run？直接测 s2 依赖 s1 交付
    let dep_id = pc.steps[0].id.clone();
    let e1 = d
        .link_step_run(
            &a,
            NOW,
            &pc.proposal.id,
            &pc.steps[1].id,
            "run-C1",
            &mut exec,
        )
        .unwrap_err();
    assert_eq!(e1.code, code::TARGET_MISMATCH, "缺前置交付版本禁推进");
    assert_eq!(exec.link_calls.get(), 0);

    // 只有受理回执（verified=false）不算产物版本
    env.facts.s.borrow_mut().step_deliveries.insert(
        dep_id.clone(),
        StepDeliveryFact {
            delivery_id: "del-1".into(),
            version: "C".into(),
            verified: false,
        },
    );
    assert_eq!(
        d.link_step_run(
            &a,
            NOW,
            &pc.proposal.id,
            &pc.steps[1].id,
            "run-C1",
            &mut exec
        )
        .unwrap_err()
        .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(exec.link_calls.get(), 0);

    env.facts.s.borrow_mut().step_deliveries.insert(
        dep_id,
        StepDeliveryFact {
            delivery_id: "del-1".into(),
            version: "C".into(),
            verified: true,
        },
    );
    let ok = d
        .link_step_run(
            &a,
            NOW,
            &pc.proposal.id,
            &pc.steps[1].id,
            "run-C1",
            &mut exec,
        )
        .unwrap();
    assert_eq!(ok.parent_run_id.as_deref(), Some("run-B1"));

    // 成环拒绝：若 run-B1 链回子尝试 run-C1，则 run-C1 不能作为子再次绑 B1 以外的链？构造直接环：
    exec.insert_run(make_run("run-X", "u1", "unknown", None));
    exec.insert_run(make_run("run-Y", "u1", "accepted", Some("run-X"))); // Y 的父是 X，若 origin_run 是 Y 且子也是 Y? 用 origin run=Y, child=X -> 若 origin run Y 的 parent 已是 X 则成环 X->Y->X
                                                                         // 另起一个 origin_ref 指向 run-Y 的工具提议
    env.facts
        .s
        .borrow_mut()
        .origin_runs
        .insert("tool-Y".into(), "run-Y".into());
    env.facts
        .s
        .borrow_mut()
        .trusted_origins
        .insert(("tool".into(), "tool-Y".into()));
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-cyc".into(),
        ProposalDraft {
            origin_ref: "tool-Y".into(),
            ..base_tool_draft()
        },
    );
    let px = d
        .propose_coordination(&a, NOW, &propose_req("cyc-p", "pd-cyc", None, 0))
        .unwrap();
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "cyc-sel".into(),
            proposal_id: px.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    // 子尝试不能是 run-Y 自己（自指）且若 child=run-X 时 parent=Y 链 Y->X 成环（X 是 child）
    let e_cyc = d
        .link_step_run(
            &a,
            NOW,
            &px.proposal.id,
            &px.steps[0].id,
            "run-X",
            &mut exec,
        )
        .unwrap_err();
    assert_eq!(e_cyc.code, code::TARGET_MISMATCH);
    assert_eq!(exec.runs.borrow().get("run-X").unwrap().parent_run_id, None);

    // Director 提议选后换任 -> 提议已 stale 不可再关联
    let bd = create_bot(&env, &a, "Dir Bot", "cfg-v1").bot;
    let br = create_bot(&env, &a, "Dir Bot2", "cfg-v1").bot;
    let seat = d
        .set_director(
            &a,
            NOW,
            &set_director_req(
                "sd-lk",
                "u1",
                "scope-A",
                0,
                Some(&bd.id),
                Some("2026-12-25T12:00:00Z"),
            ),
        )
        .unwrap()
        .director;
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-dlk".into(),
        ProposalDraft {
            origin_kind: "director".into(),
            origin_ref: "run-C0".into(),
            bot_id: Some(bd.id.clone()),
            config_version: Some(bd.config_version),
            director_revision: Some(seat.revision),
            ..base_tool_draft()
        },
    );
    exec.insert_run(make_run("run-C0", "u1", "accepted", None));
    exec.insert_run(make_run("run-C2", "u1", "unknown", None));
    let pd = d
        .propose_coordination(&a, NOW, &propose_req("d-p", "pd-dlk", None, 0))
        .unwrap();
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "d-sel".into(),
            proposal_id: pd.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    d.set_director(
        &a,
        NOW,
        &set_director_req(
            "sd-lk2",
            "u1",
            "scope-A",
            seat.revision,
            Some(&br.id),
            Some("2026-12-25T12:30:00Z"),
        ),
    )
    .unwrap();
    assert!(d
        .link_step_run(
            &a,
            NOW,
            &pd.proposal.id,
            &pd.steps[0].id,
            "run-C2",
            &mut exec
        )
        .is_err());
}

#[test]
fn t29_return_to_origin_success_replay_and_duplicate_reject() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let mut exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));
    *exec.default_return_state.borrow_mut() = "received".to_string();

    let p = d
        .propose_coordination(&a, NOW, &propose_req("rt-p1", "pd-tool", None, 0))
        .unwrap();
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "rt-sel-link".into(),
            proposal_id: p.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    exec.insert_run(make_run("run-B2", "u1", "succeeded", Some("run-B1")));
    d.link_step_run(&a, NOW, &p.proposal.id, &p.steps[0].id, "run-B2", &mut exec)
        .unwrap();
    let req = return_req("rt-1");
    let r1 = d
        .return_to_origin(&actor_disclose(), NOW, &p.steps[0].id, &req, &mut exec)
        .unwrap();
    assert_eq!(r1.tool_return.state, "received");
    assert_eq!(exec.external_sends.get(), 1);

    let r2 = d
        .return_to_origin(
            &actor_disclose(),
            "2026-12-25T10:05:00Z",
            &p.steps[0].id,
            &req,
            &mut exec,
        )
        .unwrap();
    assert!(r2.replayed);
    assert_eq!(exec.external_sends.get(), 1, "同 requestId 重放不重复交还");

    let r_dup = d
        .return_to_origin(&a, NOW, &p.steps[0].id, &return_req("rt-new-id"), &mut exec)
        .unwrap_err();
    assert_eq!(r_dup.code, code::REQUEST_MISMATCH, "换号重复交还拒绝");
    assert_eq!(exec.external_sends.get(), 1);
}

#[test]
fn t30_return_rejects_wrong_target_scope_version_and_disclose_permission() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let mut exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));
    let p = d
        .propose_coordination(&a, NOW, &propose_req("rtb-p1", "pd-tool", None, 0))
        .unwrap();
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "rtb-sel-link".into(),
            proposal_id: p.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    exec.insert_run(make_run("run-B2", "u1", "succeeded", Some("run-B1")));
    d.link_step_run(&a, NOW, &p.proposal.id, &p.steps[0].id, "run-B2", &mut exec)
        .unwrap();
    let sid = &p.steps[0].id;

    // 错误原 Run
    let mut wrong_run = return_req("rt-w1");
    wrong_run.run_id = "run-OTHER".into();
    assert_eq!(
        d.return_to_origin(&a, NOW, sid, &wrong_run, &mut exec)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );

    // 错误 callId / returnScopeRef 不匹配
    let mut wrong_call = return_req("rt-w2");
    wrong_call.call_id = "call-other".into();
    assert_eq!(
        d.return_to_origin(&a, NOW, sid, &wrong_call, &mut exec)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(
        exec.port_entries.get(),
        0,
        "本地冻结范围拦截在调用 #70 之前"
    );

    // 错版本（交付实为 C）
    let mut wrong_ver = return_req("rt-w3");
    wrong_ver.version = "D".into();
    assert_eq!(
        d.return_to_origin(&a, NOW, sid, &wrong_ver, &mut exec)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );

    // 跨主体不可见 -> hidden 零调用
    let u2 = ActorContext::user("u2");
    assert_eq!(
        d.return_to_origin(&u2, NOW, sid, &return_req("rt-u2"), &mut exec)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    assert_eq!(exec.port_entries.get(), 0);

    // 缺 disclose 权限由 #70 域端口校验拒绝：零外部发送、零本地部分写入
    let no_disclose = a.clone(); // 默认只有 read/write，无 disclose
    let e_nd = d
        .return_to_origin(&no_disclose, NOW, sid, &return_req("rt-nodis"), &mut exec)
        .unwrap_err();
    assert_eq!(e_nd.code, code::NOT_PERMITTED);
    assert_eq!(exec.external_sends.get(), 0);

    // 失败后保旧且未污染本地去重台账：补齐 disclose 后合法交还可成功
    let mut full = a.clone();
    full.permissions = vec!["read".into(), "write".into(), "disclose".into()];
    *exec.default_return_state.borrow_mut() = "received".to_string();
    let ok = d
        .return_to_origin(&full, NOW, sid, &return_req("rt-nodis"), &mut exec)
        .unwrap();
    assert_eq!(ok.tool_return.state, "received");
    assert_eq!(exec.external_sends.get(), 1);

    // 端口返回 Err 时原样透传 canonical 码且本地可换标识重试
    let env2 = Env::new();
    let d2 = env2.domain();
    let mut exec2 = MockExec::new(&env2.db);
    exec2.insert_run(make_run("run-B1", "u1", "accepted", None));
    let p2 = d2
        .propose_coordination(&a, NOW, &propose_req("rtb2-p", "pd-tool", None, 0))
        .unwrap();
    d2.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "rtb2-sel-link".into(),
            proposal_id: p2.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    exec2.insert_run(make_run("run-B2", "u1", "succeeded", Some("run-B1")));
    d2.link_step_run(
        &a,
        NOW,
        &p2.proposal.id,
        &p2.steps[0].id,
        "run-B2",
        &mut exec2,
    )
    .unwrap();
    exec2.return_queue.borrow_mut().push_back(Err(ApiError::new(
        code::AUTHORIZATION_WITHDRAWN,
        "披露许可已撤回",
        None,
        &["仅查看报告"],
    )));
    let e_p = d2
        .return_to_origin(
            &full,
            NOW,
            &p2.steps[0].id,
            &return_req("rt-port-err"),
            &mut exec2,
        )
        .unwrap_err();
    assert_eq!(e_p.code, code::AUTHORIZATION_WITHDRAWN);
    assert_eq!(exec2.external_sends.get(), 0);
    assert!(d2
        .return_to_origin(
            &full,
            NOW,
            &p2.steps[0].id,
            &return_req("rt-after-err"),
            &mut exec2
        )
        .is_ok());
}

#[test]
fn t31_lost_tool_ack_unknown_no_takeover_and_reconcile_only() {
    let env = Env::new();
    let a = env.actor();
    let mut exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));
    exec.insert_run(make_run("run-B2", "u1", "succeeded", None));
    let d = env.domain();

    let p = d
        .propose_coordination(&a, NOW, &propose_req("lost-p", "pd-tool", None, 0))
        .unwrap();
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "lost-sel".into(),
            proposal_id: p.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    let step_id = p.steps[0].id.clone();
    d.link_step_run(&a, NOW, &p.proposal.id, &step_id, "run-B2", &mut exec)
        .unwrap();

    // 原通道交还后丢确认 -> unknown
    let ret = d
        .return_to_origin(
            &actor_disclose(),
            NOW,
            &step_id,
            &return_req("lost-ret-1"),
            &mut exec,
        )
        .unwrap()
        .tool_return;
    assert_eq!(ret.state, "unknown");
    assert_eq!(ret.revision, 1);
    assert_eq!(exec.external_sends.get(), 1);

    // B1 随后结束，重开域（同一 SQLite 连接持久化恢复）
    exec.runs.borrow_mut().get_mut("run-B1").unwrap().state = "succeeded".into();
    let d2 = env.domain();

    // 对同一根委托先写几条接续草稿
    let mut s = env.facts.s.borrow_mut();
    for (rk, kind, oref) in [
        ("pd-fu-r3", "flow", "rule:7:tick:3"),
        ("pd-fu-r4", "flow", "rule:7:tick:4"),
        ("pd-fu-user", "local", "user-act-1"),
    ] {
        s.proposal_drafts.insert(
            rk.into(),
            ProposalDraft {
                origin_kind: kind.into(),
                origin_ref: oref.into(),
                ..base_tool_draft()
            },
        );
        s.trusted_origins.insert((kind.into(), oref.into()));
        s.rules.insert((oref.into(), "deliv-1".into(), "C".into()));
    }
    drop(s);

    // 重放相同规则、换触发号、换 user 触发均不补送、不另派分析、不接管
    for (i, (draft, kind, trig)) in [
        ("pd-fu-r3", "rule", "rule:7:tick:3"),
        ("pd-fu-r4", "rule", "rule:7:tick:4"),
        ("pd-fu-user", "user", "user-act-1"),
    ]
    .into_iter()
    .enumerate()
    {
        let e = d2
            .propose_followup_analysis(
                &a,
                NOW,
                &propose_req(&format!("fu-try-{i}"), draft, None, 0),
                kind,
                trig,
                "deliv-1",
                "C",
                &step_id,
                &exec,
            )
            .unwrap_err();
        assert_eq!(
            e.code,
            code::OUTCOME_UNCERTAIN,
            "unknown 交还必须阻止接续/补送"
        );
    }
    assert_eq!(exec.external_sends.get(), 1, "不新增任何模型/交还发送");
    assert_eq!(exec.runs.borrow().len(), 2, "不新增 Run");

    let assess = d2
        .evaluate_followup(
            &a,
            NOW,
            &step_id,
            "deliv-1",
            "C",
            "rule",
            "rule:7:tick:4",
            &exec,
        )
        .unwrap();
    assert!(
        !assess.allowed
            && assess.unknown_blocked
            && !assess.takeover_allowed
            && !assess.needs_new_run
    );

    let mut full_a = a.clone();
    full_a.permissions = vec![
        "read".into(),
        "write".into(),
        "disclose".into(),
        "external_read".into(),
    ];

    // 1) 缺 external_read -> 拒绝且零查询
    let mut no_er = full_a.clone();
    no_er.permissions.retain(|p| p != "external_read");
    assert_eq!(
        d2.reconcile_tool_return(
            &no_er,
            NOW,
            &ReconcileToolReturn {
                request_id: "q-noer2".into(),
                return_id: ret.id.clone(),
                expected_revision: 1
            },
            &mut exec
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );
    assert_eq!(exec.reconcile_lookups.get(), 0);

    // 2) 缺无副作用核对能力 -> 零查询
    exec.can_query_return.set(false);
    let r_nocap = d2
        .reconcile_tool_return(
            &full_a,
            NOW,
            &ReconcileToolReturn {
                request_id: "q-nocap".into(),
                return_id: ret.id.clone(),
                expected_revision: 1,
            },
            &mut exec,
        )
        .unwrap();
    assert!(!r_nocap.queried && r_nocap.tool_return.state == "unknown");
    assert_eq!(exec.reconcile_lookups.get(), 0);
    exec.can_query_return.set(true);

    // 3) 旧修订核对 -> 零查询
    let r_stale = d2
        .reconcile_tool_return(
            &full_a,
            NOW,
            &ReconcileToolReturn {
                request_id: "q-stale".into(),
                return_id: ret.id.clone(),
                expected_revision: 0,
            },
            &mut exec,
        )
        .unwrap();
    assert!(!r_stale.queried && r_stale.tool_return.revision == 1);
    assert_eq!(exec.reconcile_lookups.get(), 0);

    // 4) 核对 requestId 与交还 requestId 冲突 -> 零查询
    assert_eq!(
        d2.reconcile_tool_return(
            &full_a,
            NOW,
            &ReconcileToolReturn {
                request_id: "lost-ret-1".into(),
                return_id: ret.id.clone(),
                expected_revision: 1
            },
            &mut exec
        )
        .unwrap_err()
        .code,
        code::REQUEST_MISMATCH
    );
    assert_eq!(exec.reconcile_lookups.get(), 0);

    // 5) 错依据证明（routeId 不同）不能改判 received
    let wrong_proof = ToolReturn {
        route_id: "route-OTHER".into(),
        state: "received".into(),
        ..ret.clone()
    };
    exec.reconcile_proofs
        .borrow_mut()
        .push_back(Some(wrong_proof));
    let r_wrong = d2
        .reconcile_tool_return(
            &full_a,
            NOW,
            &ReconcileToolReturn {
                request_id: "q-wrong".into(),
                return_id: ret.id.clone(),
                expected_revision: 1,
            },
            &mut exec,
        )
        .unwrap();
    assert!(
        r_wrong.queried
            && r_wrong.tool_return.state == "unknown"
            && r_wrong.tool_return.revision == 1
    );
    assert_eq!(exec.reconcile_lookups.get(), 1);

    // 6) 完全匹配六项依据的接收证明 -> received 且修订 +1，重放不再查
    let right_proof = ToolReturn {
        state: "received".into(),
        ..ret.clone()
    };
    exec.reconcile_proofs
        .borrow_mut()
        .push_back(Some(right_proof));
    let q_ok = ReconcileToolReturn {
        request_id: "q-match".into(),
        return_id: ret.id.clone(),
        expected_revision: 1,
    };
    let r_ok = d2
        .reconcile_tool_return(&full_a, NOW, &q_ok, &mut exec)
        .unwrap();
    assert!(r_ok.queried && r_ok.tool_return.state == "received" && r_ok.tool_return.revision == 2);
    assert_eq!(exec.reconcile_lookups.get(), 2);

    let r_re = d2
        .reconcile_tool_return(&full_a, NOW, &q_ok, &mut exec)
        .unwrap();
    assert!(r_re.replayed && !r_re.queried);
    assert_eq!(
        exec.reconcile_lookups.get(),
        2,
        "同核对标识重放只读本地结果"
    );

    // N7：本地核对去重命中直接回台账结果，不再进入桥接
    let port_entries_before_re = exec.port_entries.get();
    let mut revoked_er = full_a.clone();
    revoked_er.permissions.retain(|p| p != "external_read");
    let r_local_re = d2
        .reconcile_tool_return(&revoked_er, NOW, &q_ok, &mut exec)
        .unwrap();
    assert!(r_local_re.replayed && !r_local_re.queried);
    assert_eq!(r_local_re.tool_return.state, "received");
    assert_eq!(exec.reconcile_lookups.get(), 2);
    assert_eq!(
        exec.port_entries.get(),
        port_entries_before_re,
        "本地台账重放不进自定义桥接"
    );

    // 本地 read 权限撤掉后重放仍先于台账被拒
    let mut revoked_read = full_a.clone();
    revoked_read.permissions.retain(|p| p != "read");
    let e_no_read = d2
        .reconcile_tool_return(&revoked_read, NOW, &q_ok, &mut exec)
        .unwrap_err();
    assert_eq!(e_no_read.code, code::NOT_PERMITTED);
    assert_eq!(exec.port_entries.get(), port_entries_before_re);

    // 交还已 received 后仍不允许另派分析补送
    assert!(d2
        .propose_followup_analysis(
            &a,
            NOW,
            &propose_req("fu-after-recv", "pd-fu-user", None, 0),
            "user",
            "user-act-1",
            "deliv-1",
            "C",
            &step_id,
            &exec
        )
        .is_err());
    assert_eq!(exec.external_sends.get(), 1);
}

#[test]
fn t32_reconcile_local_visibility_before_port_and_cache() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let mut exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));
    let p = d
        .propose_coordination(&a, NOW, &propose_req("rvis-p", "pd-tool", None, 0))
        .unwrap();
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "rvis-sel-link".into(),
            proposal_id: p.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    exec.insert_run(make_run("run-B2", "u1", "succeeded", Some("run-B1")));
    d.link_step_run(&a, NOW, &p.proposal.id, &p.steps[0].id, "run-B2", &mut exec)
        .unwrap();
    let tr = d
        .return_to_origin(
            &actor_disclose(),
            NOW,
            &p.steps[0].id,
            &return_req("rvis-ret"),
            &mut exec,
        )
        .unwrap()
        .tool_return;

    let mut other = ActorContext::user("u2");
    other.permissions = vec!["read".into(), "external_read".into()];
    let port_before = exec.port_entries.get();
    let e = d
        .reconcile_tool_return(
            &other,
            NOW,
            &ReconcileToolReturn {
                request_id: "q-other".into(),
                return_id: tr.id.clone(),
                expected_revision: 1,
            },
            &mut exec,
        )
        .unwrap_err();
    assert_eq!(e.code, code::NOT_PERMITTED);

    let mut no_read = a.clone();
    no_read.permissions = vec!["external_read".into()];
    assert_eq!(
        d.reconcile_tool_return(
            &no_read,
            NOW,
            &ReconcileToolReturn {
                request_id: "q-nr".into(),
                return_id: tr.id.clone(),
                expected_revision: 1
            },
            &mut exec
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );

    assert_eq!(
        d.reconcile_tool_return(
            &a,
            NOW,
            &ReconcileToolReturn {
                request_id: "q-missing".into(),
                return_id: "ret-does-not-exist".into(),
                expected_revision: 1
            },
            &mut exec
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );
    assert_eq!(
        exec.port_entries.get(),
        port_before,
        "本地不可见时连 #70 端口都不调用"
    );
    assert_eq!(exec.reconcile_lookups.get(), 0);
}

#[test]
fn t33_followup_only_after_end_and_explicit_once() {
    let env = Env::new();
    let a = env.actor();
    let d = env.domain();
    let exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));

    // 原 Run 仍 accepted 且未交还 -> 优先原通道交还，不另起分析
    let p1 = d
        .propose_coordination(&a, NOW, &propose_req("fo-p1", "pd-tool", None, 0))
        .unwrap();
    assert!(d
        .propose_followup_analysis(
            &a,
            NOW,
            &propose_req("fo-early", "pd-tool", None, 0),
            "user",
            "user-act-1",
            "deliv-1",
            "C",
            &p1.steps[0].id,
            &exec
        )
        .is_err());
    assert!(
        !d.evaluate_followup(
            &a,
            NOW,
            &p1.steps[0].id,
            "deliv-1",
            "C",
            "user",
            "user-act-1",
            &exec
        )
        .unwrap()
        .allowed
    );

    // 原 Run 结束后，本人显式操作可另起新运行提议（不派发、无直接父 Run）
    exec.runs.borrow_mut().get_mut("run-B1").unwrap().state = "succeeded".into();
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-b3".into(),
        ProposalDraft {
            origin_kind: "local".into(),
            origin_ref: "user-act-1".into(),
            reason: "用户要求基于报告另起分析".into(),
            ..base_tool_draft()
        },
    );
    let b3 = d
        .propose_followup_analysis(
            &a,
            NOW,
            &propose_req("b3-req", "pd-b3", None, 0),
            "user",
            "user-act-1",
            "deliv-1",
            "C",
            &p1.steps[0].id,
            &exec,
        )
        .unwrap();
    assert_eq!(b3.proposal.origin_kind, "local");
    assert_eq!(b3.proposal.state, PROP_OPEN);
    assert_eq!(exec.external_sends.get(), 0, "仅提议不启动模型");
    assert_eq!(exec.runs.borrow().len(), 1, "不新建执行 Run");

    // 同一触发重放只回已有提议，不新建
    let b3_re = d
        .propose_followup_analysis(
            &a,
            NOW,
            &propose_req("b3-req2", "pd-b3", None, 0),
            "user",
            "user-act-1",
            "deliv-1",
            "C",
            &p1.steps[0].id,
            &exec,
        )
        .unwrap();
    assert!(b3_re.replayed);
    assert_eq!(b3_re.proposal.id, b3.proposal.id);

    // 规则路径：新源步骤 + 已授权规则 -> 建一次，重放同规则同版本幂等，换版本冲突
    let p2 = d
        .propose_coordination(&a, NOW, &propose_req("fo-p2", "pd-tool", None, 0))
        .unwrap();
    let mut rules = env.facts.s.borrow_mut();
    rules
        .rules
        .insert(("rule:7:tick:3".into(), "deliv-1".into(), "C".into()));
    rules.proposal_drafts.insert(
        "pd-rule-b3".into(),
        ProposalDraft {
            origin_kind: "flow".into(),
            origin_ref: "rule:7:tick:3".into(),
            reason: "预授权规则接续分析".into(),
            ..base_tool_draft()
        },
    );
    drop(rules);

    // 触发不同版本先校验 trigger 已绑定版本 -> 冲突
    assert!(d
        .propose_followup_analysis(
            &a,
            NOW,
            &propose_req("rule-bad-ver", "pd-rule-b3", None, 0),
            "rule",
            "rule:7:tick:3",
            "deliv-1",
            "D",
            &p2.steps[0].id,
            &exec
        )
        .is_err());

    let r1 = d
        .propose_followup_analysis(
            &a,
            NOW,
            &propose_req("rule-r1", "pd-rule-b3", None, 0),
            "rule",
            "rule:7:tick:3",
            "deliv-1",
            "C",
            &p2.steps[0].id,
            &exec,
        )
        .unwrap();
    assert_eq!(r1.proposal.origin_kind, "flow");
    let r2 = d
        .propose_followup_analysis(
            &a,
            NOW,
            &propose_req("rule-r2-newreq", "pd-rule-b3", None, 0),
            "rule",
            "rule:7:tick:3",
            "deliv-1",
            "C",
            &p2.steps[0].id,
            &exec,
        )
        .unwrap();
    assert!(
        r2.replayed && r2.proposal.id == r1.proposal.id,
        "相同规则触发重放不补送第二个提议"
    );

    // 原 Run 本身 unknown -> 未知不接管
    exec.insert_run(make_run("run-U", "u1", "unknown", None));
    env.facts
        .s
        .borrow_mut()
        .origin_runs
        .insert("tool-call-U".into(), "run-U".into());
    env.facts
        .s
        .borrow_mut()
        .trusted_origins
        .insert(("tool".into(), "tool-call-U".into()));
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-unk".into(),
        ProposalDraft {
            origin_ref: "tool-call-U".into(),
            ..base_tool_draft()
        },
    );
    let pu = d
        .propose_coordination(&a, NOW, &propose_req("u-p", "pd-unk", None, 0))
        .unwrap();
    let e_u = d
        .propose_followup_analysis(
            &a,
            NOW,
            &propose_req("u-fu", "pd-b3", None, 0),
            "user",
            "user-act-2",
            "deliv-1",
            "C",
            &pu.steps[0].id,
            &exec,
        )
        .unwrap_err();
    assert_eq!(e_u.code, code::OUTCOME_UNCERTAIN, "原尝试未知禁止接管");
}

#[test]
fn t34_deleted_bot_participation_removed_and_cannot_readd() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let b = create_bot(&env, &a, "临时参与 Bot", "cfg-v1").bot;
    add_participation(&d, &a, "db-p1", "Bot", &b.id, "Project", "P1", 7, true, 0).unwrap();
    d.change_bot_state(
        &a,
        NOW,
        &ChangeBotState {
            request_id: "db-dis".into(),
            bot_id: b.id.clone(),
            expected_revision: 1,
            state: BOT_DISABLED.into(),
            impact_ref: None,
        },
    )
    .unwrap();
    let imp = d.preview_bot_impact(&a, NOW, &b.id).unwrap();
    d.change_bot_state(
        &a,
        NOW,
        &ChangeBotState {
            request_id: "db-del".into(),
            bot_id: b.id.clone(),
            expected_revision: 2,
            state: BOT_DELETED.into(),
            impact_ref: Some(imp.impact_ref),
        },
    )
    .unwrap();

    assert!(
        d.project_participation_projection(&a, "P1")
            .unwrap()
            .is_empty(),
        "删除 Bot 的参与边同步解除且不显示孤立成员"
    );
    assert_eq!(
        add_participation(&d, &a, "db-readd", "Bot", &b.id, "Chat", "C1", 4, true, 0)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
}

#[test]
fn t35_impact_revision_unchanged_guard_even_with_current_expected_revision() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let b = create_bot(&env, &a, "影响修订 Bot", "cfg-v1").bot;
    d.change_bot_state(
        &a,
        NOW,
        &ChangeBotState {
            request_id: "ir-dis".into(),
            bot_id: b.id.clone(),
            expected_revision: 1,
            state: BOT_DISABLED.into(),
            impact_ref: None,
        },
    )
    .unwrap();
    let imp = d.preview_bot_impact(&a, NOW, &b.id).unwrap();
    assert_eq!(imp.bot_revision, 2);

    // 预览后改配置 -> bot revision 变 3；即便调用方拿最新 expectedRevision=3，旧 impactRef 仍拒绝
    let edited = d
        .save_bot(
            &a,
            NOW,
            &SaveBot {
                request_id: "ir-cfg".into(),
                bot_id: Some(b.id.clone()),
                expected_revision: 2,
                name: b.name.clone(),
                config_ref: "cfg-v2".into(),
            },
        )
        .unwrap()
        .bot;
    assert_eq!(edited.revision, 3);
    let e = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "ir-del".into(),
                bot_id: b.id.clone(),
                expected_revision: 3,
                state: BOT_DELETED.into(),
                impact_ref: Some(imp.impact_ref),
            },
        )
        .unwrap_err();
    assert_eq!(e.code, code::REVISION_MISMATCH);

    // 重新预览后成功
    let imp2 = d.preview_bot_impact(&a, NOW, &b.id).unwrap();
    assert!(d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "ir-del2".into(),
                bot_id: b.id.clone(),
                expected_revision: 3,
                state: BOT_DELETED.into(),
                impact_ref: Some(imp2.impact_ref),
            }
        )
        .is_ok());
}

#[test]
fn t36_persistence_reopen_and_ddl_namespace_single_connection() {
    let env = Env::new();
    let a = env.actor();
    let b = create_bot(&env, &a, "重开 Bot", "cfg-v1").bot;
    add_participation(
        &env.domain(),
        &a,
        "ro-p1",
        "Bot",
        &b.id,
        "Chat",
        "C1",
        4,
        true,
        0,
    )
    .unwrap();

    // 模拟完全退出重开：新建 domain 实例读同一连接，数据与修订原样恢复，事件不丢
    let d2 = env.domain();
    let bots = d2
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap()
        .bots;
    assert_eq!(bots.len(), 1);
    assert_eq!(bots[0].id, b.id);
    assert!(!d2.events().unwrap().is_empty());

    // 本域所有业务表均为 coordination_ 前缀（无第二数据库文件、无 TaskLink/Run 第二账本）
    let mut st = env
        .db
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")
        .unwrap();
    let names: Vec<String> = st
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert!(names.len() >= 15);
    for name in &names {
        assert!(
            name.starts_with("coordination_"),
            "表 {name} 必须带 coordination_ 前缀供 #74 核对"
        );
    }
}

#[test]
fn t37_director_role_snapshot_staleness_on_config_change_blocks_link() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let mut exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-C0", "u1", "accepted", None));
    exec.insert_run(make_run("run-C1", "u1", "unknown", None));
    let b = create_bot(&env, &a, "Director 配置 Bot", "cfg-v1").bot;
    let seat = d
        .set_director(
            &a,
            NOW,
            &set_director_req(
                "dsc-sd",
                "u1",
                "scope-A",
                0,
                Some(&b.id),
                Some("2026-12-25T12:00:00Z"),
            ),
        )
        .unwrap()
        .director;

    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-dsc".into(),
        ProposalDraft {
            origin_kind: "director".into(),
            origin_ref: "run-C0".into(),
            bot_id: Some(b.id.clone()),
            config_version: Some(b.config_version),
            director_revision: Some(seat.revision),
            ..base_tool_draft()
        },
    );
    let p = d
        .propose_coordination(&a, NOW, &propose_req("dsc-p", "pd-dsc", None, 0))
        .unwrap();
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "dsc-sel".into(),
            proposal_id: p.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();

    // Bot 配置版本变更使基于旧 configVersion 的提议失效
    let b2 = d
        .save_bot(
            &a,
            NOW,
            &SaveBot {
                request_id: "dsc-cfg2".into(),
                bot_id: Some(b.id.clone()),
                expected_revision: 1,
                name: b.name.clone(),
                config_ref: "cfg-v2".into(),
            },
        )
        .unwrap()
        .bot;
    assert_eq!(b2.config_version, 2);
    assert_eq!(
        d.link_step_run(&a, NOW, &p.proposal.id, &p.steps[0].id, "run-C1", &mut exec)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(exec.link_calls.get(), 0);

    // 重新基于新 configVersion 提议但沿用旧 directorRevision 时：若席位未变则允许，若席位换任则拒绝
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-dsc-newcv".into(),
        ProposalDraft {
            origin_kind: "director".into(),
            origin_ref: "run-C0".into(),
            bot_id: Some(b.id.clone()),
            config_version: Some(2),
            director_revision: Some(seat.revision),
            ..base_tool_draft()
        },
    );
    assert!(d
        .propose_coordination(&a, NOW, &propose_req("dsc-p2", "pd-dsc-newcv", None, 0))
        .is_ok());
}

/// Test adapter preserving concise call syntax while production
/// `CoordinationDomain` never stores `&Connection`.
struct TestDom<'d> {
    inner: CoordinationDomain<'d>,
    db: &'d Connection,
}

impl<'d> TestDom<'d> {
    fn set_page_size(&mut self, n: usize) {
        self.inner.set_page_size(n);
    }
    fn set_page_ttl_ms(&mut self, ms: i64) {
        self.inner.set_page_ttl_ms(ms);
    }
    fn events(&self) -> CoordResult<Vec<StoredCoordinationEvent>> {
        self.inner.events(self.db)
    }
    fn cached_memory_count(&self, bot_id: Option<&str>) -> CoordResult<i64> {
        self.inner.cached_memory_count(self.db, bot_id)
    }
    fn save_bot(
        &self,
        actor: &ActorContext,
        now: &str,
        req: &SaveBot,
    ) -> CoordResult<BotSaveResult> {
        self.inner.save_bot(self.db, actor, now, req)
    }
    fn save_team(
        &self,
        actor: &ActorContext,
        now: &str,
        req: &SaveTeam,
    ) -> CoordResult<SaveTeamResult> {
        self.inner.save_team(self.db, actor, now, req)
    }
    fn change_bot_state(
        &self,
        actor: &ActorContext,
        now: &str,
        req: &ChangeBotState,
    ) -> CoordResult<ChangeBotStateResult> {
        self.inner.change_bot_state(self.db, actor, now, req)
    }
    fn set_participation(
        &self,
        actor: &ActorContext,
        now: &str,
        req: &SetParticipation,
    ) -> CoordResult<SetParticipationResult> {
        self.inner.set_participation(self.db, actor, now, req)
    }
    fn project_participation_projection(
        &self,
        actor: &ActorContext,
        project_id: &str,
    ) -> CoordResult<Vec<Participation>> {
        self.inner
            .project_participation_projection(self.db, actor, project_id)
    }
    fn preview_bot_impact(
        &self,
        actor: &ActorContext,
        now: &str,
        bot_id: &str,
    ) -> CoordResult<BotImpactView> {
        self.inner.preview_bot_impact(self.db, actor, now, bot_id)
    }
    fn preview_container_cleanup(
        &self,
        actor: &ActorContext,
        now: &str,
        ck: &str,
        cid: &str,
    ) -> CoordResult<ContainerImpactView> {
        self.inner
            .preview_container_cleanup(self.db, actor, now, ck, cid)
    }
    fn cleanup_deleted_container(
        &self,
        actor: &ActorContext,
        now: &str,
        ck: &str,
        cid: &str,
        impact_ref: &str,
    ) -> CoordResult<usize> {
        self.inner
            .cleanup_deleted_container(self.db, actor, now, ck, cid, impact_ref)
    }
    fn change_bot_memory(
        &self,
        actor: &ActorContext,
        now: &str,
        req: &ChangeBotMemory,
    ) -> CoordResult<ChangeBotMemoryResult> {
        self.inner.change_bot_memory(self.db, actor, now, req)
    }
    fn invalidate_source(&self, now: &str, source_ref: &str) -> CoordResult<usize> {
        self.inner.invalidate_source(self.db, now, source_ref)
    }
    fn populate_memory_cache(
        &self,
        actor: &ActorContext,
        now: &str,
        bot_id: &str,
    ) -> CoordResult<usize> {
        self.inner
            .populate_memory_cache(self.db, actor, now, bot_id)
    }
    fn set_director(
        &self,
        actor: &ActorContext,
        now: &str,
        req: &SetDirector,
    ) -> CoordResult<SetDirectorResult> {
        self.inner.set_director(self.db, actor, now, req)
    }
    fn propose_coordination(
        &self,
        actor: &ActorContext,
        now: &str,
        req: &ProposeCoordination,
    ) -> CoordResult<ProposeCoordinationResult> {
        self.inner.propose_coordination(self.db, actor, now, req)
    }
    fn select_coordination(
        &self,
        actor: &ActorContext,
        now: &str,
        req: &SelectCoordination,
    ) -> CoordResult<SelectCoordinationResult> {
        self.inner.select_coordination(self.db, actor, now, req)
    }
    fn set_invitation(
        &self,
        actor: &ActorContext,
        now: &str,
        req: &SetInvitation,
    ) -> CoordResult<SetInvitationResult> {
        self.inner.set_invitation(self.db, actor, now, req)
    }
    fn record_invitation_prompt(
        &self,
        actor: &ActorContext,
        now: &str,
        proposal_id: &str,
    ) -> CoordResult<DirectorInvitation> {
        self.inner
            .record_invitation_prompt(self.db, actor, now, proposal_id)
    }
    fn read_coordination(
        &self,
        actor: &ActorContext,
        now: &str,
        req: &ReadCoordination,
    ) -> CoordResult<ReadCoordinationResult> {
        self.inner.read_coordination(self.db, actor, now, req)
    }
    fn link_step_run(
        &self,
        actor: &ActorContext,
        now: &str,
        proposal_id: &str,
        step_id: &str,
        child_run_id: &str,
        exec: &mut dyn ExecutionCoordinationPort,
    ) -> CoordResult<StepRunLinkView> {
        self.inner.link_step_run(
            self.db,
            actor,
            now,
            proposal_id,
            step_id,
            child_run_id,
            exec,
        )
    }
    fn return_to_origin(
        &self,
        actor: &ActorContext,
        now: &str,
        step_id: &str,
        req: &ReturnToolResult,
        exec: &mut dyn ExecutionCoordinationPort,
    ) -> CoordResult<StepReturnView> {
        self.inner
            .return_to_origin(self.db, actor, now, step_id, req, exec)
    }
    fn reconcile_tool_return(
        &self,
        actor: &ActorContext,
        now: &str,
        req: &ReconcileToolReturn,
        exec: &mut dyn ExecutionCoordinationPort,
    ) -> CoordResult<ReconcileReturnView> {
        self.inner
            .reconcile_tool_return(self.db, actor, now, req, exec)
    }
    fn evaluate_followup(
        &self,
        actor: &ActorContext,
        now: &str,
        source_step_id: &str,
        delivery_id: &str,
        version: &str,
        trigger_kind: &str,
        trigger_ref: &str,
        exec: &dyn ExecutionCoordinationPort,
    ) -> CoordResult<FollowupAssessment> {
        self.inner.evaluate_followup(
            self.db,
            actor,
            now,
            source_step_id,
            delivery_id,
            version,
            trigger_kind,
            trigger_ref,
            exec,
        )
    }
    fn propose_followup_analysis(
        &self,
        actor: &ActorContext,
        now: &str,
        req: &ProposeCoordination,
        trigger_kind: &str,
        trigger_ref: &str,
        delivery_id: &str,
        version: &str,
        source_step_id: &str,
        exec: &dyn ExecutionCoordinationPort,
    ) -> CoordResult<ProposeCoordinationResult> {
        self.inner.propose_followup_analysis(
            self.db,
            actor,
            now,
            req,
            trigger_kind,
            trigger_ref,
            delivery_id,
            version,
            source_step_id,
            exec,
        )
    }
}

fn link_tool_child(
    d: &TestDom<'_>,
    actor: &ActorContext,
    exec: &mut MockExec<'_>,
    proposal_id: &str,
    step_id: &str,
    child_run_id: &str,
) {
    d.select_coordination(
        actor,
        NOW,
        &SelectCoordination {
            request_id: format!("sel-link-{child_run_id}"),
            proposal_id: proposal_id.to_string(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    exec.insert_run(make_run(child_run_id, "u1", "succeeded", Some("run-B1")));
    d.link_step_run(actor, NOW, proposal_id, step_id, child_run_id, exec)
        .unwrap();
}

#[test]
fn t38_f1_config_view_hides_invisible_bots_and_history_identically_to_missing() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let b = create_bot(&env, &a, "u1 的私有复核 Bot", "cfg-v1").bot;
    let b = d
        .save_bot(
            &a,
            NOW,
            &SaveBot {
                request_id: "f1-b-v2".into(),
                bot_id: Some(b.id.clone()),
                expected_revision: b.revision,
                name: b.name.clone(),
                config_ref: "cfg-v2".into(),
            },
        )
        .unwrap()
        .bot;

    let u2 = ActorContext::user("u2");
    env.facts
        .s
        .borrow_mut()
        .invisible_bots_for
        .entry("u2".into())
        .or_default()
        .insert(b.id.clone());

    // 无 targetRef：列表与配置正文均不包含不可见 Bot
    let list_u2 = d
        .read_coordination(
            &u2,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-B".into(),
                view: "config".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap();
    assert!(list_u2.bots.iter().all(|x| x.id != b.id));
    assert!(list_u2.configs.iter().all(|c| c.bot_id != b.id));

    // 带 targetRef：与不存在 Bot 返回完全同形（code 与 reason 都一致）
    let e_target = d
        .read_coordination(
            &u2,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-B".into(),
                view: "config".into(),
                target_ref: Some(b.id.clone()),
                page_ref: None,
            },
        )
        .unwrap_err();
    let e_missing = d
        .read_coordination(
            &u2,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-B".into(),
                view: "config".into(),
                target_ref: Some("bot-does-not-exist".into()),
                page_ref: None,
            },
        )
        .unwrap_err();
    assert_eq!(e_target.code, code::NOT_PERMITTED);
    assert_eq!(e_target, e_missing);

    // owner 正常读全部历史；撤掉可见性后历史版本同样不可读
    let own_hist = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: Some(b.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(own_hist.configs.len(), 2);

    env.facts
        .s
        .borrow_mut()
        .invisible_bots_for
        .entry("u1".into())
        .or_default()
        .insert(b.id.clone());
    let e_rev = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: Some(b.id.clone()),
                page_ref: None,
            },
        )
        .unwrap_err();
    assert_eq!(e_rev, e_missing);
}

#[test]
fn t39_n8_deleted_bot_metadata_redacted_to_opaque_provenance_only() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let b = create_bot(&env, &a, "秘密显示名XYZ", "cfg-v1").bot;
    d.change_bot_state(
        &a,
        NOW,
        &ChangeBotState {
            request_id: "n8-dis".into(),
            bot_id: b.id.clone(),
            expected_revision: 1,
            state: BOT_DISABLED.into(),
            impact_ref: None,
        },
    )
    .unwrap();
    let imp = d.preview_bot_impact(&a, NOW, &b.id).unwrap();
    d.change_bot_state(
        &a,
        NOW,
        &ChangeBotState {
            request_id: "n8-del".into(),
            bot_id: b.id.clone(),
            expected_revision: 2,
            state: BOT_DELETED.into(),
            impact_ref: Some(imp.impact_ref),
        },
    )
    .unwrap();
    let r = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: Some(b.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(r.bots.len(), 1);
    assert_eq!(r.bots[0].id, b.id);
    assert_eq!(r.bots[0].state, BOT_DELETED);
    assert_eq!(r.bots[0].name, "", "删除 Bot 显示名不返回");
    assert_eq!(r.bots[0].owner_id, "", "删除 Bot owner 元数据不返回");
    assert!(r.configs.is_empty());
    assert!(!serde_json::to_string(&r).unwrap().contains("秘密显示名XYZ"));
}

#[test]
fn t40_f2_return_requires_linked_review_run_origin_run_and_tool_channel() {
    let env = Env::new();
    let d = env.domain();
    let a = actor_disclose();

    // 1. 绑定 T2 却交 T3：即使 returnScope 允许 T3，也在本地拦截且桥接 0 调用
    let p1 = d
        .propose_coordination(&a, NOW, &propose_req("f2-p1", "pd-tool", None, 0))
        .unwrap();
    let mut exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));
    link_tool_child(
        &d,
        &a,
        &mut exec,
        &p1.proposal.id,
        &p1.steps[0].id,
        "run-B2",
    );
    exec.insert_run(make_run("run-T3", "u1", "succeeded", Some("run-B1")));
    env.facts.s.borrow_mut().allowed_returns.push((
        "rs-b1".into(),
        "run-B1".into(),
        "call-1".into(),
        "run-T3".into(),
        "deliv-1".into(),
        "C".into(),
    ));
    let mut req_t3 = return_req("f2-req-t3");
    req_t3.review_run_id = "run-T3".into();
    let e_t3 = d
        .return_to_origin(&a, NOW, &p1.steps[0].id, &req_t3, &mut exec)
        .unwrap_err();
    assert_eq!(e_t3.code, code::TARGET_MISMATCH);
    assert_eq!(exec.port_entries.get(), 0);
    assert_eq!(exec.external_sends.get(), 0);

    // 未预 link 直接交 T2 也拒绝（本提议换一条未 link 的新步骤不可用 -> 用新提议未 link 测）
    let p_unlinked = d
        .propose_coordination(&a, NOW, &propose_req("f2-p-unl", "pd-tool", None, 0))
        .unwrap();
    assert_eq!(
        d.return_to_origin(
            &a,
            NOW,
            &p_unlinked.steps[0].id,
            &return_req("f2-unl"),
            &mut exec
        )
        .unwrap_err()
        .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(exec.port_entries.get(), 0);

    // 2. origin_kind=local 即使绑定 Run 也不走原通道交还
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-local-rt".into(),
        ProposalDraft {
            origin_kind: "local".into(),
            origin_ref: "user-act-1".into(),
            ..base_tool_draft()
        },
    );
    let pl = d
        .propose_coordination(&a, NOW, &propose_req("f2-pl", "pd-local-rt", None, 0))
        .unwrap();
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "f2-pl-sel".into(),
            proposal_id: pl.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    exec.insert_run(make_run("run-L1", "u1", "succeeded", None));
    d.link_step_run(
        &a,
        NOW,
        &pl.proposal.id,
        &pl.steps[0].id,
        "run-L1",
        &mut exec,
    )
    .unwrap();
    let mut req_l = return_req("f2-local");
    req_l.review_run_id = "run-L1".into();
    assert_eq!(
        d.return_to_origin(&a, NOW, &pl.steps[0].id, &req_l, &mut exec)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(exec.port_entries.get(), 0);

    // 3. tool 提议但 origin_run 映射缺失 -> 拒绝且桥接 0 调用
    env.facts.s.borrow_mut().origin_runs.remove("tool-call-B1");
    assert_eq!(
        d.return_to_origin(
            &a,
            NOW,
            &p1.steps[0].id,
            &return_req("f2-no-orig"),
            &mut exec
        )
        .unwrap_err()
        .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(exec.port_entries.get(), 0);
}

#[test]
fn t41_f3_followup_fail_closed_when_origin_run_bridge_returns_none() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-fu-f3".into(),
        ProposalDraft {
            origin_kind: "local".into(),
            origin_ref: "user-act-1".into(),
            ..base_tool_draft()
        },
    );
    let p = d
        .propose_coordination(&a, NOW, &propose_req("f3-p", "pd-tool", None, 0))
        .unwrap();
    let exec = MockExec::new(&env.db);
    // origin_run_id 指向 run-B1，但桥接读不到（run 表为空 -> None）
    let before_count = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap()
        .proposals
        .len();

    let assess = d
        .evaluate_followup(
            &a,
            NOW,
            &p.steps[0].id,
            "deliv-1",
            "C",
            "user",
            "user-act-1",
            &exec,
        )
        .unwrap();
    assert!(
        !assess.allowed
            && assess.unknown_blocked
            && !assess.takeover_allowed
            && !assess.needs_new_run
    );
    let e = d
        .propose_followup_analysis(
            &a,
            NOW,
            &propose_req("f3-try", "pd-fu-f3", None, 0),
            "user",
            "user-act-1",
            "deliv-1",
            "C",
            &p.steps[0].id,
            &exec,
        )
        .unwrap_err();
    assert_eq!(e.code, code::OUTCOME_UNCERTAIN);

    // 对照：读到原 Run 且为 accepted 时仍按等待态阻止（非 None 规则分支）
    let exec2 = MockExec::new(&env.db);
    exec2.insert_run(make_run("run-B1", "u1", "accepted", None));
    let a2 = d
        .evaluate_followup(
            &a,
            NOW,
            &p.steps[0].id,
            "deliv-1",
            "C",
            "user",
            "user-act-1",
            &exec2,
        )
        .unwrap();
    assert!(!a2.allowed && !a2.unknown_blocked);

    // 读到原 Run 已终结才允许提议
    exec2.runs.borrow_mut().get_mut("run-B1").unwrap().state = "succeeded".into();
    let a3 = d
        .evaluate_followup(
            &a,
            NOW,
            &p.steps[0].id,
            "deliv-1",
            "C",
            "user",
            "user-act-1",
            &exec2,
        )
        .unwrap();
    assert!(a3.allowed && a3.needs_new_run);
    let after_count = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap()
        .proposals
        .len();
    assert_eq!(before_count, after_count, "F3 拒绝时未新增任何提议");
}

#[test]
fn t42_f4_return_replay_after_reconcile_uses_current_received_state() {
    let env = Env::new();
    let d = env.domain();
    let a = actor_disclose();
    let mut exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));
    let p = d
        .propose_coordination(&a, NOW, &propose_req("f4-p", "pd-tool", None, 0))
        .unwrap();
    link_tool_child(&d, &a, &mut exec, &p.proposal.id, &p.steps[0].id, "run-B2");

    let req = return_req("f4-ret-req");
    let r1 = d
        .return_to_origin(&a, NOW, &p.steps[0].id, &req, &mut exec)
        .unwrap();
    assert_eq!(r1.tool_return.state, "unknown");
    assert_eq!(r1.tool_return.revision, 1);

    exec.reconcile_proofs
        .borrow_mut()
        .push_back(Some(ToolReturn {
            state: "received".into(),
            ..r1.tool_return.clone()
        }));
    let rec = d
        .reconcile_tool_return(
            &a,
            NOW,
            &ReconcileToolReturn {
                request_id: "f4-q1".into(),
                return_id: r1.tool_return.id.clone(),
                expected_revision: 1,
            },
            &mut exec,
        )
        .unwrap();
    assert_eq!(rec.tool_return.state, "received");
    assert_eq!(rec.tool_return.revision, 2);

    let port_before = exec.port_entries.get();
    let replay = d
        .return_to_origin(&a, "2026-12-25T10:10:00Z", &p.steps[0].id, &req, &mut exec)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.tool_return.state, "received", "不得回退为旧 unknown");
    assert_eq!(replay.tool_return.revision, 2);
    assert_eq!(replay.tool_return.id, r1.tool_return.id);
    assert_eq!(exec.port_entries.get(), port_before, "重放零端口调用");
    assert_eq!(exec.external_sends.get(), 1);
}

#[test]
fn t43_f5_bot_delete_rejects_inflight_runs_until_finished_and_repreview() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let b = create_bot(&env, &a, "在途 Bot", "cfg-v1").bot;
    d.change_bot_state(
        &a,
        NOW,
        &ChangeBotState {
            request_id: "f5-dis".into(),
            bot_id: b.id.clone(),
            expected_revision: 1,
            state: BOT_DISABLED.into(),
            impact_ref: None,
        },
    )
    .unwrap();
    env.facts
        .s
        .borrow_mut()
        .inflight_runs
        .insert(b.id.clone(), vec!["run-still-inflight-1".to_string()]);
    let pv = d.preview_bot_impact(&a, NOW, &b.id).unwrap();
    assert!(!pv.can_delete);
    assert_eq!(pv.inflight_runs, vec!["run-still-inflight-1".to_string()]);
    let e = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "f5-del-try".into(),
                bot_id: b.id.clone(),
                expected_revision: pv.bot_revision,
                state: BOT_DELETED.into(),
                impact_ref: Some(pv.impact_ref.clone()),
            },
        )
        .unwrap_err();
    assert_eq!(e.code, code::WRITE_LOCK_HELD);
    assert_eq!(
        d.preview_bot_impact(&a, NOW, &b.id).unwrap().state,
        BOT_DISABLED
    );

    // 在途结束后重新预览方可删除
    {
        let mut s = env.facts.s.borrow_mut();
        let runs = s.inflight_runs.remove(&b.id).unwrap();
        s.finished_runs.insert(b.id.clone(), runs);
    }
    assert_eq!(
        d.change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "f5-del-old-imp".into(),
                bot_id: b.id.clone(),
                expected_revision: pv.bot_revision,
                state: BOT_DELETED.into(),
                impact_ref: Some(pv.impact_ref.clone()),
            },
        )
        .unwrap_err()
        .code,
        code::REVISION_MISMATCH
    );
    let pv2 = d.preview_bot_impact(&a, NOW, &b.id).unwrap();
    assert!(pv2.can_delete);
    let done = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "f5-del-ok".into(),
                bot_id: b.id.clone(),
                expected_revision: pv2.bot_revision,
                state: BOT_DELETED.into(),
                impact_ref: Some(pv2.impact_ref),
            },
        )
        .unwrap();
    assert_eq!(done.bot.state, BOT_DELETED);
}

#[test]
fn t44_f7_memory_draft_bound_to_bot_id_rejects_cross_bot_and_blank_binding() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let b1 = create_bot(&env, &a, "Bot M1", "cfg-v1").bot;
    let b2 = create_bot(&env, &a, "Bot M2", "cfg-v1").bot;
    seed_memory_source(&env, &b2.id);
    env.facts.s.borrow_mut().sources.insert(
        ("src-C@v1".into(), "scope-A".into()),
        SourceAccess {
            readable: true,
            versioned: true,
            revoked: false,
        },
    );

    // 为 b1 签发的草稿用于 b2 -> 拒绝且不写库
    env.facts.s.borrow_mut().memory_drafts.insert(
        "md-for-b1".into(),
        MemoryDraft {
            bot_id: b1.id.clone(),
            ..memory_draft(&b1.id, "2026-12-25T12:00:00Z")
        },
    );
    let e_cross = d
        .change_bot_memory(
            &a,
            NOW,
            &ChangeBotMemory {
                request_id: "f7-cross".into(),
                bot_id: b2.id.clone(),
                memory_id: None,
                expected_revision: 0,
                operation: "save".into(),
                draft_ref: Some("md-for-b1".into()),
            },
        )
        .unwrap_err();
    assert_eq!(e_cross.code, code::TARGET_MISMATCH);
    assert!(d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "memory".into(),
                target_ref: Some(b2.id.clone()),
                page_ref: None,
            },
        )
        .unwrap()
        .memories
        .is_empty());

    // bot_id 空绑定同样拒绝
    env.facts.s.borrow_mut().memory_drafts.insert(
        "md-blank-bot".into(),
        memory_draft("", "2026-12-25T12:00:00Z"),
    );
    assert_eq!(
        d.change_bot_memory(
            &a,
            NOW,
            &ChangeBotMemory {
                request_id: "f7-blank".into(),
                bot_id: b2.id.clone(),
                memory_id: None,
                expected_revision: 0,
                operation: "save".into(),
                draft_ref: Some("md-blank-bot".into()),
            },
        )
        .unwrap_err()
        .code,
        code::TARGET_MISMATCH
    );

    // 正向对照：b2 自身绑定草稿成功；b2 已存记忆也不能用 b1 草稿 correct
    let own = d
        .change_bot_memory(
            &a,
            NOW,
            &ChangeBotMemory {
                request_id: "f7-own".into(),
                bot_id: b2.id.clone(),
                memory_id: None,
                expected_revision: 0,
                operation: "save".into(),
                draft_ref: Some("md-1".into()),
            },
        )
        .unwrap()
        .memory;
    assert_eq!(own.bot_id, b2.id);
    assert_eq!(
        d.change_bot_memory(
            &a,
            NOW,
            &ChangeBotMemory {
                request_id: "f7-corr-cross".into(),
                bot_id: b2.id.clone(),
                memory_id: Some(own.id.clone()),
                expected_revision: own.revision,
                operation: "correct".into(),
                draft_ref: Some("md-for-b1".into()),
            },
        )
        .unwrap_err()
        .code,
        code::TARGET_MISMATCH
    );
}

#[test]
fn t45_n7_reconcile_local_ledger_replay_never_enters_bridge() {
    let env = Env::new();
    let d = env.domain();
    let a = actor_disclose();
    let mut exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));
    let p = d
        .propose_coordination(&a, NOW, &propose_req("n7-p", "pd-tool", None, 0))
        .unwrap();
    link_tool_child(&d, &a, &mut exec, &p.proposal.id, &p.steps[0].id, "run-B2");
    let tr = d
        .return_to_origin(&a, NOW, &p.steps[0].id, &return_req("n7-ret"), &mut exec)
        .unwrap()
        .tool_return;

    let q = ReconcileToolReturn {
        request_id: "n7-q".into(),
        return_id: tr.id.clone(),
        expected_revision: tr.revision,
    };
    let r1 = d.reconcile_tool_return(&a, NOW, &q, &mut exec).unwrap();
    assert!(!r1.replayed && r1.queried);
    assert_eq!(exec.reconcile_lookups.get(), 1);
    let entries_after_first = exec.port_entries.get();

    let r2 = d.reconcile_tool_return(&a, NOW, &q, &mut exec).unwrap();
    assert!(r2.replayed && !r2.queried);
    assert_eq!(r2.tool_return.revision, r1.tool_return.revision);
    assert_eq!(exec.reconcile_lookups.get(), 1);
    assert_eq!(
        exec.port_entries.get(),
        entries_after_first,
        "重放完全不再进入桥接"
    );
}

#[test]
fn t46_m5_cross_step_same_run_and_call_tuple_cannot_return_twice() {
    let env = Env::new();
    let d = env.domain();
    let a = actor_disclose();
    let s0 = base_tool_draft().steps[0].clone();
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-two-steps".into(),
        ProposalDraft {
            steps: vec![
                StepDraft {
                    key: "s1".into(),
                    ..s0.clone()
                },
                StepDraft {
                    key: "s2".into(),
                    ..s0.clone()
                },
            ],
            ..base_tool_draft()
        },
    );
    env.facts.s.borrow_mut().allowed_returns.push((
        "rs-b1".into(),
        "run-B1".into(),
        "call-1".into(),
        "run-B2b".into(),
        "deliv-1".into(),
        "C".into(),
    ));
    let mut exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));

    let p = d
        .propose_coordination(&a, NOW, &propose_req("m5-p", "pd-two-steps", None, 0))
        .unwrap();
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "m5-sel".into(),
            proposal_id: p.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    exec.insert_run(make_run("run-B2", "u1", "succeeded", Some("run-B1")));
    exec.insert_run(make_run("run-B2b", "u1", "succeeded", Some("run-B1")));
    d.link_step_run(&a, NOW, &p.proposal.id, &p.steps[0].id, "run-B2", &mut exec)
        .unwrap();
    d.link_step_run(
        &a,
        NOW,
        &p.proposal.id,
        &p.steps[1].id,
        "run-B2b",
        &mut exec,
    )
    .unwrap();

    let r1 = d
        .return_to_origin(&a, NOW, &p.steps[0].id, &return_req("m5-ret-1"), &mut exec)
        .unwrap();
    assert!(matches!(
        r1.tool_return.state.as_str(),
        "unknown" | "received"
    ));
    assert_eq!(exec.external_sends.get(), 1);
    let port_after_1 = exec.port_entries.get();

    // 不同步骤 + 新 requestId + 相同 (runId, callId)，但 reviewRunId 是该步骤已绑定的另一个 Run
    let mut req2 = return_req("m5-ret-2-new-key");
    req2.review_run_id = "run-B2b".into();
    let e2 = d
        .return_to_origin(&a, NOW, &p.steps[1].id, &req2, &mut exec)
        .unwrap_err();
    assert_eq!(
        e2.code,
        code::REQUEST_MISMATCH,
        "全局 (runId, callId) 去重拦截跨步骤重复交还"
    );
    assert_eq!(exec.port_entries.get(), port_after_1, "桥接零调用");
    assert_eq!(exec.external_sends.get(), 1);
}

#[test]
fn t47_m6_deleted_bot_cannot_change_state_to_disabled_directly() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let b = create_bot(&env, &a, "终态 Bot", "cfg-v1").bot;
    d.change_bot_state(
        &a,
        NOW,
        &ChangeBotState {
            request_id: "m6-dis".into(),
            bot_id: b.id.clone(),
            expected_revision: 1,
            state: BOT_DISABLED.into(),
            impact_ref: None,
        },
    )
    .unwrap();
    let imp = d.preview_bot_impact(&a, NOW, &b.id).unwrap();
    let del = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "m6-del".into(),
                bot_id: b.id.clone(),
                expected_revision: 2,
                state: BOT_DELETED.into(),
                impact_ref: Some(imp.impact_ref),
            },
        )
        .unwrap()
        .bot;
    assert_eq!(del.state, BOT_DELETED);

    let ev_before = d.events().unwrap().len();
    let e = d
        .change_bot_state(
            &a,
            NOW,
            &ChangeBotState {
                request_id: "m6-to-disabled".into(),
                bot_id: b.id.clone(),
                expected_revision: del.revision,
                state: BOT_DISABLED.into(),
                impact_ref: None,
            },
        )
        .unwrap_err();
    assert_eq!(e.code, code::INVALID);
    assert_eq!(d.events().unwrap().len(), ev_before);
    assert_eq!(
        d.preview_bot_impact(&a, NOW, &b.id).unwrap().state,
        BOT_DELETED,
        "删除态绝不变成 disabled"
    );
}

#[test]
fn t48_m9_bot_actor_cannot_use_user_followup_trigger() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "succeeded", None));
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-m9-user".into(),
        ProposalDraft {
            origin_kind: "local".into(),
            origin_ref: "user-act-1".into(),
            ..base_tool_draft()
        },
    );
    let p = d
        .propose_coordination(&a, NOW, &propose_req("m9-p", "pd-tool", None, 0))
        .unwrap();

    let mut bot_actor = a.clone();
    bot_actor.actor_kind = "bot".into();
    bot_actor.permissions = vec!["read".into(), "write".into()];
    let before = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap()
        .proposals
        .len();

    let assess = d
        .evaluate_followup(
            &bot_actor,
            NOW,
            &p.steps[0].id,
            "deliv-1",
            "C",
            "user",
            "user-act-1",
            &exec,
        )
        .unwrap();
    assert!(!assess.allowed, "非人类 actor 不能使用 user 触发接续");
    let e = d
        .propose_followup_analysis(
            &bot_actor,
            NOW,
            &propose_req("m9-bot-fu", "pd-m9-user", None, 0),
            "user",
            "user-act-1",
            "deliv-1",
            "C",
            &p.steps[0].id,
            &exec,
        )
        .unwrap_err();
    assert_eq!(e.code, code::NOT_PERMITTED);

    let after = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap()
        .proposals
        .len();
    assert_eq!(before, after);
}

#[test]
fn t49_n1_proposal_object_visibility_and_step_input_refs_trimmed_in_view() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    env.facts.s.borrow_mut().inputs.insert(
        "ref-C2@v1".into(),
        InputRefFact {
            version: "C".into(),
            readable: true,
            revoked: false,
        },
    );
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-2inputs".into(),
        ProposalDraft {
            steps: vec![StepDraft {
                input_refs: vec!["ref-C@v1".into(), "ref-C2@v1".into()],
                ..base_tool_draft().steps[0].clone()
            }],
            ..base_tool_draft()
        },
    );
    let p = d
        .propose_coordination(&a, NOW, &propose_req("n1-p", "pd-2inputs", None, 0))
        .unwrap();
    let step_id = p.steps[0].id.clone();
    assert_eq!(p.steps[0].input_refs.len(), 2);

    // input_ref 撤读 -> 视图裁剪 input_refs 并给 gap，库内原记录不改
    env.facts
        .s
        .borrow_mut()
        .inputs
        .get_mut("ref-C2@v1")
        .unwrap()
        .readable = false;
    let r = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: Some(p.proposal.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(r.steps[0].input_refs, vec!["ref-C@v1".to_string()]);
    assert!(r.gaps.contains(&"input-refs-trimmed".to_string()));
    assert_eq!(
        super::store::step(&env.db, &step_id)
            .unwrap()
            .unwrap()
            .step
            .input_refs
            .len(),
        2
    );

    // 提议对象可见性关闭（User 可见与 scope 可读仍真）-> proposals 视图不再返回该提议
    env.facts
        .s
        .borrow_mut()
        .invisible_proposals_for
        .entry("u1".into())
        .or_default()
        .insert(p.proposal.id.clone());
    assert!(env.facts.object_visible(&a, "User", "u1"));
    assert!(env.facts.can_read_scope(&a, "scope-A"));
    let r_hidden = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: Some(p.proposal.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert!(r_hidden.proposals.is_empty());
}

#[test]
fn t50_n2_project_participation_projection_requires_can_read_scope() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    add_participation(&d, &a, "n2-p1", "User", "u2", "Project", "P1", 7, true, 0).unwrap();
    assert_eq!(
        d.project_participation_projection(&a, "P1").unwrap().len(),
        1
    );

    // in_scope("Project", "P1", "P1") 在 mock 中为真，但 can_read_scope 撤销后必须拒绝
    assert!(env.facts.in_scope("Project", "P1", "P1"));
    env.facts.s.borrow_mut().read_scopes.remove("P1");
    assert_eq!(
        d.project_participation_projection(&a, "P1")
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
}

#[test]
fn t51_n4_initial_vacant_director_to_vacant_writes_no_row_and_no_event() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    let ev_before = d.events().unwrap().len();
    let req = set_director_req("n4-init", "u1", "scope-A", 0, None, None);
    let r1 = d.set_director(&a, NOW, &req).unwrap();
    assert_eq!(r1.director.revision, 0);
    assert!(r1.director.bot_id.is_none() && r1.director.expires_at.is_none());
    assert!(r1.affected_proposals.is_empty());
    assert_eq!(
        d.events().unwrap().len(),
        ev_before,
        "空缺→空缺不发 DirectorChanged"
    );
    let dir_view = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "director".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap();
    assert!(dir_view.directors.is_empty(), "空缺→空缺不落 director 行");

    let r2 = d.set_director(&a, "2026-12-25T10:02:00Z", &req).unwrap();
    assert!(r2.replayed && r2.director.revision == 0);
    let r3 = d
        .set_director(
            &a,
            NOW,
            &set_director_req("n4-init-2", "u1", "scope-A", 0, None, None),
        )
        .unwrap();
    assert_eq!(r3.director.revision, 0);

    // 之后正常任命仍从 revision 1 建席位
    let b = create_bot(&env, &a, "后任命 Bot", "cfg-v1").bot;
    let seat = d
        .set_director(
            &a,
            NOW,
            &set_director_req(
                "n4-appt",
                "u1",
                "scope-A",
                0,
                Some(&b.id),
                Some("2026-12-25T12:00:00Z"),
            ),
        )
        .unwrap()
        .director;
    assert_eq!(seat.revision, 1);
}

#[test]
fn t52_n5_cursor_is_server_side_random_token_and_cannot_forge_expiry_or_fields() {
    let env = Env::new();
    let mut d = env.domain();
    d.set_page_size(1);
    let a = env.actor();
    create_bot(&env, &a, "游标 Bot 1", "cfg-v1");
    create_bot(&env, &a, "游标 Bot 2", "cfg-v1");

    let p1 = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap();
    let token = p1.next_page_ref.clone().unwrap();
    assert!(
        token.starts_with("pc1-") && token.len() == 36,
        "随机 token 而非客户端可编码 JSON: {token}"
    );

    // 改 token 任意字符 -> 查无此游标 -> revision_mismatch 重读
    let mut forged = token.clone();
    let last = forged.pop().unwrap();
    forged.push(if last == 'a' { 'b' } else { 'a' });
    assert_eq!(
        d.read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: None,
                page_ref: Some(forged),
            },
        )
        .unwrap_err()
        .code,
        code::REVISION_MISMATCH
    );

    // 即使绕过 token 猜中/伪造一行过期游标，服务端 expires_ms 与 scope 条件仍强制核对
    env.db.execute(
        "INSERT INTO coordination_page_cursor(token,view,scope_ref,target_ref,watermark_seq,last_ms,last_key,expires_ms) VALUES('pc1-forged-expired','config','scope-A',NULL,999,999,'x',0)",
        [],
    ).unwrap();
    assert_eq!(
        d.read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: None,
                page_ref: Some("pc1-forged-expired".into()),
            },
        )
        .unwrap_err()
        .code,
        code::REVISION_MISMATCH
    );

    // 原合法 token 正常翻页
    let p2 = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "config".into(),
                target_ref: None,
                page_ref: Some(token),
            },
        )
        .unwrap();
    assert_eq!(p2.bots.len(), 1);
}

/// Pure safe Rust bridge proof: a bridge holding `&mut FakeCore` mutates the
/// SAME `Connection` in its own transactions between `precheck` and `commit`.
/// `CoordinationDomain` stores no connection reference and precheck returns an
/// owned plan, so no `&core.db` borrow overlaps `&mut core` (pure safe Rust).
struct CoreLike {
    db: Connection,
    sends: usize,
    runs: HashMap<String, Run>,
}

struct CoreLikeBridge<'a> {
    core: &'a mut CoreLike,
}

impl ExecutionCoordinationPort for CoreLikeBridge<'_> {
    fn run(&self, run_id: &str) -> Option<Run> {
        self.core.runs.get(run_id).cloned()
    }

    fn link_run_origin(&mut self, child_run_id: &str, parent_run_id: &str) -> CoordResult<()> {
        let tx = self.core.db.unchecked_transaction().map_err(db_err)?;
        tx.execute(
            "CREATE TABLE IF NOT EXISTS bridge_links(child TEXT PRIMARY KEY, parent TEXT)",
            [],
        )
        .map_err(db_err)?;
        tx.execute(
            "INSERT INTO bridge_links VALUES(?1,?2)",
            rusqlite::params![child_run_id, parent_run_id],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        Ok(())
    }

    fn return_tool_result(
        &mut self,
        _actor: &ActorContext,
        _now: &str,
        req: &ReturnToolResult,
    ) -> CoordResult<ToolReturn> {
        let tx = self.core.db.unchecked_transaction().map_err(db_err)?;
        tx.execute(
            "CREATE TABLE IF NOT EXISTS bridge_sends(id INTEGER PRIMARY KEY)",
            [],
        )
        .map_err(db_err)?;
        tx.execute("INSERT INTO bridge_sends DEFAULT VALUES", [])
            .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        self.core.sends += 1;
        Ok(ToolReturn {
            id: format!("core-ret-{}", self.core.sends),
            run_id: req.run_id.clone(),
            call_id: req.call_id.clone(),
            review_run_id: req.review_run_id.clone(),
            delivery_id: req.delivery_id.clone(),
            version: req.version.clone(),
            route_id: "route-1".to_string(),
            revision: 1,
            state: "received".to_string(),
        })
    }

    fn reconcile_tool_return(
        &mut self,
        _actor: &ActorContext,
        _now: &str,
        _req: &ReconcileToolReturn,
    ) -> CoordResult<ReturnReconcileOutcome> {
        Err(ApiError::new(
            code::CAPABILITY_MISSING,
            "本测试不用核对",
            None,
            &[],
        ))
    }
}

#[test]
fn t53_f6_pure_safe_rust_bridge_with_mut_core_handle_no_borrow_overlap() {
    let mut core = CoreLike {
        db: Connection::open_in_memory().unwrap(),
        sends: 0,
        runs: HashMap::new(),
    };
    init(&core.db).unwrap();
    core.runs
        .insert("run-B1".into(), make_run("run-B1", "u1", "accepted", None));

    let facts = MockFacts::new();
    facts.seed_standard();
    let dom = CoordinationDomain::new(&facts);
    let actor = actor_disclose();

    let b = dom
        .save_bot(
            &core.db,
            &actor,
            NOW,
            &SaveBot {
                request_id: "sfb-bot".into(),
                bot_id: None,
                expected_revision: 0,
                name: "Safe Bot".into(),
                config_ref: "cfg-v1".into(),
            },
        )
        .unwrap()
        .bot;
    let p = dom
        .propose_coordination(
            &core.db,
            &actor,
            NOW,
            &propose_req("sfb-p", "pd-tool", None, 0),
        )
        .unwrap();
    dom.select_coordination(
        &core.db,
        &actor,
        NOW,
        &SelectCoordination {
            request_id: "sfb-sel".into(),
            proposal_id: p.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    let _ = b;

    // 1. link 三段式：precheck 只用 &MockExec 做只读 run 检查，apply_bridge 阶段才创建 &mut core 桥接
    core.runs.insert(
        "run-B2".into(),
        make_run("run-B2", "u1", "succeeded", Some("run-B1")),
    );
    let mock_read = MockExec::new(&core.db);
    mock_read.insert_run(core.runs.get("run-B1").unwrap().clone());
    mock_read.insert_run(core.runs.get("run-B2").unwrap().clone());
    let lplan = dom
        .link_step_run_precheck(
            &core.db,
            &actor,
            NOW,
            &p.proposal.id,
            &p.steps[0].id,
            "run-B2",
            &mock_read,
        )
        .unwrap();
    {
        let mut bridge = CoreLikeBridge { core: &mut core };
        lplan.apply_bridge(&mut bridge).unwrap();
    }
    dom.link_step_run_commit(&core.db, &actor, NOW, &lplan)
        .unwrap();

    // 2. return 三段式：precheck 完全无 exec 参数 -> 返回拥有所有权的计划 -> 桥接独占 &mut core -> commit 再借 &core.db
    let req = return_req("sfb-ret-1");
    let rplan = match dom
        .return_to_origin_precheck(&core.db, &actor, NOW, &p.steps[0].id, &req)
        .unwrap()
    {
        ReturnOriginPlan::Ready(r) => r,
        ReturnOriginPlan::Replay(_) => panic!("首次交还不应重放"),
    };
    let tr = {
        let mut bridge = CoreLikeBridge { core: &mut core };
        rplan.run_bridge(&actor, NOW, &mut bridge).unwrap()
    };
    let view = dom
        .return_to_origin_commit(&core.db, &actor, NOW, &rplan, &tr)
        .unwrap();
    assert_eq!(view.tool_return.state, "received");
    assert_eq!(core.sends, 1);
    let bridge_rows: i64 = core
        .db
        .query_row("SELECT COUNT(*) FROM bridge_sends", [], |r| r.get(0))
        .unwrap();
    assert_eq!(bridge_rows, 1);
    let link_rows: i64 = core
        .db
        .query_row("SELECT COUNT(*) FROM bridge_links", [], |r| r.get(0))
        .unwrap();
    assert_eq!(link_rows, 1);
}

#[test]
fn t54_f8a_link_plan_fields_private_commit_validates_step_and_principal() {
    let env = Env::new();
    let dom = CoordinationDomain::new(&env.facts);
    let a = env.actor();
    let d = env.domain();

    // 真实 precheck 计划只读 getter 可用
    let exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));
    exec.insert_run(make_run("run-B2", "u1", "succeeded", Some("run-B1")));
    let p = d
        .propose_coordination(&a, NOW, &propose_req("f8a-p", "pd-tool", None, 0))
        .unwrap();
    d.select_coordination(
        &a,
        NOW,
        &SelectCoordination {
            request_id: "f8a-sel".into(),
            proposal_id: p.proposal.id.clone(),
            expected_revision: 1,
            choice: "select".into(),
        },
    )
    .unwrap();
    let plan = dom
        .link_step_run_precheck(
            &env.db,
            &a,
            NOW,
            &p.proposal.id,
            &p.steps[0].id,
            "run-B2",
            &exec,
        )
        .unwrap();
    assert_eq!(plan.proposal_id(), p.proposal.id);
    assert_eq!(plan.step_id(), p.steps[0].id);
    assert_eq!(plan.child_run_id(), "run-B2");
    assert_eq!(plan.parent_run_id(), Some("run-B1"));

    // 内部构造不存在步骤计划 -> commit 拒绝且 0 行写入
    let forged_nonexistent = LinkStepRunPlan {
        proposal_id: p.proposal.id.clone(),
        step_id: "step-does-not-exist".into(),
        child_run_id: "run-ghost-1".into(),
        parent_run_id: Some("run-B1".into()),
        already_linked: false,
        principal_key: principal_key(&a),
    };
    assert_eq!(
        dom.link_step_run_commit(&env.db, &a, NOW, &forged_nonexistent)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );

    // 内部构造步骤属于其他提议（proposal_id 不匹配）-> commit 拒绝且 0 行写入
    let other_p = d
        .propose_coordination(&a, NOW, &propose_req("f8a-p2", "pd-tool", None, 0))
        .unwrap();
    let mismatched = LinkStepRunPlan {
        proposal_id: other_p.proposal.id.clone(),
        step_id: p.steps[0].id.clone(),
        child_run_id: "run-ghost-2".into(),
        parent_run_id: Some("run-B1".into()),
        already_linked: false,
        principal_key: principal_key(&a),
    };
    assert_eq!(
        dom.link_step_run_commit(&env.db, &a, NOW, &mismatched)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert!(super::store::step_run(&env.db, "run-ghost-1")
        .unwrap()
        .is_none());
    assert!(super::store::step_run(&env.db, "run-ghost-2")
        .unwrap()
        .is_none());

    // 换主体提交计划拒绝
    let other_actor = ActorContext::user("u2");
    let valid_for_other_principal = LinkStepRunPlan {
        proposal_id: plan.proposal_id.clone(),
        step_id: plan.step_id.clone(),
        child_run_id: "run-B2".into(),
        parent_run_id: plan.parent_run_id.clone(),
        already_linked: false,
        principal_key: plan.principal_key.clone(),
    };
    assert_eq!(
        dom.link_step_run_commit(&env.db, &other_actor, NOW, &valid_for_other_principal)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    assert!(super::store::step_run(&env.db, "run-B2").unwrap().is_none());

    // 原主体正常提交成功且 CAS 重放幂等
    dom.link_step_run_commit(&env.db, &a, NOW, &plan).unwrap();
    assert!(
        dom.link_step_run_commit(&env.db, &a, NOW, &plan)
            .unwrap()
            .replayed
    );
}

#[test]
fn t55_f8b_return_ready_freezes_req_and_principal_no_swap_or_poison() {
    let env = Env::new();
    let dom = CoordinationDomain::new(&env.facts);
    let a = actor_disclose();
    let mut exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));
    let d = env.domain();
    let p = d
        .propose_coordination(&a, NOW, &propose_req("f8b-p", "pd-tool", None, 0))
        .unwrap();
    link_tool_child(&d, &a, &mut exec, &p.proposal.id, &p.steps[0].id, "run-B2");

    let req_a = return_req("f8b-req-a");
    let ready = match dom
        .return_to_origin_precheck(&env.db, &a, NOW, &p.steps[0].id, &req_a)
        .unwrap()
    {
        ReturnOriginPlan::Ready(r) => r,
        ReturnOriginPlan::Replay(_) => panic!("first precheck should be Ready"),
    };
    assert_eq!(ready.request_id(), "f8b-req-a");
    assert_eq!(ready.step_id(), p.steps[0].id);

    // 预检后换主体调 run_bridge：桥接 0 调用
    let mut other_actor = a.clone();
    other_actor.account_id = "acct-other".into();
    assert_eq!(
        ready
            .run_bridge(&other_actor, NOW, &mut exec)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    assert_eq!(exec.port_entries.get(), 0);
    assert_eq!(exec.external_sends.get(), 0);

    // 伪造桥接返回五元组不符 -> run_bridge 与 commit 均在写库前拒绝
    let forged_tr = ToolReturn {
        id: "forged-tr".into(),
        run_id: req_a.run_id.clone(),
        call_id: req_a.call_id.clone(),
        review_run_id: "run-B2".into(),
        delivery_id: "delivery-other".into(),
        version: "D".into(),
        route_id: "route-1".into(),
        revision: 1,
        state: "received".into(),
    };
    assert_eq!(
        dom.return_to_origin_commit(&env.db, &a, NOW, &ready, &forged_tr)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert!(super::store::request(&env.db, "f8b-req-a")
        .unwrap()
        .is_none());
    assert!(super::store::return_by_step(&env.db, &p.steps[0].id)
        .unwrap()
        .is_none());

    // 换主体 commit 同样 0 写入拒绝
    assert_eq!(
        dom.return_to_origin_commit(&env.db, &other_actor, NOW, &ready, &forged_tr)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );

    // 正常 run_bridge（无外部 req 参数）-> commit -> 原 req_a 参数 precheck 重放成功
    exec.return_queue.borrow_mut().push_back(Ok(ToolReturn {
        id: "tr-ok-a".into(),
        run_id: req_a.run_id.clone(),
        call_id: req_a.call_id.clone(),
        review_run_id: req_a.review_run_id.clone(),
        delivery_id: req_a.delivery_id.clone(),
        version: req_a.version.clone(),
        route_id: "route-1".into(),
        revision: 1,
        state: "received".into(),
    }));
    let tr_ok = ready.run_bridge(&a, NOW, &mut exec).unwrap();
    let committed = dom
        .return_to_origin_commit(&env.db, &a, NOW, &ready, &tr_ok)
        .unwrap();
    assert!(!committed.replayed);
    assert_eq!(exec.external_sends.get(), 1);

    match dom
        .return_to_origin_precheck(&env.db, &a, NOW, &p.steps[0].id, &req_a)
        .unwrap()
    {
        ReturnOriginPlan::Replay(view) => {
            assert!(view.replayed);
            assert_eq!(view.tool_return.id, "tr-ok-a");
            assert_eq!(view.tool_return.state, "received");
        }
        ReturnOriginPlan::Ready(_) => panic!("committed req must precheck as Replay"),
    }
}

#[test]
fn t56_f8c_reconcile_query_freezes_req_target_and_principal_checks() {
    let env = Env::new();
    let dom = CoordinationDomain::new(&env.facts);
    let a = actor_disclose();
    let mut exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-B1", "u1", "accepted", None));
    let d = env.domain();
    let p = d
        .propose_coordination(&a, NOW, &propose_req("f8c-p", "pd-tool", None, 0))
        .unwrap();
    link_tool_child(&d, &a, &mut exec, &p.proposal.id, &p.steps[0].id, "run-B2");
    let tr = d
        .return_to_origin(&a, NOW, &p.steps[0].id, &return_req("f8c-ret"), &mut exec)
        .unwrap()
        .tool_return;

    let qreq = ReconcileToolReturn {
        request_id: "f8c-q1".into(),
        return_id: tr.id.clone(),
        expected_revision: tr.revision,
    };
    let qplan = match dom
        .reconcile_tool_return_precheck(&env.db, &a, NOW, &qreq)
        .unwrap()
    {
        ReconcileReturnPlan::Query(q) => q,
        ReconcileReturnPlan::Replay(_) => panic!("expected Query"),
    };
    assert_eq!(qplan.return_id(), tr.id);

    // 主体改变：run_bridge 先拒且桥接 0 调用
    let mut other_actor = a.clone();
    other_actor.profile_id = "prof-other".into();
    assert_eq!(
        qplan
            .run_bridge(&other_actor, NOW, &mut exec)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    assert_eq!(exec.reconcile_lookups.get(), 0);

    // 伪造桥接返回不同目标 -> run_bridge 与 commit 写库前均拒
    struct WrongTargetBridge {
        calls: usize,
        expected_return_id: String,
        forged: ToolReturn,
    }
    impl ExecutionCoordinationPort for WrongTargetBridge {
        fn run(&self, _r: &str) -> Option<Run> {
            None
        }
        fn link_run_origin(&mut self, _c: &str, _p: &str) -> CoordResult<()> {
            Ok(())
        }
        fn return_tool_result(
            &mut self,
            _a: &ActorContext,
            _n: &str,
            _r: &ReturnToolResult,
        ) -> CoordResult<ToolReturn> {
            unreachable!()
        }
        fn reconcile_tool_return(
            &mut self,
            _a: &ActorContext,
            _n: &str,
            req: &ReconcileToolReturn,
        ) -> CoordResult<ReturnReconcileOutcome> {
            self.calls += 1;
            assert_eq!(
                req.return_id, self.expected_return_id,
                "桥接只收到计划冻结的 returnId"
            );
            Ok(ReturnReconcileOutcome {
                tool_return: self.forged.clone(),
                queried: true,
            })
        }
    }
    let mut wrong_bridge = WrongTargetBridge {
        calls: 0,
        expected_return_id: tr.id.clone(),
        forged: ToolReturn {
            id: "other-return-id".into(),
            run_id: "run-OTHER".into(),
            call_id: "call-OTHER".into(),
            ..tr.clone()
        },
    };
    assert_eq!(
        qplan
            .run_bridge(&a, NOW, &mut wrong_bridge)
            .unwrap_err()
            .code,
        code::TARGET_MISMATCH
    );
    assert_eq!(wrong_bridge.calls, 1);
    // 若外部绕过 run_bridge 直接把错结果交 commit -> 同样拒绝且 0 写
    assert_eq!(
        dom.reconcile_tool_return_commit(
            &env.db,
            &a,
            NOW,
            &qplan,
            &ReturnReconcileOutcome {
                tool_return: wrong_bridge.forged.clone(),
                queried: true,
            },
        )
        .unwrap_err()
        .code,
        code::TARGET_MISMATCH
    );
    assert!(super::store::request(&env.db, "f8c-q1").unwrap().is_none());

    // 正常路径 -> commit 后 precheck Replay
    let outcome = qplan.run_bridge(&a, NOW, &mut exec).unwrap();
    dom.reconcile_tool_return_commit(&env.db, &a, NOW, &qplan, &outcome)
        .unwrap();
    assert!(matches!(
        dom.reconcile_tool_return_precheck(&env.db, &a, NOW, &qreq)
            .unwrap(),
        ReconcileReturnPlan::Replay(_)
    ));
}

#[test]
fn t57_nr21_followup_tool_origin_missing_origin_run_mapping_fail_closed() {
    let env = Env::new();
    let d = env.domain();
    let a = env.actor();
    // 不删除步骤，只让 origin_run_id 映射缺失 -> wait_run_id = None 且无本地交还记录
    env.facts.s.borrow_mut().origin_runs.remove("tool-call-B1");
    env.facts.s.borrow_mut().proposal_drafts.insert(
        "pd-nr21".into(),
        ProposalDraft {
            origin_kind: "local".into(),
            origin_ref: "user-act-1".into(),
            ..base_tool_draft()
        },
    );
    let p = d
        .propose_coordination(&a, NOW, &propose_req("nr21-p", "pd-tool", None, 0))
        .unwrap();
    assert_eq!(p.proposal.origin_kind, "tool");

    let exec = MockExec::new(&env.db);
    exec.insert_run(make_run("run-unrelated", "u1", "succeeded", None));
    let assess = d
        .evaluate_followup(
            &a,
            NOW,
            &p.steps[0].id,
            "deliv-1",
            "C",
            "user",
            "user-act-1",
            &exec,
        )
        .unwrap();
    assert!(
        !assess.allowed
            && assess.unknown_blocked
            && !assess.takeover_allowed
            && !assess.needs_new_run
    );

    let before = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap()
        .proposals
        .len();
    let e = d
        .propose_followup_analysis(
            &a,
            NOW,
            &propose_req("nr21-fu", "pd-nr21", None, 0),
            "user",
            "user-act-1",
            "deliv-1",
            "C",
            &p.steps[0].id,
            &exec,
        )
        .unwrap_err();
    assert_eq!(e.code, code::OUTCOME_UNCERTAIN);
    let after = d
        .read_coordination(
            &a,
            NOW,
            &ReadCoordination {
                scope_ref: "scope-A".into(),
                view: "proposals".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap()
        .proposals
        .len();
    assert_eq!(before, after);
}

#[path = "core_bridge_tests.rs"]
mod core_bridge_tests;

#[path = "locality_tests.rs"]
mod locality_tests;
