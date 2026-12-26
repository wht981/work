use super::{save, Facts, NOW};
use crate::coordination::{
    store::{self, bots, proposals},
    ActorContext, CoordinationDomain, ExecutionCoordinationPort, ProposalDraft,
    ReturnReconcileOutcome, StepDraft, BOT_DISABLED, BOT_ENABLED, PROP_SELECTED, PROP_STALE,
};
use handoff::api::coordination::{Bot, ChangeBotState, ProposeCoordination, SelectCoordination};
use handoff::api::execution::{ReconcileToolReturn, ReturnToolResult, Run, ToolReturn};
use handoff::api::{code, ApiError};
use rusqlite::Connection;
use std::cell::Cell;

fn local_proposal(bot: &Bot) -> ProposalDraft {
    let expiry = "2026-12-26T11:00:00Z";
    ProposalDraft {
        user_id: bot.owner_id.clone(),
        scope_ref: "scope".into(),
        origin_ref: "local-request".into(),
        origin_kind: "local".into(),
        bot_id: Some(bot.id.clone()),
        config_version: Some(bot.config_version),
        director_revision: None,
        chat_id: None,
        task_id: None,
        reason: "核对引用".into(),
        impact: "只读".into(),
        uncertainty: None,
        evidence_refs: vec![],
        as_of: NOW.into(),
        expires_at: expiry.into(),
        steps: vec![StepDraft {
            key: "check".into(),
            purpose: "核对版本".into(),
            target_ref: "target".into(),
            input_refs: vec![],
            after: vec![],
            return_scope_ref: "scope".into(),
            limit_ref: "limit".into(),
            expires_at: expiry.into(),
        }],
    }
}

/// A lookup would succeed even for a second id. A stale proposal must
/// stop before asking execution to resolve it.
struct Runs {
    bot_id: String,
    reads: Cell<usize>,
}

impl Runs {
    fn for_bot(bot: &Bot) -> Self {
        Self {
            bot_id: bot.id.clone(),
            reads: Cell::new(0),
        }
    }
}

impl ExecutionCoordinationPort for Runs {
    fn run(&self, id: &str) -> Option<Run> {
        self.reads.set(self.reads.get() + 1);
        Some(Run {
            id: id.into(),
            request_id: format!("request-{id}"),
            revision: 1,
            state: "accepted".into(),
            actor_id: "owner".into(),
            scope_id: "scope".into(),
            grant_id: "prior".into(),
            target_version: "v1".into(),
            origin_id: "local-request".into(),
            message_id: None,
            chat_id: None,
            session_id: None,
            harness_id: Some("a".into()),
            bot_id: Some(self.bot_id.clone()),
            parent_run_id: None,
            retry_of: None,
            delivery_ids: None,
            native_run_id: None,
            checked_at: None,
        })
    }
    fn link_run_origin(&mut self, _: &str, _: &str) -> Result<(), ApiError> {
        panic!("no parent for a local proposal")
    }
    fn return_tool_result(
        &mut self,
        _: &ActorContext,
        _: &str,
        _: &ReturnToolResult,
    ) -> Result<ToolReturn, ApiError> {
        panic!("no tool return")
    }
    fn reconcile_tool_return(
        &mut self,
        _: &ActorContext,
        _: &str,
        _: &ReconcileToolReturn,
    ) -> Result<ReturnReconcileOutcome, ApiError> {
        panic!("no reconciliation")
    }
}

fn select(
    domain: &CoordinationDomain<'_>,
    db: &Connection,
    actor: &ActorContext,
) -> (SelectCoordination, String) {
    let proposal = domain
        .propose_coordination(
            db,
            actor,
            NOW,
            &ProposeCoordination {
                request_id: "propose".into(),
                draft_ref: "proposal".into(),
                supersedes_id: None,
                expected_revision: 0,
            },
        )
        .unwrap();
    let select = SelectCoordination {
        request_id: "select".into(),
        proposal_id: proposal.proposal.id,
        expected_revision: proposal.proposal.revision,
        choice: "select".into(),
    };
    let chosen = domain.select_coordination(db, actor, NOW, &select).unwrap();
    assert_eq!(chosen.proposal.state, PROP_SELECTED);
    assert!(!chosen.dispatched);
    (select, proposal.steps[0].id.clone())
}

#[test]
fn old_selection_receipt_cannot_add_a_run_after_disable_or_reenable() {
    let connection = Connection::open_in_memory().unwrap();
    let db = &connection;
    let facts = Facts::default();
    let domain = CoordinationDomain::new(&facts);
    let actor = ActorContext::user("owner");
    let mut bot = domain
        .save_bot(db, &actor, NOW, &save("new", None, "review"))
        .unwrap()
        .bot;
    facts.proposal.replace(Some(local_proposal(&bot)));
    let (req, step) = select(&domain, db, &actor);
    let mut runs = Runs::for_bot(&bot);
    domain
        .link_step_run(
            db,
            &actor,
            NOW,
            &req.proposal_id,
            &step,
            "original",
            &mut runs,
        )
        .unwrap();
    assert_eq!(runs.reads.get(), 1);
    for state in [BOT_DISABLED, BOT_ENABLED] {
        bot = domain
            .change_bot_state(
                db,
                &actor,
                NOW,
                &ChangeBotState {
                    request_id: state.into(),
                    bot_id: bot.id.clone(),
                    state: state.into(),
                    expected_revision: bot.revision,
                    impact_ref: None,
                },
            )
            .unwrap()
            .bot;
        let before = db.total_changes();
        let receipt = domain.select_coordination(db, &actor, NOW, &req).unwrap();
        assert!(receipt.replayed && !receipt.dispatched);
        let current = proposals::proposal(db, &req.proposal_id)
            .unwrap()
            .unwrap()
            .prop;
        assert_eq!(current.state, PROP_STALE);
        let err = domain
            .link_step_run(
                db,
                &actor,
                NOW,
                &req.proposal_id,
                &step,
                "second",
                &mut runs,
            )
            .unwrap_err();
        assert_eq!(err.code, code::TARGET_MISMATCH);
        assert_eq!(runs.reads.get(), 1);
        assert!(store::step_run(db, "second").unwrap().is_none());
        assert!(store::step_run(db, "original").unwrap().is_some());
        assert_eq!(db.total_changes(), before);
    }
}

#[test]
fn restoring_a_template_appends_a_version_and_preserves_the_original_run_snapshot() {
    let connection = Connection::open_in_memory().unwrap();
    let db = &connection;
    let facts = Facts::default();
    let domain = CoordinationDomain::new(&facts);
    let actor = ActorContext::user("owner");
    let old = domain
        .save_bot(db, &actor, NOW, &save("new", None, "review"))
        .unwrap();
    facts.proposal.replace(Some(local_proposal(&old.bot)));
    let (req, step) = select(&domain, db, &actor);
    domain
        .link_step_run(
            db,
            &actor,
            NOW,
            &req.proposal_id,
            &step,
            "original",
            &mut Runs::for_bot(&old.bot),
        )
        .unwrap();
    let limited = domain
        .save_bot(
            db,
            &actor,
            NOW,
            &save("limit", Some(&old.bot), "restricted"),
        )
        .unwrap();
    let name: String = db
        .query_row("SELECT hex(randomblob(16))", [], |row| row.get(0))
        .unwrap();
    let path = std::env::temp_dir().join(format!("bot-history-{name}.sqlite"));
    db.execute("VACUUM INTO ?1", [path.to_str().unwrap()])
        .unwrap();
    drop(connection);
    let reopened = Connection::open(&path).unwrap();
    let db = &reopened;
    let restored = domain
        .save_bot(
            db,
            &actor,
            NOW,
            &save("restore", Some(&limited.bot), "review"),
        )
        .unwrap();

    assert_eq!(limited.config.tools, ["read"]);
    assert_eq!(restored.config.tools, old.config.tools);
    assert_eq!(restored.config.version, 3);
    assert_eq!(
        bots::config_history(db, &old.bot.id).unwrap(),
        [old.config.clone(), limited.config, restored.config]
    );
    let link = store::step_run(db, "original").unwrap().unwrap();
    let origin = proposals::proposal(db, &link.proposal_id)
        .unwrap()
        .unwrap()
        .prop;
    assert_eq!(origin.state, PROP_STALE);
    assert_eq!(origin.bot_id, Some(old.bot.id));
    assert_eq!(origin.config_version, Some(old.config.version));
    drop(reopened);
    std::fs::remove_file(path).unwrap();
}
