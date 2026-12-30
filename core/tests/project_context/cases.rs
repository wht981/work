use super::fixture::{self, Fixture, Sink};
use super::project;
use project::{Error, ProjectContext};
use records::materials::Failure;

#[test]
fn p7_c07_normal() {
    let f = Fixture::new("normal");
    let mut slot = ProjectContext::default();
    let sink = Sink::default();
    let preview = slot.preview(&f.live()).unwrap();
    let scope = preview.scope();
    assert_eq!(scope.project_id, f.choice.project_id);
    assert_eq!(scope.reference, f.choice.reference);
    assert_eq!(scope.target.account_id, "second");
    assert_eq!(scope.target_session, f.choice.target_session);
    assert_eq!(scope.bot, Some(("bot".into(), 7)));
    assert_eq!(scope.text, "选🌱段");
    assert_eq!(sink.authorized.get(), 0);
    f.assert_local(None);
    slot.confirm(&f.live(), &preview, scope).unwrap();
    assert_eq!(sink.authorized.get(), 0);
    f.assert_local(None);
    let out = slot.handoff(&f.live(), &preview, &sink).unwrap();
    assert_eq!(out.reference_id, scope.reference.id);
    assert_eq!(out.destination_id, scope.target_session);
    assert_eq!(sink.authorized.get(), 1);
    assert_eq!(sink.delivered.borrow().len(), 1);
    let sent = sink.delivered.borrow();
    assert_eq!(sent[0].text, "选🌱段");
    assert_eq!(sent[0].version_id, scope.reference.version_id);
    assert_eq!(sent[0].destination_id, scope.target_session);
    assert_eq!(sent[0].purpose_id, "work");
    assert_eq!(sent[0].run_id, None);
    assert_eq!(slot.handoff(&f.live(), &preview, &sink), Err(Error::Stale));
    f.assert_local(Some("delivered"));
}

#[test]
fn p7_c07_reject() {
    let mut f = Fixture::new("reject");
    let mut slot = ProjectContext::default();
    let sink = Sink::default();
    let old = slot.preview(&f.live()).unwrap();
    assert_eq!(
        slot.handoff(&f.live(), &old, &sink),
        Err(Error::Unconfirmed)
    );
    let preview = slot.preview(&f.live()).unwrap();
    assert_eq!(
        slot.confirm(&f.live(), &old, old.scope()),
        Err(Error::Stale)
    );
    let mut wider = preview.scope().clone();
    wider.reference.start = Some(0);
    assert_eq!(slot.confirm(&f.live(), &preview, &wider), Err(Error::Stale));
    let preview = f.confirmed(&mut slot);
    slot.cancel(&preview).unwrap();
    assert_eq!(slot.handoff(&f.live(), &preview, &sink), Err(Error::Stale));
    let preview = f.confirmed(&mut slot);
    f.choice.bot = Some(("bot".into(), 8));
    assert_eq!(slot.handoff(&f.live(), &preview, &sink), Err(Error::Stale));
    f.choice.bot = Some(("bot".into(), 7));
    assert_eq!(slot.handoff(&f.live(), &preview, &sink), Err(Error::Stale));
    let preview = f.confirmed(&mut slot);
    f.choice.target_session = f.other.clone();
    assert_eq!(slot.handoff(&f.live(), &preview, &sink), Err(Error::Stale));
    let preview = f.confirmed(&mut slot);
    f.revoke();
    assert!(slot.handoff(&f.live(), &preview, &sink).is_err());
    assert!(slot.preview(&f.live()).is_err());
    assert_eq!(sink.authorized.get(), 0);
    assert!(sink.delivered.borrow().is_empty());
    f.assert_local(None);
}

#[test]
fn approval_is_separate_and_checked_again_after_the_materials_transaction() {
    let f = Fixture::new("approval");
    let mut slot = ProjectContext::default();
    let preview = slot.preview(&f.live()).unwrap();
    f.approval.set(0);
    assert_eq!(
        slot.confirm(&f.live(), &preview, preview.scope()),
        Err(Error::Denied)
    );
    f.approval.set(1);
    let preview = f.confirmed(&mut slot);
    f.approval.set(2);
    let sink = Sink {
        revoke: Some(f.approval.clone()),
        ..Default::default()
    };
    assert_eq!(slot.handoff(&f.live(), &preview, &sink), Err(Error::Stale));
    assert_eq!(sink.authorized.get(), 0);
    let preview = f.confirmed(&mut slot);
    assert_eq!(
        slot.handoff(&f.live(), &preview, &sink),
        Err(Error::Disclosure(Failure::Revoked))
    );
    assert_eq!(sink.authorized.get(), 1);
    assert!(sink.delivered.borrow().is_empty());
    f.assert_local(Some("revoked"));
}

#[test]
fn version_or_location_drift_does_not_disclose_a_cached_excerpt() {
    let mut f = Fixture::new("drift");
    let mut slot = ProjectContext::default();
    let sink = Sink::default();
    let preview = f.confirmed(&mut slot);
    f.choice.read_revision += 1;
    assert_eq!(slot.handoff(&f.live(), &preview, &sink), Err(Error::Stale));
    let preview = f.confirmed(&mut slot);
    f.replace();
    assert_eq!(slot.handoff(&f.live(), &preview, &sink), Err(Error::Stale));
    assert!(slot.preview(&f.live()).is_err());
    assert_eq!(sink.authorized.get(), 0);
    f.assert_local(None);
}

#[test]
fn unknown_receipt_reopens_without_a_second_delivery() {
    let mut f = Fixture::new("unknown");
    let mut slot = ProjectContext::default();
    let sink = Sink {
        unknown: true,
        ..Default::default()
    };
    let preview = f.confirmed(&mut slot);
    assert_eq!(
        slot.handoff(&f.live(), &preview, &sink),
        Err(Error::Disclosure(Failure::Unknown))
    );
    f.reopen();
    let mut reopened = ProjectContext::default();
    assert_eq!(
        reopened.handoff(&f.live(), &preview, &sink),
        Err(Error::Stale)
    );
    let duplicate = f.confirmed(&mut reopened);
    assert_eq!(
        reopened.handoff(&f.live(), &duplicate, &sink),
        Err(Error::Disclosure(Failure::Unknown))
    );
    f.choice.bot = Some(("other".into(), 3));
    let changed = f.confirmed(&mut reopened);
    assert!(matches!(
        reopened.handoff(&f.live(), &changed, &sink),
        Err(Error::Disclosure(Failure::Conflict(_)))
    ));
    assert_eq!(sink.authorized.get(), 1);
    assert_eq!(sink.delivered.borrow().len(), 1);
    f.assert_local(Some("unknown"));
}

#[test]
fn a_same_name_project_or_missing_link_cannot_supply_the_reference() {
    use handoff::api::project::{CreateProject, SetProjectLink};
    let mut f = Fixture::new("project");
    let sink = Sink::default();
    let mut slot = ProjectContext::default();
    let original = f.choice.project_id.clone();
    let old = f.confirmed(&mut slot);
    f.choice.project_id = f
        .core
        .compose_create_project(
            &f.who,
            &CreateProject {
                request_id: "other".into(),
                name: "同名".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap()
        .id;
    assert_ne!(f.choice.project_id, original);
    assert_eq!(slot.handoff(&f.live(), &old, &sink), Err(Error::Denied));
    assert!(matches!(slot.preview(&f.live()), Err(Error::Denied)));
    f.choice.project_id = original;
    let preview = f.confirmed(&mut slot);
    let link = SetProjectLink {
        request_id: "remove".into(),
        project_id: f.choice.project_id.clone(),
        expected_revision: preview.scope().project_revision,
        target_kind: "Source".into(),
        target_id: f.choice.reference.source_id.clone(),
        target_revision: 1,
        linked: false,
    };
    let removed = f.core.compose_set_project_link(&f.who, &link).unwrap();
    assert!(matches!(
        ProjectContext::default().preview(&f.live()),
        Err(Error::Denied)
    ));
    f.core
        .compose_set_project_link(
            &f.who,
            &SetProjectLink {
                request_id: "restore".into(),
                linked: true,
                expected_revision: removed.container_revision,
                ..link
            },
        )
        .unwrap();
    assert_eq!(slot.handoff(&f.live(), &preview, &sink), Err(Error::Stale));
    assert_eq!(sink.authorized.get(), 0);
    f.assert_local(None);
}

#[test]
fn permission_expiry_withdrawal_and_identical_reselection_are_distinct() {
    let mut f = Fixture::new("withdraw");
    let mut slot = ProjectContext::default();
    let sink = Sink::default();
    let read_only = f.who.clone().without_permission("disclose");
    let live = project::Live {
        who: &read_only,
        ..f.live()
    };
    let p = slot.preview(&live).unwrap();
    assert_eq!(slot.confirm(&live, &p, p.scope()), Err(Error::Denied));
    let preview = f.confirmed(&mut slot);
    let expired = project::Live {
        now: fixture::NOW + 120,
        ..f.live()
    };
    assert_eq!(slot.handoff(&expired, &preview, &sink), Err(Error::Denied));
    let preview = f.confirmed(&mut slot);
    f.choice.selection += 2;
    assert_eq!(slot.handoff(&f.live(), &preview, &sink), Err(Error::Stale));
    let preview = f.confirmed(&mut slot);
    f.core.harness_revoke_read_grant("read-second").unwrap();
    assert_eq!(slot.handoff(&f.live(), &preview, &sink), Err(Error::Stale));
    assert_eq!(sink.authorized.get(), 0);
    f.assert_local(None);
}

#[test]
fn reopened_request_cannot_move_a_receipt_between_recipients() {
    let mut f = Fixture::new("recipient-replay");
    let mut slot = ProjectContext::default();
    let sink = Sink::default();
    let p = f.confirmed(&mut slot);
    let original = slot.handoff(&f.live(), &p, &sink).unwrap();
    f.reopen();
    let mut slot = ProjectContext::default();
    let p = f.confirmed(&mut slot);
    let later = project::Live {
        now: fixture::NOW + 1,
        ..f.live()
    };
    assert_eq!(slot.handoff(&later, &p, &sink).unwrap(), original);

    let first = f.choice.clone();
    for (bot, selection) in [
        (Some(("other".into(), 3)), 2),
        (Some(("bot".into(), 8)), 1),
        (Some(("other".into(), 7)), 1),
        (Some(("bot".into(), 7)), 2),
        (None, 1),
    ] {
        f.choice.bot = bot;
        f.choice.selection = selection;
        let p = f.confirmed(&mut slot);
        let replay = slot.handoff(&f.live(), &p, &sink);
        assert_eq!(sink.authorized.get(), 1);
        assert_eq!(sink.delivered.borrow().len(), 1);
        assert!(
            matches!(replay, Err(Error::Disclosure(Failure::Conflict(_)))),
            "{replay:?}"
        );
    }
    f.choice = first;
    let p = f.confirmed(&mut slot);
    assert_eq!(slot.handoff(&f.live(), &p, &sink).unwrap(), original);
    assert_eq!(sink.authorized.get(), 1);
    assert_eq!(sink.delivered.borrow().len(), 1);
    f.assert_local(Some("delivered"));
}

#[test]
fn same_reference_and_destination_do_not_make_two_projects_the_same_request() {
    let mut f = Fixture::new("project-replay");
    let second = f.second_project();
    assert_ne!(second, f.choice.project_id);
    let sink = Sink::default();
    let mut slot = ProjectContext::default();
    let p = f.confirmed(&mut slot);
    slot.handoff(&f.live(), &p, &sink).unwrap();
    f.reopen();
    f.choice.project_id = second;
    let mut slot = ProjectContext::default();
    let p = f.confirmed(&mut slot);
    assert!(matches!(
        slot.handoff(&f.live(), &p, &sink),
        Err(Error::Disclosure(Failure::Conflict(_)))
    ));
    assert_eq!(sink.authorized.get(), 1);
    assert_eq!(sink.delivered.borrow().len(), 1);
    f.assert_local(Some("delivered"));
}

#[test]
fn a_plain_material_receipt_is_not_evidence_for_a_project_handoff() {
    use handoff::api::files::DiscloseReference;
    let mut f = Fixture::new("unbound");
    let sink = Sink::default();
    let request = DiscloseReference {
        request_id: f.choice.request_id.clone(),
        reference_id: f.choice.reference.id.clone(),
        expected_revision: f.choice.reference.revision,
        destination_id: f.choice.target_session.clone(),
        purpose_id: "work".into(),
        run_id: None,
    };
    f.core
        .compose_materials_disclose_reference(&f.who, fixture::NOW, &request, &sink)
        .unwrap();
    f.reopen();
    let mut slot = ProjectContext::default();
    let p = f.confirmed(&mut slot);
    assert!(matches!(
        slot.handoff(&f.live(), &p, &sink),
        Err(Error::Disclosure(Failure::Conflict(_)))
    ));
    assert_eq!(sink.authorized.get(), 1);
    assert_eq!(sink.delivered.borrow().len(), 1);
    f.assert_local(Some("delivered"));
}
