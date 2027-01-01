use super::*;
use handoff::api::coordination::CoordinationProposal;

mod uniqueness;

impl Fixture {
    fn select(
        &self,
        proposal_id: &str,
        expected_revision: i64,
    ) -> CoordResult<crate::coordination::SelectCoordinationResult> {
        CoordinationDomain::new(&self.facts).select_coordination(
            &self.core.db,
            &self.actor,
            NOW,
            &SelectCoordination {
                request_id: format!("choose-{proposal_id}-{expected_revision}"),
                proposal_id: proposal_id.into(),
                expected_revision,
                choice: "select".into(),
            },
        )
    }
}

#[test]
fn superseded_proposal_cannot_be_selected_or_replayed() {
    let mut f = Fixture::new();
    let first = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved;
    f.facts.draft_ref = "selection-7@r2";
    f.draft().steps[0].target_ref = "other".into();
    let replacement = CoordinationDomain::new(&f.facts)
        .propose_coordination(
            &f.core.db,
            &f.actor,
            NOW,
            &ProposeCoordination {
                request_id: "replace".into(),
                draft_ref: f.facts.draft_ref.into(),
                supersedes_id: Some(first.proposal.id.clone()),
                expected_revision: 1,
            },
        )
        .unwrap();
    f.facts.draft_ref = DRAFT;
    f.draft().steps[0].target_ref = "review".into();
    assert_ne!(replacement.proposal.id, first.proposal.id);
    for rev in [1, 2] {
        assert!(f.select(&first.proposal.id, rev).is_err());
    }
    assert_eq!(
        f.suggest(NOW, TOOLS, REVIEW).unwrap_err().code,
        code::REVISION_MISMATCH
    );
    assert_eq!(f.proposal_events(), 3);
    f.assert_effects(2, 2);
}

#[test]
fn duplicate_inputs_cannot_differ_between_preview_and_saved_steps() {
    let mut f = Fixture::new();
    f.draft().steps[0].input_refs.push("a".into());
    let raw = REVIEW.replace(r#"["a"]"#, r#"["a","a"]"#);
    assert!(f.suggest(NOW, TOOLS, &raw).is_err());
    f.assert_effects(0, 0);
}

#[test]
fn review_cannot_attach_unmapped_evidence() {
    let mut f = Fixture::new();
    f.draft().evidence_refs.push("b".into());
    let raw = REVIEW.replace(
        r#""version":"A"}"#,
        r#""version":"A"},{"id":"b","version":"B"}"#,
    );
    assert!(f.suggest(NOW, TOOLS, &raw).is_err());
    f.assert_effects(0, 0);
}

#[test]
fn replaced_step_cannot_be_selected() {
    let f = Fixture::new();
    let first = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved;
    f.core
        .db
        .execute(
            "UPDATE coordination_step SET target_ref='other' WHERE id=?1",
            [&first.steps[0].id],
        )
        .unwrap();
    assert!(f.select(&first.proposal.id, 1).is_err());
    assert!(f.suggest(NOW, TOOLS, REVIEW).is_err());
    f.assert_effects(1, 1);
}

#[test]
fn replaced_draft_cannot_be_selected() {
    let mut f = Fixture::new();
    let first = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved;
    f.draft().steps[0].target_ref = "other".into();
    assert!(f.select(&first.proposal.id, 1).is_err());
    f.assert_effects(1, 1);
}

#[test]
fn changed_input_before_selection() {
    let mut f = Fixture::new();
    let first = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved;
    f.facts.inputs.get_mut("a").unwrap().version = "A2".into();
    assert_eq!(
        f.validate(&first, TOOLS).unwrap_err().code,
        code::REVISION_MISMATCH
    );
    assert_eq!(f.proposal_events(), 1);
    f.assert_effects(1, 1);
}

impl Fixture {
    fn validate(
        &self,
        saved: &crate::coordination::ProposeCoordinationResult,
        tools: &[&str],
    ) -> CoordResult<()> {
        self.validate_proposal(&saved.proposal, tools)
    }

    fn validate_proposal(
        &self,
        proposal: &CoordinationProposal,
        tools: &[&str],
    ) -> CoordResult<()> {
        let tx = self.core.db.unchecked_transaction().unwrap();
        CoordinationDomain::new(&self.facts).validate_director_selection(
            &tx,
            &self.actor,
            NOW,
            proposal,
            tools,
        )
    }
    fn submit(
        &self,
        original: &super::super::input::DirectorInput,
        candidate: &str,
    ) -> CoordResult<DirectorSuggestion> {
        CoordinationDomain::new(&self.facts).propose_director_intent(
            &self.core.db,
            &self.actor,
            NOW,
            original,
            TOOLS,
            candidate,
        )
    }
}

#[test]
fn original_actor_tool_and_draft_cannot_be_substituted_by_a_valid_candidate() {
    let mut f = Fixture::new();
    let original = f.original(TOOLS).unwrap();
    let read_only = f.original(&["read"]).unwrap();
    assert!(f.submit(&read_only, REVIEW).is_err());
    let actor = f.actor.clone();
    f.actor.account_id = "other-account".into();
    assert!(f.submit(&original, REVIEW).is_err());
    f.actor = actor;
    let draft = f.draft().clone();
    f.draft().steps[0].target_ref = "other".into();
    assert!(f
        .submit(
            &original,
            &REVIEW.replace(r#""id":"review""#, r#""id":"other""#)
        )
        .is_err());
    *f.draft() = draft.clone();
    f.draft().steps[0].input_refs = vec!["b".into()];
    f.draft().evidence_refs = vec!["b".into()];
    assert!(f
        .submit(
            &original,
            &REVIEW
                .replace(r#""a""#, r#""b""#)
                .replace(r#""A""#, r#""B""#)
        )
        .is_err());
    *f.draft() = draft;
    f.facts.trusted = false;
    assert!(f.submit(&original, REVIEW).is_err());
    f.facts.trusted = true;
    f.assert_effects(0, 0);
    assert!(!f.submit(&original, REVIEW).unwrap().saved.replayed);
    f.assert_effects(1, 1);
}

#[test]
fn updated_live_versions_and_candidate_cannot_replace_the_original_selection() {
    let mut f = Fixture::new();
    let original = f.original(TOOLS).unwrap();
    f.facts.inputs.get_mut("a").unwrap().version = "A2".into();
    assert_eq!(
        f.submit(&original, &REVIEW.replace(r#""A""#, r#""A2""#))
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
    f.facts.inputs.get_mut("a").unwrap().version = "A".into();
    f.facts.target.version = Some("D".into());
    assert_eq!(
        f.submit(&original, &REVIEW.replace(r#""C""#, r#""D""#))
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
    f.assert_effects(0, 0);
}

#[test]
fn preselection_compares_live_authority_origin_and_target_without_writes() {
    let mut f = Fixture::new();
    let first = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved;
    f.validate(&first, TOOLS).unwrap();
    assert!(f.validate(&first, &["read"]).is_err());
    f.facts.trusted = false;
    assert!(f.validate(&first, TOOLS).is_err());
    f.facts.trusted = true;
    f.facts.target.version = Some("D".into());
    assert!(f.validate(&first, TOOLS).is_err());
    f.facts.target.version = Some("C".into());
    f.facts.inputs.get_mut("a").unwrap().revoked = true;
    assert!(f.validate(&first, TOOLS).is_err());
    f.facts.inputs.get_mut("a").unwrap().revoked = false;
    f.actor.profile_id = "other-profile".into();
    assert!(f.validate(&first, TOOLS).is_err());
    assert_eq!(f.proposal_events(), 1);
    f.assert_effects(1, 1);
}

#[test]
fn forged_origin_or_missing_original_identity_never_binds() {
    let mut f = Fixture::new();
    f.draft().origin_ref = "run-claimed-by-material".into();
    assert!(f.original(TOOLS).is_err());
    f.draft().origin_ref = "selection-7".into();
    f.actor.profile_id.clear();
    assert!(f.original(TOOLS).is_err());
    assert_eq!(f.proposal_events(), 0);
    f.assert_effects(0, 0);
}

#[test]
fn modified_proposal_or_missing_creation_link_fails_closed() {
    for corrupt in [
        "UPDATE coordination_proposal SET origin_ref='forged'",
        "DELETE FROM coordination_request WHERE action='DirectorProposal'",
        "DELETE FROM coordination_request WHERE action='ProposeCoordination'",
    ] {
        let f = Fixture::new();
        let first = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved;
        assert_eq!(f.core.db.execute(corrupt, []).unwrap(), 1);
        assert!(f.validate(&first, TOOLS).is_err());
        assert_eq!(
            f.select(&first.proposal.id, 1).unwrap_err().code,
            code::REVISION_MISMATCH
        );
        f.assert_effects(1, 1);
    }
}

#[test]
fn creation_link_failure_rolls_back_proposal_event_and_steps() {
    let f = Fixture::new();
    f.core
        .db
        .execute_batch(
            "
        CREATE TEMP TRIGGER fail_link BEFORE INSERT ON coordination_request
        WHEN NEW.action = 'DirectorProposal'
        BEGIN SELECT RAISE(ABORT, 'offline link failure'); END;
    ",
        )
        .unwrap();
    assert_eq!(
        f.suggest(NOW, TOOLS, REVIEW).unwrap_err().code,
        code::TEMPORARILY_UNAVAILABLE
    );
    f.assert_effects(0, 0);
    assert_eq!(f.proposal_events(), 0);
    f.core.db.execute_batch("DROP TRIGGER fail_link").unwrap();
    let first = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved;
    assert!(!first.replayed);
    f.validate(&first, TOOLS).unwrap();
    assert!(f.suggest(NOW, TOOLS, REVIEW).unwrap().saved.replayed);
    assert_eq!(f.proposal_events(), 1);
    f.assert_effects(1, 1);
}

#[test]
fn director_receipts_recheck_access_without_reactivating_withdrawn_proposals() {
    for select_first in [false, true] {
        let mut f = Fixture::new();
        let open = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved.proposal;
        f.validate_proposal(&open, TOOLS).unwrap();
        let before = if select_first {
            let chosen = f.select(&open.id, open.revision).unwrap();
            let replay = f.select(&open.id, open.revision).unwrap();
            assert!(replay.replayed && !replay.dispatched);
            assert_eq!(chosen.proposal, replay.proposal);
            assert!(f.validate_proposal(&open, TOOLS).is_err());
            chosen.proposal
        } else {
            open
        };
        check_live_receipt(&mut f, &before);
        let domain = CoordinationDomain::new(&f.facts);
        let request = SelectCoordination {
            request_id: "withdraw-review".into(),
            proposal_id: before.id.clone(),
            expected_revision: before.revision,
            choice: "withdraw".into(),
        };
        let withdraw = || {
            domain
                .select_coordination(&f.core.db, &f.actor, NOW, &request)
                .unwrap()
        };
        let result = withdraw();
        assert!(!result.replayed && !result.dispatched);
        let withdrawn = result.proposal;
        assert_eq!(withdrawn.state, crate::coordination::PROP_WITHDRAWN);
        assert_eq!(withdrawn.revision, before.revision + 1);
        let replay = withdraw();
        assert!(replay.replayed && !replay.dispatched);
        assert_eq!(replay.proposal, withdrawn);
        assert!(domain.director_content_stale(&f.core.db, &withdrawn));
        assert!(f.validate_proposal(&before, TOOLS).is_err());
        assert!(f.select(&withdrawn.id, withdrawn.revision).is_err());
        assert_eq!(
            f.suggest(NOW, TOOLS, REVIEW).unwrap_err().code,
            code::REVISION_MISMATCH
        );
        check_live_receipt(&mut f, &withdrawn);
        assert_eq!(f.proposal_events(), withdrawn.revision);
        f.assert_effects(1, 1);
    }
}

fn check_live_receipt(f: &mut Fixture, proposal: &CoordinationProposal) {
    let changes = f.core.db.total_changes();
    let validate = |f: &Fixture| f.validate_proposal(proposal, TOOLS);
    validate(f).unwrap();
    f.facts.proposal_visible = false;
    assert_eq!(validate(f).unwrap_err(), crate::coordination::hidden());
    f.facts.proposal_visible = true;
    let source = std::mem::replace(&mut f.actor.source_id, "old-window".into());
    assert_eq!(validate(f).unwrap_err(), crate::coordination::hidden());
    f.actor.source_id = source;
    f.facts.inputs.get_mut("a").unwrap().revoked = true;
    assert_eq!(validate(f).unwrap_err().code, code::AUTHORIZATION_WITHDRAWN);
    f.facts.inputs.get_mut("a").unwrap().revoked = false;
    f.facts.inputs.get_mut("a").unwrap().version = "A2".into();
    assert_eq!(validate(f).unwrap_err().code, code::REVISION_MISMATCH);
    f.facts.inputs.get_mut("a").unwrap().version = "A".into();
    validate(f).unwrap();
    assert_eq!(f.core.db.total_changes(), changes);
}

#[test]
fn director_receipt_rejects_an_impossible_stored_revision() {
    let f = Fixture::new();
    let mut p = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved.proposal;
    for (state, revision) in [
        (crate::coordination::PROP_OPEN, 2),
        (crate::coordination::PROP_SELECTED, 3),
        (crate::coordination::PROP_WITHDRAWN, 1),
        (crate::coordination::PROP_WITHDRAWN, 4),
        (crate::coordination::PROP_STALE, 2),
    ] {
        p.state = state.into();
        p.revision = revision;
        assert_eq!(
            f.core
                .db
                .execute(
                    "UPDATE coordination_proposal SET state=?1, revision=?2 WHERE id=?3",
                    rusqlite::params![state, revision, p.id],
                )
                .unwrap(),
            1
        );
        assert_eq!(
            f.validate_proposal(&p, TOOLS).unwrap_err().code,
            code::REVISION_MISMATCH
        );
    }
}
