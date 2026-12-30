//! B6 uses the coordination API directly and the same synthetic wire and
//! temporary Core as the ordinary chat journey. Only dispatch owns the Run.
#[path = "conversation_journey/baseline.rs"]
mod baseline;
#[path = "conversation_journey/fixture.rs"]
mod fixture;
#[path = "conversation_journey/ports.rs"]
mod ports;

use fixture::{ready, run, send, user, Scratch, EXP, NOW};
use handoff::api::{
    code,
    coordination::{
        Bot, ChangeBotState, ProposeCoordination, ReadCoordination, SaveBot, SaveTeam,
        SelectCoordination, SetDirector, SetParticipation,
    },
};
use ports::Wire;
use records::{
    compose::{CoordFactsAdapter, CoordHostInputs},
    coordination::{
        BotConfigDraft, CoordinationDomain, ImpactView, LimitFact, ProposalDraft, StepDraft,
        TargetRefFact, BOT_DELETED, BOT_DISABLED, BOT_ENABLED, PROP_STALE,
    },
    dispatch::RunContext,
};
use rusqlite::Connection;

fn inputs() -> CoordHostInputs {
    let mut inputs = CoordHostInputs::default();
    inputs.config_drafts.insert(
        "draft".into(),
        BotConfigDraft {
            duty: "核对引用".into(),
            skill_refs: vec![],
            tools: vec![],
            harness_id: None,
            model_ref: None,
        },
    );
    inputs
}

fn save() -> SaveBot {
    SaveBot {
        request_id: "create-bot".into(),
        bot_id: None,
        config_ref: "draft".into(),
        name: "复核".into(),
        expected_revision: 0,
    }
}

fn state(bot: &Bot, id: &str, target: &str, impact_ref: Option<String>) -> ChangeBotState {
    ChangeBotState {
        request_id: id.into(),
        bot_id: bot.id.clone(),
        expected_revision: bot.revision,
        state: target.into(),
        impact_ref,
    }
}

fn view(kind: &str, target: &str) -> ReadCoordination {
    ReadCoordination {
        view: kind.into(),
        scope_ref: "local".into(),
        target_ref: Some(target.into()),
        page_ref: None,
    }
}

#[test]
fn b6_c06_reject() {
    let scratch = Scratch::new();
    let mut core = scratch.open();
    let session = user("b6");
    let actor = session.actor_context();
    let mut wire = Wire::default();
    let turn = ready(&mut core, &session, &mut wire);
    let db = Connection::open(&scratch.0).unwrap();
    let inputs = inputs();
    let facts = CoordFactsAdapter::for_core(&core, &session, &inputs);
    let domain = CoordinationDomain::new(&facts);
    let bot = domain.save_bot(&db, &actor, NOW, &save()).unwrap().bot;

    // A registered attempt loses the receipt. Verified provenance reaches
    // the local ledger only after the owner has previewed deletion.
    send(&core, &session, &mut wire, &turn.req).unwrap();
    let original = run(&core, &session, &turn);
    assert_eq!(original.state, "unknown");
    let change = |req: &ChangeBotState| domain.change_bot_state(&db, &actor, NOW, req);
    let pause = state(&bot, "pause", BOT_DISABLED, None);
    let paused = change(&pause).unwrap().bot;
    let preview = || {
        let result = core
            .compose_read_coordination(&session, &inputs, NOW, &view("impact", &bot.id))
            .unwrap();
        let Some(ImpactView::Bot(impact)) = result.impact else {
            panic!("missing Bot impact")
        };
        impact
    };
    let empty = preview();
    assert!(empty.can_delete);
    let old = state(&paused, "delete", BOT_DELETED, Some(empty.impact_ref));
    let sibling = state(
        &paused,
        "other-window",
        BOT_DELETED,
        Some(preview().impact_ref),
    );
    let bound = core
        .execution_bind_run_context(
            &original.id,
            &RunContext {
                bot_id: Some(bot.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
    let events = domain.events(&db).unwrap();
    assert_eq!(change(&old).unwrap_err().code, code::REVISION_MISMATCH);
    let busy = preview();
    assert!(!busy.can_delete);
    assert_eq!(busy.inflight_runs, [original.id.clone()]);
    assert_eq!(
        change(&state(&paused, "busy", BOT_DELETED, Some(busy.impact_ref)))
            .unwrap_err()
            .code,
        code::WRITE_LOCK_HELD
    );
    assert_eq!(domain.events(&db).unwrap(), events);
    assert_eq!(run(&core, &session, &turn), bound);

    let late = core
        .execution_observe_receipt(NOW, &wire.receipt(0, "succeeded"))
        .unwrap()
        .run
        .unwrap();
    assert_eq!(late.state, "succeeded");
    assert_eq!(late.bot_id, Some(bot.id.clone()));
    // The first confirmation has already gone stale. An empty list again
    // must not turn it back into permission to delete.
    for req in [&old, &sibling] {
        assert_eq!(change(req).unwrap_err().code, code::TARGET_MISMATCH);
    }
    let fresh = preview();
    assert!(fresh.can_delete);
    let delete = state(&paused, "fresh", BOT_DELETED, Some(fresh.impact_ref));
    let deleted = change(&delete).unwrap().bot;
    assert_eq!(deleted.state, BOT_DELETED);
    assert!(change(&delete).unwrap().replayed);
    assert_eq!(change(&pause).unwrap_err().code, code::NOT_PERMITTED);
    assert_eq!(
        change(&state(&deleted, "revive", BOT_ENABLED, None))
            .unwrap_err()
            .code,
        code::INVALID
    );
    drop(db);
    drop(core);
    let reopened = scratch.open();
    assert_eq!(run(&reopened, &session, &turn), late);
    assert_eq!(scratch.count("SELECT count(*) FROM dispatch_run"), 1);
    assert_eq!(wire.counts(), [1; 4]);
    assert!(wire.stops.is_empty() && wire.answers.is_empty());
}

fn add_proposal(inputs: &mut CoordHostInputs, bot: &Bot) {
    inputs.targets.insert(
        "report".into(),
        TargetRefFact {
            valid: true,
            version: Some("1".into()),
        },
    );
    inputs.limits.insert(
        "once".into(),
        LimitFact {
            valid: true,
            remaining_attempts: 1,
            chain_remaining_attempts: 1,
        },
    );
    inputs.proposal_drafts.insert(
        "local".into(),
        ProposalDraft {
            user_id: bot.owner_id.clone(),
            scope_ref: "local".into(),
            origin_kind: "local".into(),
            origin_ref: "question".into(),
            bot_id: Some(bot.id.clone()),
            config_version: Some(bot.config_version),
            director_revision: None,
            chat_id: None,
            task_id: None,
            reason: "复核".into(),
            impact: "只读".into(),
            uncertainty: None,
            evidence_refs: vec![],
            as_of: NOW.into(),
            expires_at: EXP.into(),
            steps: vec![StepDraft {
                key: "read".into(),
                purpose: "核对".into(),
                target_ref: "report".into(),
                input_refs: vec![],
                after: vec![],
                return_scope_ref: "local".into(),
                limit_ref: "once".into(),
                expires_at: EXP.into(),
            }],
        },
    );
}

#[test]
fn b6_c06_normal() {
    let scratch = Scratch::new();
    let mut core = scratch.open();
    let session = user("b6");
    let actor = session.actor_context();
    let mut wire = Wire {
        acknowledge: true,
        ..Default::default()
    };
    let turn = ready(&mut core, &session, &mut wire);
    let db = Connection::open(&scratch.0).unwrap();
    let mut inputs = inputs();
    let facts = CoordFactsAdapter::for_core(&core, &session, &inputs);
    let bot = CoordinationDomain::new(&facts)
        .save_bot(&db, &actor, NOW, &save())
        .unwrap()
        .bot;
    add_proposal(&mut inputs, &bot);
    let facts = CoordFactsAdapter::for_core(&core, &session, &inputs);
    let domain = CoordinationDomain::new(&facts);
    let propose = |id: &str| {
        domain.propose_coordination(
            &db,
            &actor,
            NOW,
            &ProposeCoordination {
                request_id: id.into(),
                draft_ref: "local".into(),
                expected_revision: 0,
                supersedes_id: None,
            },
        )
    };
    let proposed = propose("first").unwrap();
    let select = SelectCoordination {
        request_id: "select-step".into(),
        proposal_id: proposed.proposal.id,
        expected_revision: proposed.proposal.revision,
        choice: "select".into(),
    };
    let original = domain
        .select_coordination(&db, &actor, NOW, &select)
        .unwrap()
        .proposal;
    let assert_stale = |wire: &mut Wire| {
        let prior = domain
            .select_coordination(&db, &actor, NOW, &select)
            .unwrap();
        assert!(prior.replayed && !prior.dispatched);
        let error = core
            .compose_coord_link_step_run(
                &session,
                &inputs,
                NOW,
                &original.id,
                &proposed.steps[0].id,
                "new-run",
                Some(wire),
            )
            .unwrap_err();
        assert_eq!(error.code, code::TARGET_MISMATCH);
    };
    let change = |req: &ChangeBotState| domain.change_bot_state(&db, &actor, NOW, req);
    send(&core, &session, &mut wire, &turn.req).unwrap();
    let accepted = core
        .execution_bind_run_context(
            &run(&core, &session, &turn).id,
            &RunContext {
                bot_id: Some(bot.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(accepted.state, "accepted");
    let pause = state(&bot, "pause", BOT_DISABLED, None);
    let paused = change(&pause).unwrap();
    assert_eq!(paused.inflight_runs, [accepted.id.clone()]);
    assert!(change(&pause).unwrap().replayed);
    assert_eq!(propose("paused").unwrap_err().code, code::NOT_PERMITTED);
    assert_stale(&mut wire);
    let resume = state(&paused.bot, "resume", BOT_ENABLED, None);
    let stale = state(&bot, "old", BOT_ENABLED, None);
    assert_eq!(change(&stale).unwrap_err().code, code::REVISION_MISMATCH);
    let before = domain.events(&db).unwrap();
    let restricted = session.clone().without_permission("write");
    let denied = CoordFactsAdapter::for_core(&core, &restricted, &inputs);
    assert_eq!(
        CoordinationDomain::new(&denied)
            .change_bot_state(&db, &restricted.actor_context(), NOW, &resume)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    assert_eq!(domain.events(&db).unwrap(), before);
    let resumed = change(&resume).unwrap().bot;
    assert_eq!(resumed.id, bot.id);
    assert_eq!(resumed.config_version, bot.config_version);
    assert_eq!(resumed.state, BOT_ENABLED);
    assert_eq!(resumed.revision, bot.revision + 2);
    assert_stale(&mut wire);
    let proposals = domain
        .read_coordination(&db, &actor, NOW, &view("proposals", &original.id))
        .unwrap()
        .proposals;
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].state, PROP_STALE);
    assert_eq!(proposals[0].revision, original.revision + 1);
    assert_eq!(run(&core, &session, &turn), accepted);
    assert_eq!(wire.counts(), [1; 4]);
    assert!(wire.stops.is_empty() && wire.answers.is_empty());
    assert_eq!(scratch.count("SELECT count(*) FROM dispatch_run"), 1);
}

#[test]
fn expired_role_cannot_resume_or_disappear_silently() {
    let scratch = Scratch::new();
    let core = scratch.open();
    let db = Connection::open(&scratch.0).unwrap();
    let session = user("b6");
    let actor = session.actor_context();
    let inputs = inputs();
    let facts = CoordFactsAdapter::for_core(&core, &session, &inputs);
    let domain = CoordinationDomain::new(&facts);
    let bot = domain.save_bot(&db, &actor, NOW, &save()).unwrap().bot;
    domain
        .set_director(
            &db,
            &actor,
            NOW,
            &SetDirector {
                request_id: "appoint".into(),
                user_id: actor.user_id.clone(),
                scope_ref: "local".into(),
                expected_revision: 0,
                bot_id: Some(bot.id.clone()),
                expires_at: Some(EXP.into()),
            },
        )
        .unwrap();
    let paused = domain
        .change_bot_state(&db, &actor, NOW, &state(&bot, "pause", BOT_DISABLED, None))
        .unwrap()
        .bot;
    let before = domain.events(&db).unwrap();
    let err = domain
        .change_bot_state(
            &db,
            &actor,
            EXP,
            &state(&paused, "resume", BOT_ENABLED, None),
        )
        .unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    let impact = domain
        .preview_bot_impact(&db, &actor, EXP, &bot.id)
        .unwrap();
    assert_eq!(impact.state, BOT_DISABLED);
    assert_eq!(impact.director_scopes, ["owner@local"]);
    assert!(!impact.can_delete);
    assert_eq!(domain.events(&db).unwrap(), before);
}

#[test]
fn impact_is_bound_to_the_session_and_membership_revision() {
    let scratch = Scratch::new();
    let core = scratch.open();
    let db = Connection::open(&scratch.0).unwrap();
    let session = user("b6");
    let actor = session.actor_context();
    let inputs = inputs();
    let facts = CoordFactsAdapter::for_core(&core, &session, &inputs);
    let domain = CoordinationDomain::new(&facts);
    let bot = domain.save_bot(&db, &actor, NOW, &save()).unwrap().bot;
    let paused = domain
        .change_bot_state(&db, &actor, NOW, &state(&bot, "pause", BOT_DISABLED, None))
        .unwrap()
        .bot;
    let confirm = |id| {
        let preview = domain
            .preview_bot_impact(&db, &actor, NOW, &bot.id)
            .unwrap();
        assert!(preview.can_delete);
        state(&paused, id, BOT_DELETED, Some(preview.impact_ref))
    };
    let other = user("other-account");
    let other_facts = CoordFactsAdapter::for_core(&core, &other, &inputs);
    let err = CoordinationDomain::new(&other_facts)
        .change_bot_state(&db, &other.actor_context(), NOW, &confirm("other"))
        .unwrap_err();
    assert_eq!(err.code, code::REVISION_MISMATCH);
    let old = confirm("original");
    let team = domain
        .save_team(
            &db,
            &actor,
            NOW,
            &SaveTeam {
                request_id: "team".into(),
                team_id: None,
                expected_revision: 0,
                name: "test".into(),
            },
        )
        .unwrap()
        .team;
    domain
        .set_participation(
            &db,
            &actor,
            NOW,
            &SetParticipation {
                request_id: "join".into(),
                subject_kind: "Bot".into(),
                subject_id: bot.id,
                container_kind: "Team".into(),
                container_id: team.id,
                container_revision: team.revision,
                expected_revision: 0,
                present: true,
            },
        )
        .unwrap();
    let events = domain.events(&db).unwrap();
    let err = domain.change_bot_state(&db, &actor, NOW, &old).unwrap_err();
    assert_eq!(err.code, code::REVISION_MISMATCH);
    assert_eq!(domain.events(&db).unwrap(), events);
    assert_eq!(
        scratch.count("SELECT count(*) FROM coordination_participation WHERE present=1"),
        1
    );
}

#[test]
fn delegated_actor_cannot_obtain_owner_impact_or_pause_the_bot() {
    let scratch = Scratch::new();
    let core = scratch.open();
    let db = Connection::open(&scratch.0).unwrap();
    let session = user("b6");
    let inputs = inputs();
    let facts = CoordFactsAdapter::for_core(&core, &session, &inputs);
    let domain = CoordinationDomain::new(&facts);
    let bot = domain
        .save_bot(&db, &session.actor_context(), NOW, &save())
        .unwrap()
        .bot;
    let delegate = session.clone().as_bot_actor("delegate");
    let denied = CoordFactsAdapter::for_core(&core, &delegate, &inputs);
    let before = domain.events(&db).unwrap();
    let err = core
        .compose_read_coordination(&delegate, &inputs, NOW, &view("impact", &bot.id))
        .unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    let err = CoordinationDomain::new(&denied)
        .change_bot_state(
            &db,
            &delegate.actor_context(),
            NOW,
            &state(&bot, "pause", BOT_DISABLED, None),
        )
        .unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    assert_eq!(domain.events(&db).unwrap(), before);
    assert_eq!(
        scratch.count("SELECT count(*) FROM coordination_impact_preview"),
        0
    );
}
