use super::*;
use crate::coordination::ProposeCoordinationResult;

pub(super) fn request(id: &str, draft: &str) -> ProposeCoordination {
    ProposeCoordination {
        request_id: id.into(),
        draft_ref: draft.into(),
        supersedes_id: None,
        expected_revision: 0,
    }
}

fn manual(f: &Fixture, id: &str) -> CoordResult<ProposeCoordinationResult> {
    CoordinationDomain::new(&f.facts).propose_coordination(
        &f.core.db,
        &f.actor,
        NOW,
        &request(id, f.facts.draft_ref),
    )
}

fn create(f: &Fixture, ordinary: bool) -> CoordResult<ProposeCoordinationResult> {
    if ordinary {
        manual(f, "ordinary")
    } else {
        f.suggest(NOW, TOOLS, REVIEW).map(|p| p.saved)
    }
}

#[test]
fn structured_then_ordinary_same_or_different_source() {
    first_wins(false);
}

#[test]
fn ordinary_then_structured_same_or_different_source() {
    first_wins(true);
}

fn first_wins(ordinary: bool) {
    for different in [false, true] {
        let mut f = Fixture::new();
        let owner = f.actor.clone();
        let first = create(&f, ordinary).unwrap();
        let writes = f.core.db.total_changes();
        if different {
            f.actor.source_id = "second-window".into();
        }
        assert_exists(create(&f, !ordinary).unwrap_err());
        assert_exists(manual(&f, "fresh-id").unwrap_err());
        f.facts.proposal_visible = false;
        assert_exists(create(&f, !ordinary).unwrap_err());
        f.actor = owner;
        assert_eq!(
            create(&f, ordinary).unwrap_err(),
            crate::coordination::hidden()
        );
        f.facts.proposal_visible = true;
        let replay = create(&f, ordinary).unwrap();
        assert!(replay.replayed);
        assert_eq!(replay.proposal, first.proposal);
        assert_eq!(replay.steps, first.steps);
        assert_eq!(f.core.db.total_changes(), writes);
        assert_eq!(f.proposal_events(), 1);
        f.assert_effects(1, 1);
    }
}

#[test]
fn competing_entry_points_share_a_single_writer() {
    for other in ["window-a", "window-b"] {
        for ordinary in [true, false] {
            race([("window-a", ordinary), (other, !ordinary)]);
        }
    }
}

#[test]
fn neither_entry_reveals_existence_before_live_checks() {
    for ordinary in [true, false] {
        let mut f = Fixture::new();
        create(&f, ordinary).unwrap();
        let writes = f.core.db.total_changes();
        f.actor.source_id = "second-window".into();
        f.facts.trusted = false;
        assert_eq!(create(&f, !ordinary).unwrap_err().code, code::NOT_PERMITTED);
        f.facts.trusted = true;
        f.facts.inputs.get_mut("a").unwrap().readable = false;
        assert_eq!(
            create(&f, !ordinary).unwrap_err(),
            crate::coordination::hidden()
        );
        f.facts.inputs.get_mut("a").unwrap().readable = true;
        f.facts.visible = false;
        assert_eq!(
            create(&f, !ordinary).unwrap_err(),
            crate::coordination::hidden()
        );
        f.facts.visible = true;
        f.actor.account_id.clear();
        assert_eq!(create(&f, !ordinary).unwrap_err().code, code::INVALID);
        assert_eq!(f.core.db.total_changes(), writes);
        f.assert_effects(1, 1);
    }
}

#[test]
fn ordinary_non_director_keeps_request_id_semantics() {
    let mut f = Fixture::new();
    let draft = f.draft();
    draft.origin_kind = "local".into();
    draft.director_revision = None;
    draft.bot_id = None;
    draft.config_version = None;
    let first = manual(&f, "one").unwrap();
    let replay = manual(&f, "one").unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.proposal, first.proposal);
    let other = manual(&f, "two").unwrap();
    assert_ne!(other.proposal.id, first.proposal.id);
    assert!(!other.replayed);
    f.assert_effects(2, 2);
}

#[test]
fn same_version_cannot_supersede_the_winner() {
    for ordinary in [true, false] {
        let f = Fixture::new();
        let first = create(&f, ordinary).unwrap();
        let writes = f.core.db.total_changes();
        let replacement = ProposeCoordination {
            supersedes_id: Some(first.proposal.id.clone()),
            expected_revision: 1,
            ..request("replace", DRAFT)
        };
        let domain = CoordinationDomain::new(&f.facts);
        assert_exists(
            domain
                .propose_coordination(&f.core.db, &f.actor, NOW, &replacement)
                .unwrap_err(),
        );
        assert_eq!(create(&f, ordinary).unwrap().proposal, first.proposal);
        assert_eq!(f.core.db.total_changes(), writes);
        f.assert_effects(1, 1);
    }
}

#[test]
fn ordinary_requests_keep_global_ids_but_only_reserve_their_own_scope() {
    for ordinary in [true, false] {
        for dimension in ["profile", "account", "revision"] {
            let mut f = Fixture::new();
            create(&f, ordinary).unwrap();
            match dimension {
                "profile" => f.actor.profile_id = "another-profile".into(),
                "account" => f.actor.account_id = "another-account".into(),
                "revision" => f.facts.draft_ref = "selection-7@r2",
                _ => unreachable!(),
            }
            if ordinary {
                assert_eq!(
                    manual(&f, "ordinary").unwrap_err().code,
                    code::REQUEST_MISMATCH
                );
            }
            assert!(!create(&f, !ordinary).unwrap().replayed);
            f.assert_effects(2, 2);
        }
    }
}

#[test]
fn old_ordinary_receipt_blocks_new_sources_without_migrating_or_exposing_it() {
    let mut f = Fixture::new();
    let first = manual(&f, "old").unwrap();
    // Before the shared scope check ordinary receipts were (request, draft).
    let old_params = serde_json::to_string(&(request("old", DRAFT), f.draft())).unwrap();
    assert_eq!(
        f.core
            .db
            .execute(
                "UPDATE coordination_request SET params=?1 WHERE request_id='old'",
                [&old_params],
            )
            .unwrap(),
        1
    );
    let writes = f.core.db.total_changes();
    let replay = manual(&f, "old").unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.proposal, first.proposal);
    assert_exists(f.suggest(NOW, TOOLS, REVIEW).unwrap_err());
    f.actor.source_id = "window-b".into();
    assert_exists(manual(&f, "new").unwrap_err());
    assert_exists(f.suggest(NOW, TOOLS, REVIEW).unwrap_err());
    assert_eq!(f.core.db.total_changes(), writes);
    f.actor.profile_id = "independent".into();
    assert!(!f.suggest(NOW, TOOLS, REVIEW).unwrap().saved.replayed);
    f.assert_effects(2, 2);
}

#[test]
fn matching_an_internal_key_never_replays_another_entry_point() {
    for ordinary in [true, false] {
        let mut f = Fixture::new();
        let scoped = serde_json::to_string(&(
            "DirectorDraft",
            &f.actor.user_id,
            &f.actor.account_id,
            &f.actor.profile_id,
            DRAFT,
        ))
        .unwrap();
        if ordinary {
            let first = manual(&f, &scoped).unwrap();
            assert_eq!(manual(&f, &scoped).unwrap().proposal, first.proposal);
            assert_exists(f.suggest(NOW, TOOLS, REVIEW).unwrap_err());
        } else {
            f.suggest(NOW, TOOLS, REVIEW).unwrap();
            f.actor.source_id = "other".into();
            assert_exists(manual(&f, &scoped).unwrap_err());
        }
        f.assert_effects(1, 1);
    }
}

#[test]
fn ambiguous_old_identity_must_not_release_a_receipt() {
    let mut f = Fixture::new();
    f.actor.account_id = "one|two".into();
    manual(&f, "old").unwrap();
    let old_params = serde_json::to_string(&(request("old", DRAFT), f.draft())).unwrap();
    f.core
        .db
        .execute(
            "UPDATE coordination_request SET params=?1 WHERE request_id='old'",
            [&old_params],
        )
        .unwrap();
    let writes = f.core.db.total_changes();
    assert_eq!(
        manual(&f, "old").unwrap_err(),
        crate::coordination::hidden()
    );
    assert_exists(f.suggest(NOW, TOOLS, REVIEW).unwrap_err());
    f.actor.source_id.push_str("|one");
    f.actor.account_id = "two".into();
    assert_eq!(
        manual(&f, "old").unwrap_err(),
        crate::coordination::hidden()
    );
    assert_eq!(f.core.db.total_changes(), writes);
    f.assert_effects(1, 1);
}
