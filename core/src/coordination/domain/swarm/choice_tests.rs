//! Exercise the existing structured Director path without a message adapter.
use super::fixture::Facts;
use crate::coordination::{
    ActorContext, CoordResult, CoordinationDomain, CoordinationFactsPort, ProposalDraft,
    SelectCoordinationResult, StepDraft, PROP_WITHDRAWN,
};
use handoff::api::coordination::{ProposeCoordination, SaveBot, SelectCoordination, SetDirector};

const NOW: &str = "2026-12-26T10:00:00Z";
const END: &str = "2026-12-26T11:00:00Z";
const DRAFT: &str = "review-1";
const TOOLS: &[&str] = &["read", "review"];
const REVIEW: &str = r#"{
    "intent":"request_review","sources":[{"id":"a","version":"v2"}],
    "steps":[{"key":"check","target":{"id":"review","version":"v2"},"inputs":["a"]}]
}"#;

struct Case {
    core: crate::Core,
    actor: ActorContext,
    facts: Facts,
    id: String,
}

impl Case {
    fn new() -> Self {
        Self::propose(true)
    }

    fn propose(structured: bool) -> Self {
        let core = crate::Core::memory().unwrap();
        let actor = ActorContext::user("user");
        let mut facts = Facts {
            review: true,
            ..Facts::default()
        };
        let domain = CoordinationDomain::new(&facts);
        let bot = domain
            .save_bot(
                &core.db,
                &actor,
                NOW,
                &SaveBot {
                    request_id: "bot".into(),
                    bot_id: None,
                    expected_revision: 0,
                    name: "offline".into(),
                    config_ref: "config".into(),
                },
            )
            .unwrap()
            .bot;
        let seat = domain
            .set_director(
                &core.db,
                &actor,
                NOW,
                &SetDirector {
                    request_id: "seat".into(),
                    user_id: actor.user_id.clone(),
                    scope_ref: "scope".into(),
                    expected_revision: 0,
                    bot_id: Some(bot.id.clone()),
                    expires_at: Some(END.into()),
                },
            )
            .unwrap()
            .director;
        facts.draft = Some(ProposalDraft {
            user_id: actor.user_id.clone(),
            scope_ref: seat.scope_ref,
            origin_ref: "selection-7".into(),
            origin_kind: "director".into(),
            bot_id: Some(bot.id),
            config_version: Some(bot.config_version),
            director_revision: Some(seat.revision),
            chat_id: None,
            task_id: None,
            reason: "review".into(),
            impact: "read".into(),
            uncertainty: None,
            evidence_refs: vec!["a".into()],
            as_of: NOW.into(),
            expires_at: END.into(),
            steps: vec![StepDraft {
                key: "check".into(),
                purpose: "review".into(),
                target_ref: "review".into(),
                input_refs: vec!["a".into()],
                after: vec![],
                return_scope_ref: "return".into(),
                limit_ref: "one".into(),
                expires_at: END.into(),
            }],
        });
        let domain = CoordinationDomain::new(&facts);
        let id = if structured {
            let input = domain
                .bind_director_input(
                    &actor,
                    DRAFT,
                    facts.draft.as_ref().unwrap(),
                    &[("a", "v2")],
                    &[("review", "v2")],
                    TOOLS,
                )
                .unwrap();
            domain
                .propose_director_intent(&core.db, &actor, NOW, &input, TOOLS, REVIEW)
                .unwrap()
                .saved
                .proposal
                .id
        } else {
            domain
                .propose_coordination(
                    &core.db,
                    &actor,
                    NOW,
                    &ProposeCoordination {
                        request_id: "manual".into(),
                        draft_ref: DRAFT.into(),
                        supersedes_id: None,
                        expected_revision: 0,
                    },
                )
                .unwrap()
                .proposal
                .id
        };
        Self {
            core,
            actor,
            facts,
            id,
        }
    }

    fn choose(&self, action: &str, revision: i64) -> CoordResult<SelectCoordinationResult> {
        self.core.coordination_select(
            &CoordinationDomain::new(&self.facts),
            &self.actor,
            NOW,
            &SelectCoordination {
                request_id: action.into(),
                proposal_id: self.id.clone(),
                expected_revision: revision,
                choice: action.into(),
            },
        )
    }
}

#[test]
fn structured_selection_replays_only_while_the_original_evidence_is_current() {
    let mut case = Case::new();
    let first = case.choose("select", 1).unwrap();
    let again = case.choose("select", 1).unwrap();
    assert!(again.replayed && !again.dispatched);
    assert_eq!(first.proposal, again.proposal);
    case.facts.stale_input = true;
    assert!(case.choose("select", 1).is_err());
}

fn assert_minimal(result: &SelectCoordinationResult) {
    let p = &result.proposal;
    assert!(!result.dispatched);
    assert_eq!(p.state, PROP_WITHDRAWN);
    assert!(p.reason.is_empty() && p.impact.is_empty() && p.uncertainty.is_none());
    assert!(p.evidence_refs.is_empty() && p.step_ids.is_empty());
    assert!(p.origin_ref.is_empty() && p.chat_id.is_none() && p.task_id.is_none());
}

#[test]
fn withdrawal_replays_from_both_states_and_rechecks_visibility() {
    for revision in [1, 2] {
        let mut case = Case::new();
        if revision == 2 {
            case.choose("select", 1).unwrap();
        }
        let first = case.choose("withdraw", revision).unwrap();
        assert!(!first.proposal.reason.is_empty());
        assert_eq!(first.proposal.evidence_refs, ["a"]);
        let before = case.core.db.total_changes();
        let again = case.choose("withdraw", revision).unwrap();
        assert!(again.replayed && !again.dispatched);
        assert_eq!(first.proposal, again.proposal);
        case.facts.revoke_input = true;
        assert_minimal(&case.choose("withdraw", revision).unwrap());
        case.facts.revoke_input = false;
        assert_eq!(
            case.choose("withdraw", revision).unwrap().proposal,
            first.proposal
        );
        assert!(case.choose("withdraw", revision + 1).is_err());
        assert_eq!(case.core.db.total_changes(), before);
    }
}

#[test]
fn losing_source_access_does_not_prevent_cancellation_or_reveal_content() {
    let mut case = Case::new();
    case.choose("select", 1).unwrap();
    case.facts.revoke_input = true;
    let result = case.choose("withdraw", 2).unwrap();
    assert_minimal(&result);
    assert_eq!(result.proposal.revision, 3);
    assert!(!result.replayed);
    assert_minimal(&case.choose("withdraw", 2).unwrap());
    assert!(case.choose("select", 1).is_err());
}

#[test]
fn a_different_window_can_cancel_but_cannot_read_the_original_proposal() {
    let mut case = Case::new();
    case.choose("select", 1).unwrap();
    let before = case.core.db.total_changes();
    case.facts.hide_proposal = true;
    assert!(case.choose("withdraw", 2).is_err());
    case.facts.hide_proposal = false;
    case.actor.permissions.retain(|op| op != "write");
    assert!(case.choose("withdraw", 2).is_err());
    assert_eq!(case.core.db.total_changes(), before);
    case.actor.permissions.push("write".into());
    case.actor.source_id = "other".into();
    assert_minimal(&case.choose("withdraw", 2).unwrap());
    let replay = case.choose("withdraw", 2).unwrap();
    assert!(replay.replayed);
    assert_minimal(&replay);
    case.actor.source_id = "local".into();
    assert!(case.choose("withdraw", 2).is_err());
}

#[test]
fn evidence_access_is_independent_of_a_readable_input_version() {
    for structured in [false, true] {
        let mut case = Case::propose(structured);
        let version = case.facts.input_ref_version(&case.actor, "a").unwrap();
        assert!(version.readable && !version.revoked);
        case.facts.hide_evidence = true;
        assert!(case.choose("select", 1).is_err());
        case.facts.hide_evidence = false;
        let chosen = case.choose("select", 1).unwrap();
        assert_eq!(chosen.proposal.evidence_refs, ["a"]);
        case.facts.hide_evidence = true;
        assert_eq!(
            case.facts
                .input_ref_version(&case.actor, "a")
                .unwrap()
                .version,
            version.version
        );
        assert!(case.choose("select", 1).is_err());
        let cancelled = case.choose("withdraw", 2).unwrap();
        assert_minimal(&cancelled);
        assert!(!cancelled.replayed);
        let before = case.core.db.total_changes();
        let replay = case.choose("withdraw", 2).unwrap();
        assert!(replay.replayed);
        assert_minimal(&replay);
        assert_eq!(case.core.db.total_changes(), before);
    }
}

#[test]
fn a_different_window_cannot_read_a_manual_director_choice() {
    let mut case = Case::propose(false);
    case.choose("select", 1).unwrap();
    case.actor.source_id = "other".into();
    assert!(case.choose("select", 1).is_err());
    assert_minimal(&case.choose("withdraw", 2).unwrap());
    assert_minimal(&case.choose("withdraw", 2).unwrap());
}

#[test]
fn withdrawing_an_open_proposal_rechecks_evidence_on_every_replay() {
    for structured in [false, true] {
        let mut case = Case::propose(structured);
        let first = case.choose("withdraw", 1).unwrap();
        assert_eq!(first.proposal.evidence_refs, ["a"]);
        let before = case.core.db.total_changes();
        case.facts.hide_evidence = true;
        let replay = case.choose("withdraw", 1).unwrap();
        assert!(replay.replayed);
        assert_minimal(&replay);
        case.facts.hide_evidence = false;
        assert_eq!(case.choose("withdraw", 1).unwrap().proposal, first.proposal);
        assert!(case.choose("select", 2).is_err());
        assert_eq!(case.core.db.total_changes(), before);
    }
}
