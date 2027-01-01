//! Public Director proposals use the existing host draft. The private structured
//! receipt is exercised separately in proposal/tests/binding.rs.
#[path = "wave_b1/facts.rs"]
mod facts;

use facts::Facts;
use handoff::api::code;
use handoff::api::coordination::{
    ProposeCoordination, ReadCoordination, SaveBot, SelectCoordination, SetDirector,
};
use records::compose::SessionPrincipal;
use records::coordination::*;
use records::Core;
use rusqlite::Connection;
use std::path::PathBuf;

const NOW: &str = "2026-12-30T10:00:00Z";
const END: &str = "2026-12-30T11:00:00Z";

struct Case {
    path: PathBuf,
    actor: ActorContext,
    facts: Facts,
}

impl Drop for Case {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.path.parent().unwrap()).unwrap();
    }
}

impl Case {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "wave-b1-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("offline.db");
        let core = Core::open(&path).unwrap();
        let session = SessionPrincipal::for_user(
            "owner",
            "local",
            "account",
            "profile",
            "archive",
            "scope",
            &["read", "write"],
        );
        let actor = session.actor_context();
        drop(core);
        let db = Connection::open(&path).unwrap();
        let mut facts = Facts {
            draft: None,
            visible: true,
            revoked: false,
            trusted: true,
        };
        let domain = CoordinationDomain::new(&facts);
        let bot = domain
            .save_bot(
                &db,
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
                &db,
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
            scope_ref: "scope".into(),
            origin_ref: "choice".into(),
            origin_kind: "director".into(),
            bot_id: Some(bot.id),
            config_version: Some(bot.config_version),
            director_revision: Some(seat.revision),
            chat_id: None,
            task_id: None,
            reason: "复核资料".into(),
            impact: "仅提案".into(),
            uncertainty: None,
            evidence_refs: vec!["material".into()],
            as_of: NOW.into(),
            expires_at: END.into(),
            steps: vec![StepDraft {
                key: "one".into(),
                purpose: "核对资料".into(),
                target_ref: "goal".into(),
                input_refs: vec!["material".into()],
                after: vec![],
                return_scope_ref: "scope".into(),
                limit_ref: "limit".into(),
                expires_at: END.into(),
            }],
        });
        Self { path, actor, facts }
    }
    fn db(&self) -> Connection {
        Connection::open(&self.path).unwrap()
    }
    fn domain(&self) -> CoordinationDomain<'_> {
        CoordinationDomain::new(&self.facts)
    }
    fn propose(&self) -> CoordResult<ProposeCoordinationResult> {
        self.domain().propose_coordination(
            &self.db(),
            &self.actor,
            NOW,
            &ProposeCoordination {
                request_id: "first".into(),
                draft_ref: "draft-1".into(),
                supersedes_id: None,
                expected_revision: 0,
            },
        )
    }
    fn read(&self) -> ReadCoordinationResult {
        self.domain()
            .read_coordination(
                &self.db(),
                &self.actor,
                NOW,
                &ReadCoordination {
                    scope_ref: "scope".into(),
                    view: "proposals".into(),
                    target_ref: None,
                    page_ref: None,
                },
            )
            .unwrap()
    }
    fn choose(
        &self,
        id: &str,
        choice: &str,
        revision: i64,
    ) -> CoordResult<SelectCoordinationResult> {
        self.domain().select_coordination(
            &self.db(),
            &self.actor,
            NOW,
            &SelectCoordination {
                request_id: format!("{choice}-{revision}"),
                proposal_id: id.into(),
                expected_revision: revision,
                choice: choice.into(),
            },
        )
    }
    fn effects(&self, proposals: i64, changes: usize) {
        let db = self.db();
        let count = self
            .domain()
            .events(&db)
            .unwrap()
            .into_iter()
            .filter(|e| matches!(e.event, CoordinationEvent::CoordinationChanged(_)))
            .count();
        assert_eq!(count, changes);
        for (table, expected) in [
            ("coordination_proposal", proposals),
            ("coordination_step", proposals),
            ("project_tasks", 0),
            ("dispatch_grant", 0),
            ("dispatch_run", 0),
            ("coordination_step_run", 0),
            ("chat_attempts", 0),
        ] {
            let n: i64 = db
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(n, expected, "{table}");
        }
    }
}

#[test]
fn wave_b1_normal() {
    for select_first in [false, true] {
        let case = Case::new();
        let first = case.propose().unwrap();
        assert!(!first.replayed);
        let proposal = first.proposal;
        assert_eq!(proposal.state, PROP_OPEN);
        assert_eq!(proposal.origin_kind, "director");
        assert_eq!(proposal.evidence_refs, ["material"]);
        assert_eq!(first.steps[0].input_refs, proposal.evidence_refs);
        let id = &proposal.id;
        let revision = if select_first {
            let selected = case.choose(id, "select", 1).unwrap();
            assert!(!selected.dispatched && !selected.replayed);
            assert_eq!(selected.proposal.state, PROP_SELECTED);
            let replay = case.choose(id, "select", 1).unwrap();
            assert!(replay.replayed && !replay.dispatched);
            assert_eq!(replay.proposal, selected.proposal);
            assert_eq!(case.propose().unwrap().proposal, selected.proposal);
            selected.proposal.revision
        } else {
            proposal.revision
        };
        let withdrawn = case.choose(id, "withdraw", revision).unwrap();
        assert!(!withdrawn.dispatched && !withdrawn.replayed);
        assert_eq!(withdrawn.proposal.state, PROP_WITHDRAWN);
        assert_eq!(withdrawn.proposal.revision, revision + 1);
        let replay = case.choose(id, "withdraw", revision).unwrap();
        assert!(replay.replayed && !replay.dispatched);
        assert_eq!(replay.proposal, withdrawn.proposal);
        assert_eq!(case.propose().unwrap_err().code, code::REVISION_MISMATCH);
        assert!(case.choose(id, "select", revision + 1).is_err());
        assert_eq!(case.read().proposals, [withdrawn.proposal]);
        case.effects(1, if select_first { 3 } else { 2 });
    }
}

#[test]
fn wave_b1_reject() {
    let mut case = Case::new();
    let id = case.propose().unwrap().proposal.id;
    case.facts.trusted = false;
    assert!(case.propose().is_err());
    case.facts.trusted = true;
    case.facts.revoked = true;
    assert_eq!(case.propose().unwrap_err().code, code::NOT_PERMITTED);
    assert!(case.choose(&id, "select", 1).is_err());
    case.effects(1, 1);
    case.facts.revoked = false;
    let selected = case.choose(&id, "select", 1).unwrap();
    assert!(!selected.dispatched);
    case.facts.visible = false;
    let hidden = case.read();
    assert!(hidden.proposals.is_empty() && hidden.steps.is_empty() && hidden.sources.is_empty());
    assert_eq!(case.propose().unwrap_err().code, code::NOT_PERMITTED);
    for (choice, revision) in [("select", 1), ("withdraw", 2)] {
        let error = case.choose(&id, choice, revision).unwrap_err();
        assert_eq!(error.code, code::NOT_PERMITTED);
        let details = format!("{error:?}");
        assert!(!details.contains(&selected.proposal.reason));
        assert!(!details.contains("material"));
    }
    case.facts.visible = true;
    assert_eq!(
        case.choose(&id, "select", 1).unwrap().proposal,
        selected.proposal
    );
    case.effects(1, 2);
}
