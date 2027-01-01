#[path = "wave_b1/facts.rs"]
mod facts;

use facts::Facts;
use handoff::api::chat::{CreateChat, Message, SaveMessage};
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
const TEXT: &str = "只供离线测试的原话，不能自动派发";

struct Case {
    path: PathBuf,
    actor: ActorContext,
    selected: Message,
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
        let auth = session.chat_auth();
        let selected = core.with_chat(&session, 1798624800, None, None, |chat| {
            let created = chat
                .create_chat(
                    &auth,
                    &CreateChat {
                        request_id: "new".into(),
                        title: "offline".into(),
                        source_chat_id: None,
                        expected_revision: None,
                        cutoff_message_id: None,
                        cutoff_revision: None,
                        reference_ids: vec![],
                    },
                )
                .unwrap()
                .chat;
            chat.save_message(
                &auth,
                &SaveMessage {
                    request_id: "save".into(),
                    chat_id: created.id,
                    expected_revision: created.revision,
                    text: TEXT.into(),
                    reference_ids: vec![],
                    target_id: None,
                    draft_revision: None,
                },
            )
            .unwrap()
            .message
        });
        drop(core);
        let db = Connection::open(&path).unwrap();
        let mut facts = Facts {
            draft: None,
            chat: selected.chat_id.clone(),
            message: selected.id.clone(),
            revision: selected.revision,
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
            chat_id: Some(selected.chat_id.clone()),
            task_id: None,
            reason: "需要整理".into(),
            impact: "仅提案".into(),
            uncertainty: None,
            evidence_refs: vec![selected.id.clone()],
            as_of: NOW.into(),
            expires_at: END.into(),
            steps: vec![StepDraft {
                key: "one".into(),
                purpose: "整理清单".into(),
                target_ref: "goal".into(),
                input_refs: vec![selected.id.clone()],
                after: vec![],
                return_scope_ref: "scope".into(),
                limit_ref: "limit".into(),
                expires_at: END.into(),
            }],
        });
        Self {
            path,
            actor,
            selected,
            facts,
        }
    }
    fn db(&self) -> Connection {
        Connection::open(&self.path).unwrap()
    }
    fn domain(&self) -> CoordinationDomain<'_> {
        CoordinationDomain::new(&self.facts)
    }
    fn propose(&self) -> CoordResult<String> {
        self.domain().propose_task_from_message(
            &Core::open(&self.path).unwrap(),
            &self.actor,
            NOW,
            "draft-1",
            &self.selected,
            &["read"],
        )
    }

    fn unbound(&self) -> CoordResult<String> {
        self.domain()
            .propose_coordination(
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
            .map(|r| r.proposal.id)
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
    fn select(&self, id: &str) -> CoordResult<SelectCoordinationResult> {
        self.domain().select_coordination(
            &self.db(),
            &self.actor,
            NOW,
            &SelectCoordination {
                request_id: "choose".into(),
                proposal_id: id.into(),
                expected_revision: 1,
                choice: "select".into(),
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
    let case = Case::new();
    let id = case.propose().unwrap();
    assert_eq!(case.propose().unwrap(), id);
    let result = case.read();
    assert_eq!(result.proposals.len(), 1);
    let proposal = &result.proposals[0];
    assert_eq!(proposal.id, id);
    assert_eq!(proposal.chat_id.as_ref(), Some(&case.selected.chat_id));
    assert_eq!(proposal.state, PROP_OPEN);
    assert_eq!(proposal.evidence_refs, [case.selected.id.clone()]);
    assert_eq!(result.steps[0].input_refs, proposal.evidence_refs);
    assert!(!format!("{result:?}").contains(TEXT));
    case.effects(1, 1);
    let choice = case.select(&id).unwrap();
    assert!(!choice.dispatched);
    assert_eq!(choice.proposal.state, PROP_SELECTED);
    assert_eq!(case.propose().unwrap(), id);
    case.effects(1, 2);
}

#[test]
fn wave_b1_reject() {
    let mut case = Case::new();
    assert!(case.unbound().is_err());
    case.facts.revision += 1;
    assert_eq!(
        case.propose().unwrap_err().code,
        handoff::api::code::REVISION_MISMATCH
    );
    case.facts.revision -= 1;
    case.effects(0, 0);
    let id = case.propose().unwrap();
    case.facts.visible = false;
    assert!(case.read().proposals.is_empty());
    assert!(case.propose().is_err());
    assert!(case.select(&id).is_err());
    case.facts.visible = true;
    case.facts.revision += 1;
    assert!(case.propose().is_err(), "旧消息版本不应取回提案");
    case.selected.revision += 1;
    assert!(case.propose().is_err(), "不得用新版替换原始选择");
    case.selected.revision -= 1;
    case.facts.revision -= 1;
    case.facts.revoked = true;
    assert_eq!(
        case.propose().unwrap_err().code,
        handoff::api::code::AUTHORIZATION_WITHDRAWN
    );
    case.facts.revoked = false;
    case.facts.trusted = false;
    assert!(case.propose().is_err());
    case.facts.trusted = true;
    let actor = case.actor.clone();
    case.actor.source_id = "old-window".into();
    assert!(case.propose().is_err());
    case.actor = actor;
    assert_eq!(case.propose().unwrap(), id);
    case.effects(1, 1);
    assert!(!case.select(&id).unwrap().dispatched);
    case.facts.visible = false;
    assert!(case.select(&id).is_err());
    assert!(case.propose().is_err());
    case.effects(1, 2);
}

#[test]
fn only_the_explicit_message_and_one_step_are_accepted() {
    let mut case = Case::new();
    let original = case.selected.clone();
    case.selected.id = "some-other-message".into();
    assert!(case.propose().is_err());
    case.selected = original;
    case.selected.chat_id = "other-chat".into();
    assert!(case.propose().is_err());
    case.selected.chat_id = case.facts.chat.clone();
    case.actor.actor_kind = "bot".into();
    assert!(case.propose().is_err());
    case.actor.actor_kind = "user".into();
    let draft = case.facts.draft.as_mut().unwrap();
    draft.steps.push(draft.steps[0].clone());
    assert!(case.propose().is_err());
    let draft = case.facts.draft.as_mut().unwrap();
    draft.steps.pop();
    draft.steps[0].input_refs.clear();
    assert!(case.propose().is_err());
    case.effects(0, 0);
}
