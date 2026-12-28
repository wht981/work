use super::{ContextReader, Exclusion, Selection, Stale};
use crate::chat::iso8601;
use crate::compose::MaterialsAccessAdapter;
use crate::materials::{MaterialsDomain, VersionObservation, KIND_TEXT};

mod fixture;
use fixture::{History, NOW};

#[test]
fn two_selected_only_one_approved_keeps_origin_and_never_sends() {
    let h = History::new();
    let before = h.history();
    let writes = h.core.db.total_changes();
    let pending = h.prepare();
    assert_eq!(pending.scope().source.source_id, "one");
    assert_eq!(pending.scope().target.source_id, "two");
    assert_ne!(
        pending.scope().source.session_id,
        pending.scope().target.session_id
    );
    assert_eq!(pending.included().collect::<Vec<_>>(), [&h.message]);
    assert_eq!(pending.excluded(), &[(1, Exclusion::NotApproved)]);
    let verified = h.reader().verify_context(pending).unwrap();
    assert_eq!(h.core.db.total_changes(), writes);
    assert_eq!(verified.scope.chat_id, h.chat);
    assert_eq!(verified.items, [(h.message.clone(), "选中🌿".into())]);
    assert_eq!(before, h.history());
    h.assert_no_actions();
}

#[test]
fn revoking_one_of_two_approvals_invalidates_the_whole_handoff() {
    let mut h = History::new();
    h.policy.allow_material = true;
    let pending = h.prepare();
    assert_eq!(pending.included().count(), 2);
    let before = h.history();
    h.policy.allow_material = false;
    assert!(matches!(h.reader().verify_context(pending), Err(Stale)));
    assert_eq!(before, h.history());
    h.assert_no_actions();
}

#[test]
fn replacement_version_cannot_carry_even_the_unchanged_first_message() {
    let mut h = History::new();
    h.policy.allow_material = true;
    let pending = h.prepare();
    assert_eq!(pending.included().count(), 2);
    let before = h.history();
    let access = MaterialsAccessAdapter::for_core(&h.core, &h.who, NOW);
    let materials = MaterialsDomain::with_access(&h.core.db, h.who.actor_id(), &access);
    materials
        .observe_material_version(
            &h.reference.material_id,
            &VersionObservation {
                version_id: "replacement".into(),
                content_id: "changed".into(),
                kind: KIND_TEXT.into(),
                content: Some("新版绝不沿用旧选区".into()),
                seq: 2,
                observed_at: iso8601(NOW + 1),
                location_id: None,
                repository_id: None,
                commit_id: None,
                relative_id: None,
            },
        )
        .unwrap();
    assert!(matches!(h.reader().verify_context(pending), Err(Stale)));
    assert_eq!(h.prepare().excluded(), &[(1, Exclusion::VersionChanged)]);
    assert_eq!(before, h.history());
    h.assert_no_actions();
}

#[test]
fn changing_target_or_switching_back_requires_a_new_selection() {
    let mut h = History::new();
    let before = h.history();
    let pending = h.prepare();
    let old = h.policy.current.target_session_id.clone();
    h.policy
        .current
        .target_session_id
        .clone_from(&h.other_target);
    assert!(matches!(h.reader().verify_context(pending), Err(Stale)));
    h.policy.current.target_session_id = old;
    let pending = h.prepare();
    h.policy.current.selection += 2;
    assert!(matches!(h.reader().verify_context(pending), Err(Stale)));
    assert_eq!(before, h.history());
    h.assert_no_actions();
}

#[test]
fn readable_does_not_mean_disclosable_and_later_grants_cannot_expand_a_plan() {
    let mut h = History::new();
    let read_only = h.who.clone().without_permission("disclose");
    let reader = || ContextReader {
        principal: &read_only,
        ..h.reader()
    };
    let pending = reader()
        .prepare_context(&h.chat, &h.selected(), Some("permit"))
        .unwrap();
    assert_eq!(pending.included().count(), 0);
    assert_eq!(
        pending.excluded(),
        &[(0, Exclusion::NotApproved), (1, Exclusion::NotApproved)]
    );
    assert!(matches!(reader().verify_context(pending), Err(Stale)));
    for id in [None, Some(""), Some("other")] {
        let pending = h
            .reader()
            .prepare_context(&h.chat, &h.selected(), id)
            .unwrap();
        assert_eq!(pending.included().count(), 0);
    }
    let pending = h.prepare();
    h.policy.allow_material = true;
    let verified = h.reader().verify_context(pending).unwrap();
    assert_eq!(verified.items.len(), 1);
    assert_eq!(verified.items[0].0, h.message);
    let verified = h.reader().verify_context(h.prepare()).unwrap();
    assert_eq!(
        verified.items[1],
        (Selection::Material(h.reference.clone()), "许可片段".into())
    );
    h.assert_no_actions();
}

#[test]
fn same_native_number_is_no_proof_of_message_ownership() {
    let mut h = History::new();
    let before = h.history();
    let pending = h.prepare();
    h.policy.origin = Some(h.policy.current.target_session_id.clone());
    assert!(matches!(h.reader().verify_context(pending), Err(Stale)));
    for origin in [h.policy.origin.clone(), None] {
        h.policy.origin = origin;
        let pending = h.prepare();
        assert_eq!(pending.included().count(), 0);
        assert_eq!(pending.excluded()[0], (0, Exclusion::Unavailable));
    }
    assert_eq!(before, h.history());
    h.assert_no_actions();
}

#[test]
fn withdrawn_source_or_replaced_permission_never_revives_old_selection() {
    let mut h = History::new();
    let before = h.history();
    let pending = h.prepare();
    h.policy.revision += 1;
    assert!(matches!(h.reader().verify_context(pending), Err(Stale)));
    let pending = h.prepare();
    h.core.harness_revoke_read_grant("read-one").unwrap();
    assert!(matches!(h.reader().verify_context(pending), Err(Stale)));
    assert!(matches!(
        h.reader()
            .prepare_context(&h.chat, &h.selected(), Some("permit")),
        Err(Stale)
    ));
    assert_eq!(before, h.history());
    h.assert_no_actions();
}

#[test]
fn expired_permission_or_a_different_principal_cannot_verify_the_same_plan() {
    let h = History::new();
    let before = h.history();
    let expired = ContextReader {
        now: NOW + 100,
        ..h.reader()
    };
    assert!(matches!(expired.verify_context(h.prepare()), Err(Stale)));
    for principal in [
        h.who.clone().without_permission("read"),
        h.who.clone().without_permission("disclose"),
        h.who.clone().with_grant_expiry(1, NOW),
        h.who.clone().with_grant_expiry(2, NOW + 10),
        h.who.clone().with_purpose("another-use"),
        h.who.clone().as_bot_actor("person"),
    ] {
        let reader = ContextReader {
            principal: &principal,
            ..h.reader()
        };
        assert!(matches!(reader.verify_context(h.prepare()), Err(Stale)));
    }
    assert_eq!(before, h.history());
    h.assert_no_actions();
}

#[test]
fn a_restored_target_does_not_revalidate_its_earlier_selection() {
    use crate::harness::AvailabilitySignal::{Lost, Recovered};
    let mut h = History::new();
    let pending = h.prepare();
    let target = &h.policy.current.target_session_id;
    h.core
        .harness_note_availability(target, Lost, true)
        .unwrap();
    assert!(matches!(
        h.reader()
            .prepare_context(&h.chat, &h.selected(), Some("permit")),
        Err(Stale)
    ));
    h.core
        .harness_note_availability(target, Recovered, true)
        .unwrap();
    assert!(matches!(h.reader().verify_context(pending), Err(Stale)));
    assert_eq!(h.prepare().included().count(), 1);
    h.assert_no_actions();
}

#[test]
fn unavailable_material_is_not_exported_from_a_cached_preview() {
    let mut h = History::new();
    h.policy.allow_material = true;
    let pending = h.prepare();
    let access = MaterialsAccessAdapter::for_core(&h.core, &h.who, NOW);
    let materials = MaterialsDomain::with_access(&h.core.db, h.who.actor_id(), &access);
    materials
        .observe_source_state(
            &h.reference.source_id,
            1,
            crate::materials::STATE_UNAVAILABLE,
        )
        .unwrap();
    assert!(matches!(h.reader().verify_context(pending), Err(Stale)));
    assert_eq!(h.prepare().excluded(), &[(1, Exclusion::Unavailable)]);
    h.assert_no_actions();
}

#[test]
fn ranges_are_exact_and_duplicate_references_are_not_repeated() {
    let h = History::new();
    let range = |start, end| {
        let Selection::Message { id, revision, .. } = &h.message else {
            unreachable!()
        };
        Selection::Message {
            id: id.clone(),
            revision: *revision,
            start,
            end,
        }
    };
    let selected = [
        range(1, 4), // Split the surrogate pair.
        range(-1, 1),
        range(1, 7),
        range(1, 1),
        range(0, 5), // Valid but broader than the approved range.
        h.message.clone(),
        h.message.clone(),
    ];
    let pending = h
        .reader()
        .prepare_context(&h.chat, &selected, Some("permit"))
        .unwrap();
    assert_eq!(
        pending.excluded(),
        &[
            (0, Exclusion::InvalidRange),
            (1, Exclusion::InvalidRange),
            (2, Exclusion::InvalidRange),
            (3, Exclusion::InvalidRange),
            (4, Exclusion::NotApproved),
            (6, Exclusion::Duplicate),
        ]
    );
    let verified = h.reader().verify_context(pending).unwrap();
    assert_eq!(verified.items, [(h.message.clone(), "选中🌿".into())]);
    h.assert_no_actions();
}

#[test]
fn a_reference_cannot_change_the_original_source_or_selected_range() {
    let mut h = History::new();
    h.policy.allow_material = true;
    let mut wrong_source = h.reference.clone();
    wrong_source.source_id = "other".into();
    let mut widened = h.reference.clone();
    widened.start = Some(0);
    let pending = h
        .reader()
        .prepare_context(
            &h.chat,
            &[
                Selection::Material(wrong_source),
                Selection::Material(widened),
            ],
            Some("permit"),
        )
        .unwrap();
    assert_eq!(
        pending.excluded(),
        &[
            (0, Exclusion::VersionChanged),
            (1, Exclusion::VersionChanged)
        ]
    );
    assert_eq!(pending.included().count(), 0);
    h.assert_no_actions();
}
