use crate::{fixture::*, support::Lab};
use handoff::api::{coordination::Bot, harness::PreviewSessionRoute, ApiError};
use records::{
    compose::SessionPrincipal,
    harness::{BotEnvironment, ClientObservation, ModelObservation, ModelSelection},
};
use std::path::Path;

const CLIENT: &str = "/fixture/bin/client";

pub(super) fn client<'a>(s: &'a SessionPrincipal, dir: &'a Directory) -> ClientObservation<'a> {
    ClientObservation {
        source_id: s.source_id(),
        executable: Some(Path::new(CLIENT)),
        account_id: Some(s.account_id()),
        profile_id: s.profile_id(),
        client_version: "1",
        protocol_version: "1",
        generation: dir.generation,
        online: true,
        verified_at: NOW,
        expires_at: EXP,
        model: Some(ModelObservation {
            capabilities_id: &dir.caps.id,
            revision: dir.caps.revision,
            model_id: "A",
            actions: &["new", "send"],
        }),
    }
}

pub(super) fn selected() -> (Lab, Bot, ModelSelection) {
    let mut l = Lab::new();
    let b = l.bot();
    let cfg = l.view(&b, "config", NOW).configs.remove(0);
    let allowed = [(l.s.source_id(), Path::new(CLIENT))];
    let client = client(&l.s, &l.dir);
    let selection = l
        .core
        .harness_preview_model(
            NOW,
            &PreviewSessionRoute {
                chat_id: l.chat.id.clone(),
                harness_id: cfg.harness_id.unwrap(),
                selection: l.dir.selection,
                mode: "new".into(),
                scope_id: l.s.scope().into(),
                model_id: cfg.model_ref,
                session_id: None,
                source_session_id: None,
                cutoff_id: None,
                material_ids: vec![],
            },
            &allowed,
            &client,
        )
        .unwrap();
    (l, b, selection)
}

pub(super) fn resolve(
    l: &Lab,
    s: &SessionPrincipal,
    bot: &Bot,
    now: &str,
    selection: &ModelSelection,
    client: &ClientObservation<'_>,
) -> Result<BotEnvironment, ApiError> {
    l.core.compose_bot_environment(
        s,
        now,
        (&bot.id, bot.config_version),
        selection,
        &[(l.s.source_id(), Path::new(CLIENT))],
        client,
    )
}

#[test]
fn b8_c02_availability_is_bound_to_the_bot_and_model() {
    let (l, b, selection) = selected();
    let mut client = client(&l.s, &l.dir);
    resolve(&l, &l.s, &b, NOW, &selection, &client).unwrap();
    let mut missing = b.clone();
    missing.config_version += 1;
    assert!(resolve(&l, &l.s, &missing, NOW, &selection, &client).is_err());
    assert!(resolve(&l, &l.s, &b, EXP, &selection, &client).is_err());
    client.model.as_mut().unwrap().actions = &["new"];
    assert!(resolve(&l, &l.s, &b, NOW, &selection, &client).is_err());
    l.quiet();
}
