//! The task scope must not be usable through unbound approval/submission.
#[path = "conversation_journey/ports.rs"]
mod ports;
mod fixture {
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };
    pub struct Scratch(pub PathBuf);
    impl Scratch {
        pub fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().join(format!(
                "b4-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            Self(root.join("test.db"))
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
        }
    }
    pub const NOW: &str = "2026-12-25T00:00:00Z";
    pub const EXP: &str = "2026-12-26T00:00:00Z";
}
use fixture::*;
use handoff::api::execution::*;
use ports::Wire;
use records::{compose::SessionPrincipal, Core};

fn user() -> SessionPrincipal {
    SessionPrincipal::for_user(
        "owner",
        "source",
        "account",
        "profile",
        "archive",
        "local",
        &[
            "read",
            "write",
            "approve",
            "execute",
            "disclose",
            "external_read",
        ],
    )
}
fn scope(step: &str) -> ExecutionScope {
    ExecutionScope {
        id: "scope".into(),
        revision: 1,
        actor_id: "owner".into(),
        origin_id: "choice".into(),
        action: "task.execute".into(),
        account_id: "account".into(),
        profile_id: "profile".into(),
        target_id: "report".into(),
        target_version: "v1".into(),
        content_ref: step.into(),
        route_ref: "route".into(),
        capability_revision: 1,
        limits_ref: "budget".into(),
        expires_at: EXP.into(),
    }
}
fn decision() -> DecideExecutionGrant {
    DecideExecutionGrant {
        request_id: "allow".into(),
        scope_id: "scope".into(),
        expected_revision: 1,
        decision: "allow".into(),
    }
}
fn submit() -> SubmitRun {
    SubmitRun {
        request_id: "send".into(),
        scope_id: "scope".into(),
        expected_revision: 1,
    }
}
#[test]
fn task_without_selection_cannot_use_unbound_dispatch() {
    let tmp = Scratch::new();
    let db = Core::open(&tmp.0).unwrap();
    let caller = user().dispatch_caller("source");
    db.execution_set_target_version("report", "v1").unwrap();
    db.execution_freeze_scope(&caller, &scope("absent"), 1)
        .unwrap();
    let mut wire = Wire::default();
    let approval = db.execution_decide_grant(&caller, NOW, &decision());
    let result = db.execution_submit_run(&caller, NOW, &submit(), &mut wire);
    assert_eq!(wire.counts(), [0; 4]);
    assert!(approval.is_err() && result.is_err());
}

use handoff::api::{
    coordination::{ProposeCoordination, SelectCoordination},
    project::{ChangeTask, CreateTask, ReadTask, Task},
    ApiError,
};
use ports::Lookup;
use records::{
    compose::{CoordFactsAdapter, CoordHostInputs, DeliveryEvidenceAdapter},
    coordination::{CoordinationDomain, ProposalDraft, StepDraft},
    delivery::DeliveryApi,
    dispatch::*,
};

struct Case {
    core: Core,
    owner: SessionPrincipal,
    inputs: CoordHostInputs,
    task: Task,
    choice: SelectCoordination,
    tmp: Scratch,
}

impl Case {
    fn new() -> Self {
        let owner = user();
        let tmp = Scratch::new();
        let core = Core::open(&tmp.0).unwrap();
        let task = core
            .compose_create_task(
                &owner,
                &CreateTask {
                    request_id: "task".into(),
                    title: "Synthetic task".into(),
                    criteria: "one review".into(),
                    review_required: true,
                    goal_ids: vec![],
                    parent_id: None,
                    parent_revision: None,
                },
            )
            .unwrap();
        let mut inputs = CoordHostInputs::default();
        inputs.readable_scopes.insert(task.id.clone());
        inputs.proposal_drafts.insert(
            "draft".into(),
            ProposalDraft {
                user_id: "owner".into(),
                scope_ref: "local".into(),
                origin_kind: "local".into(),
                origin_ref: "origin".into(),
                task_id: Some(task.id.clone()),
                chat_id: None,
                bot_id: None,
                config_version: None,
                director_revision: None,
                reason: "synthetic".into(),
                impact: "review".into(),
                uncertainty: None,
                evidence_refs: vec![],
                as_of: NOW.into(),
                expires_at: EXP.into(),
                steps: vec![StepDraft {
                    key: "only".into(),
                    purpose: "review".into(),
                    target_ref: "report".into(),
                    input_refs: vec![],
                    after: vec![],
                    return_scope_ref: "local".into(),
                    limit_ref: "budget".into(),
                    expires_at: EXP.into(),
                }],
            },
        );
        core.execution_set_target_version("report", "v1").unwrap();
        core.execution_set_budget_pool("budget", 1).unwrap();
        let facts = CoordFactsAdapter::for_core(&core, &owner, &inputs);
        let proposed = core
            .coordination_propose(
                &CoordinationDomain::new(&facts),
                &owner.actor_context(),
                NOW,
                &ProposeCoordination {
                    request_id: "propose".into(),
                    draft_ref: "draft".into(),
                    expected_revision: 0,
                    supersedes_id: None,
                },
            )
            .unwrap();
        let choice = SelectCoordination {
            request_id: "choice".into(),
            proposal_id: proposed.proposal.id,
            expected_revision: proposed.proposal.revision,
            choice: "select".into(),
        };
        core.execution_freeze_scope(
            &owner.dispatch_caller("source"),
            &scope(&proposed.steps[0].id),
            1,
        )
        .unwrap();
        core.execution_bind_scope_pool("scope", Some("budget"))
            .unwrap();
        Self {
            core,
            owner,
            inputs,
            task,
            choice,
            tmp,
        }
    }

    fn caller(&self) -> DispatchCaller {
        self.owner.dispatch_caller("source")
    }

    fn select(&self, req: &SelectCoordination) -> Result<bool, ApiError> {
        let facts = CoordFactsAdapter::for_core(&self.core, &self.owner, &self.inputs);
        let choice = self.core.coordination_select(
            &CoordinationDomain::new(&facts),
            &self.owner.actor_context(),
            NOW,
            req,
        )?;
        assert!(!choice.dispatched);
        Ok(choice.replayed)
    }

    fn allow(&self) -> Result<ExecutionGrant, ApiError> {
        let facts = CoordFactsAdapter::for_core(&self.core, &self.owner, &self.inputs);
        let api = DeliveryApi::new(self.owner.actor_id());
        let delivery = DeliveryEvidenceAdapter::for_core(&self.core, &api, &self.owner);
        Ok(self
            .core
            .execution_decide_task_grant(
                &self.caller(),
                NOW,
                &decision(),
                (
                    &CoordinationDomain::new(&facts),
                    &self.owner.actor_context(),
                    &delivery,
                ),
            )?
            .grant
            .unwrap())
    }

    fn send(&self, req: &SubmitRun, wire: &mut dyn ExecutionPort) -> Result<SubmitView, ApiError> {
        let facts = CoordFactsAdapter::for_core(&self.core, &self.owner, &self.inputs);
        let api = DeliveryApi::new(self.owner.actor_id());
        let delivery = DeliveryEvidenceAdapter::for_core(&self.core, &api, &self.owner);
        self.core.execution_submit_task(
            &self.caller(),
            NOW,
            req,
            (
                &CoordinationDomain::new(&facts),
                &self.owner.actor_context(),
                &delivery,
            ),
            wire,
        )
    }

    fn proof(
        &self,
        core: &Core,
        id: &str,
        revision: i64,
    ) -> Result<(Run, ExecutionScope), ApiError> {
        let facts = CoordFactsAdapter::for_core(core, &self.owner, &self.inputs);
        core.execution_read_task_run(
            &self.caller(),
            NOW,
            "send",
            (id, revision),
            &CoordinationDomain::new(&facts),
            &self.owner.actor_context(),
        )
    }

    fn reconcile(
        &self,
        req: &ReconcileRun,
        port: &mut dyn ReconcilePort,
    ) -> Result<ReconcileView, ApiError> {
        let facts = CoordFactsAdapter::for_core(&self.core, &self.owner, &self.inputs);
        let api = DeliveryApi::new(self.owner.actor_id());
        let delivery = DeliveryEvidenceAdapter::for_core(&self.core, &api, &self.owner);
        self.core.execution_reconcile_task(
            &self.caller(),
            NOW,
            req,
            ("send", &self.task.id, self.task.revision),
            (
                &CoordinationDomain::new(&facts),
                &self.owner.actor_context(),
                &delivery,
            ),
            port,
        )
    }

    fn current(&self) -> Task {
        self.core
            .compose_read_task(
                &self.owner,
                &ReadTask {
                    task_id: Some(self.task.id.clone()),
                    goal_id: None,
                    include_archived: false,
                },
            )
            .unwrap()
            .remove(0)
            .task
    }

    fn change(&self, intent: &str) -> Task {
        self.core
            .compose_change_task(
                &self.owner,
                &ChangeTask {
                    request_id: intent.into(),
                    task_id: self.task.id.clone(),
                    expected_revision: self.current().revision,
                    intent: intent.into(),
                    reason: (intent == "pause").then(|| "check result".into()),
                    basis_id: None,
                    basis_revision: None,
                    version: None,
                },
            )
            .unwrap()
    }
}

#[test]
fn wave_b4_normal() {
    let mut case = Case::new();
    let mut wire = Wire::default();
    assert!(case.allow().is_err());
    assert!(!case.select(&case.choice).unwrap());
    assert!(case.select(&case.choice).unwrap());
    assert!(case.send(&submit(), &mut wire).is_err());
    assert_eq!(wire.counts(), [0; 4]);
    let grant = case.allow().unwrap();
    assert_eq!(case.allow().unwrap(), grant);
    assert!(case
        .core
        .execution_submit_run(&case.caller(), NOW, &submit(), &mut wire)
        .is_err());
    assert_eq!(wire.counts(), [0; 4]);
    let sent = case.send(&submit(), &mut wire).unwrap();
    assert_eq!(wire.counts(), [1; 4]);
    assert_eq!(sent.run.state, "unknown");
    assert_eq!(sent.run.grant_id, grant.id);
    assert!(case.change("pause").paused);
    case.core = Core::open(&case.tmp.0).unwrap();
    let (run, scope) = case.proof(&case.core, &case.task.id, 1).unwrap();
    assert_eq!(sent.run, run);
    assert_eq!(
        (&scope.target_id, &scope.target_version),
        (&wire.sends[0].target_id, &wire.sends[0].target_version)
    );
    assert!(case.proof(&case.core, "other", 1).is_err());
    assert!(case.proof(&case.core, &case.task.id, 2).is_err());
    assert!(case.current().paused);
    assert_resume_requires_task_authority(&case, run, &wire);
}

fn assert_resume_requires_task_authority(case: &Case, run: Run, wire: &Wire) {
    case.core
        .execution_register_read_grant("read", "source", "account", "profile", EXP)
        .unwrap();
    let mut lookup = Lookup {
        reply: Some(wire.receipt(0, "accepted")),
        ..Default::default()
    };
    let query = ReconcileRun {
        request_id: "check".into(),
        run_id: run.id,
        expected_revision: run.revision,
    };
    let check = |port: &mut Lookup| case.reconcile(&query, port);
    let direct = |port: &mut Lookup| {
        case.core
            .execution_reconcile_run(&case.caller(), NOW, &query, port)
    };
    assert!(check(&mut lookup).is_err());
    assert!(direct(&mut lookup).is_err());
    assert!(lookup.calls.is_empty());
    assert!(!case.change("resume").paused);
    assert!(direct(&mut lookup).is_err());
    assert!(lookup.calls.is_empty());
    let result = check(&mut lookup).unwrap();
    assert!(result.queried && !result.replayed);
    assert_eq!(result.run.state, "accepted");
    assert!(direct(&mut lookup).is_err());
    let replay = check(&mut lookup).unwrap();
    assert!(replay.replayed && !replay.queried);
    assert_eq!(replay.run, result.run);
    assert!(case.core.execution_revoke_read_grant("read").unwrap());
    assert!(check(&mut lookup).is_err());
    assert_eq!(lookup.calls.len(), 1);
    assert_eq!(wire.counts(), [1; 4]);
}

#[test]
fn wave_b4_reject() {
    let mut wire = Wire::default();
    for reason in ["revoke", "withdraw", "pause", "invisible", "version"] {
        let mut case = Case::new();
        case.select(&case.choice).unwrap();
        let grant = case.allow().unwrap();
        match reason {
            "revoke" => {
                case.core
                    .execution_revoke_grant(
                        &case.caller(),
                        NOW,
                        &RevokeExecutionGrant {
                            request_id: "revoke".into(),
                            grant_id: grant.id,
                            expected_revision: grant.revision,
                        },
                    )
                    .unwrap();
            }
            "withdraw" => {
                case.select(&SelectCoordination {
                    choice: "withdraw".into(),
                    request_id: "withdraw".into(),
                    expected_revision: 2,
                    ..case.choice.clone()
                })
                .unwrap();
            }
            "pause" => {
                assert!(case.change("pause").paused);
            }
            "invisible" => {
                case.inputs.readable_scopes.clear();
                assert!(case.select(&case.choice).is_err());
            }
            _ => case
                .core
                .execution_set_target_version("report", "v2")
                .unwrap(),
        }
        assert!(case.send(&submit(), &mut wire).is_err(), "{reason}");
        assert!(case.proof(&case.core, &case.task.id, 1).is_err());
        assert_eq!(wire.counts(), [0; 4]);
        if reason == "pause" {
            case.change("resume");
            assert!(case.send(&submit(), &mut wire).is_err());
        }
    }
    let case = Case::new();
    case.select(&case.choice).unwrap();
    case.allow().unwrap();
    let original = case.send(&submit(), &mut wire).unwrap();
    assert!(case.send(&submit(), &mut wire).unwrap().replayed);
    let again = SubmitRun {
        request_id: "new-click".into(),
        ..submit()
    };
    assert!(case.send(&again, &mut wire).is_err());
    let paused = case.change("pause");
    let late = wire.receipt(0, "succeeded");
    let observed = case.core.execution_observe_receipt(NOW, &late).unwrap();
    assert_eq!(observed.run.unwrap().id, original.run.id);
    assert!(
        !case
            .core
            .execution_observe_receipt(NOW, &late)
            .unwrap()
            .recorded
    );
    assert_eq!(case.current(), paused);
    assert!(case.send(&again, &mut wire).is_err());
    assert_eq!(wire.counts(), [1; 4]);
}

#[path = "wave_b4/boundaries.rs"]
mod boundaries;

#[path = "wave_b4/authority.rs"]
mod authority;
