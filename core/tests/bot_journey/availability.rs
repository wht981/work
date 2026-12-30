//! B2-only entry on candidate commits.
use crate::{environment::session, fixture::*, support::Lab};
use handoff::api::harness::PreviewSessionRoute;
use records::harness::{ClientObservation, ModelObservation};
use std::path::Path;

#[test]
fn availability_is_bound_to_the_bot_and_model() {
    let mut l = Lab::new();
    let b = l.bot();
    let path = Path::new("/fixture/bin/client");
    let mut client = ClientObservation {
        source_id: l.s.source_id(),
        executable: Some(path),
        account_id: Some(l.s.account_id()),
        profile_id: l.s.profile_id(),
        client_version: "1",
        protocol_version: "1",
        generation: l.dir.generation,
        online: true,
        verified_at: NOW,
        expires_at: EXP,
        model: Some(ModelObservation {
            capabilities_id: &l.dir.caps.id,
            revision: l.dir.caps.revision,
            model_id: "A",
            actions: &["new", "send"],
        }),
    };
    let allowed = [(l.s.source_id(), path)];
    let selection = l
        .core
        .harness_preview_model(
            NOW,
            &PreviewSessionRoute {
                chat_id: l.chat.id.clone(),
                harness_id: l.dir.caps.harness_id.clone(),
                selection: l.dir.selection,
                mode: "new".into(),
                scope_id: l.s.scope().into(),
                model_id: Some("A".into()),
                session_id: None,
                source_session_id: None,
                cutoff_id: None,
                material_ids: vec![],
            },
            &allowed,
            &client,
        )
        .unwrap();
    let check =
        |s: &records::compose::SessionPrincipal, now: &str, v, c: &ClientObservation<'_>| {
            l.core
                .compose_bot_environment(s, now, (&b.id, v), &selection, &allowed, c)
        };
    let resolved = check(&l.s, NOW, 1, &client).unwrap();
    assert_eq!(resolved.bot_id, b.id);
    assert_eq!(resolved.config_version, 1);
    assert_eq!(resolved.route_id, selection.route().id);
    let foreign = session(&l.s, "other", l.s.scope());
    assert!(check(&foreign, NOW, 1, &client).is_err());
    assert!(check(&l.s, NOW, 2, &client).is_err());
    assert!(check(&l.s, EXP, 1, &client).is_err());
    client.model.as_mut().unwrap().actions = &["new"];
    assert!(check(&l.s, NOW, 1, &client).is_err());
    l.quiet();
}
