//! B1 + Chat + P7. Keep the live target in Chat, the configs in Coordination,
//! and the one disclosure in Materials. No execution port is installed.
use super::{recipient, HostChoice, Journey, ProjectContext, NOW};
use handoff::api::{
    chat::{ReadChat, SelectChatTarget},
    coordination::{Bot, SaveBot},
    harness::{PreviewSessionRoute, RefreshHarnessCapabilities},
};
use records::{
    chat::{iso8601, ReadChatResult},
    compose::{CoordHostInputs, SessionPrincipal},
    coordination::BotConfigDraft,
    harness::*,
};

struct Catalog {
    now: i64,
    reads: usize,
}
impl HarnessPort for Catalog {
    fn read_catalog(&mut self, q: &CatalogRequest) -> Option<CatalogPage> {
        self.reads += 1;
        assert_eq!(q.source_id, "remote");
        assert_eq!(q.profile_id, "profile");
        assert_eq!(q.account_id, "other");
        Some(CatalogPage {
            scope_key: q.scope_key.clone(),
            generation: q.generation,
            revision: 1,
            observed_at: iso8601(self.now),
            expires_at: iso8601(self.now + 200),
            complete: true,
            missing: None,
            model_ids: vec!["offline".into()],
            actions: vec!["new".into(), "send".into()],
            evidence_id: "catalog".into(),
        })
    }
    fn inspect(&mut self, _: &InspectRequest) -> Option<NativeObservation> {
        panic!("unexpected native inspection")
    }
    fn subscribe(&mut self, _: &SubscribeRequest) -> Option<String> {
        panic!("unexpected subscription")
    }
    fn unsubscribe(&mut self, _: &str) {
        panic!("unexpected unsubscribe")
    }
}

struct Target {
    user: SessionPrincipal,
    route_id: String,
    now: i64,
}

fn route(j: &mut Journey, now: i64) -> Target {
    let core = &mut j.f.core;
    let scope = core
        .harness_select_scope(
            &j.chat.id,
            "env-remote",
            None,
            ScopeFacts {
                host_id: "host".into(),
                root_id: "root".into(),
                directory_id: "notes".into(),
                online: true,
                compatible: true,
                bounded: true,
                can_create_independent: true,
                ..Default::default()
            },
        )
        .unwrap();
    let user = SessionPrincipal::for_user(
        j.f.user.actor_id(),
        "remote",
        "other",
        "profile",
        "archive",
        &scope.scope_id,
        &["read", "write", "external_read"],
    );
    let mut catalog = Catalog { now, reads: 0 };
    core.harness_refresh_capabilities(
        &mut catalog,
        &iso8601(now),
        &RefreshHarnessCapabilities {
            request_id: "lookup".into(),
            harness_id: "env-remote".into(),
            scope_id: scope.scope_id.clone(),
            selection: scope.selection,
        },
    )
    .unwrap();
    assert_eq!(catalog.reads, 1);
    let route_id = core
        .harness_preview_route(
            &iso8601(now),
            &PreviewSessionRoute {
                chat_id: j.chat.id.clone(),
                harness_id: "env-remote".into(),
                selection: scope.selection,
                mode: MODE_NEW.into(),
                scope_id: scope.scope_id,
                model_id: Some("offline".into()),
                session_id: None,
                source_session_id: None,
                cutoff_id: None,
                material_ids: vec![],
            },
        )
        .unwrap()
        .route
        .unwrap()
        .id;
    Target {
        user,
        route_id,
        now,
    }
}

fn save(j: &Journey, target: &Target, old: Option<&Bot>, duty: &str) -> Bot {
    let mut inputs = CoordHostInputs::default();
    inputs.config_drafts.insert(
        duty.into(),
        BotConfigDraft {
            duty: duty.into(),
            skill_refs: vec![],
            tools: vec![],
            harness_id: Some("env-remote".into()),
            model_ref: Some("offline".into()),
        },
    );
    let core = &j.f.core;
    let saved = core
        .compose_save_bot(
            &target.user,
            &inputs,
            &iso8601(target.now),
            &SaveBot {
                request_id: format!("save-{duty}"),
                bot_id: old.map(|b| b.id.clone()),
                expected_revision: old.map_or(0, |b| b.revision),
                name: "核对".into(),
                config_ref: duty.into(),
            },
        )
        .unwrap();
    assert_eq!(saved.config.harness_id.as_deref(), Some("env-remote"));
    assert_eq!(saved.config.model_ref.as_deref(), Some("offline"));
    saved.bot
}

fn choose(j: &mut Journey, target: &Target, b: &Bot) -> i64 {
    let Target {
        user,
        route_id,
        now,
    } = target;
    let auth = user.chat_auth();
    let chosen = j.f.core.with_chat(user, *now, None, None, |c| {
        let ReadChatResult::Targets(v) = c
            .read_chat(
                &auth,
                &ReadChat {
                    view: "targets".into(),
                    chat_id: Some(j.chat.id.clone()),
                    message_id: None,
                    checkpoint_id: None,
                    cursor_id: None,
                    limit: None,
                    route_id: Some(route_id.clone()),
                    options_id: None,
                    bot_id: Some(b.id.clone()),
                    bot_config_version: Some(b.config_version),
                    location_id: None,
                },
            )
            .unwrap()
        else {
            panic!("missing target")
        };
        c.select_chat_target(
            &auth,
            &SelectChatTarget {
                request_id: format!("choose-{}", b.config_version),
                chat_id: j.chat.id.clone(),
                expected_revision: j.chat.revision,
                target_id: Some(v.target.unwrap().id),
                location_id: None,
            },
        )
        .unwrap()
    });
    j.chat = chosen.chat;
    chosen.selection
}

fn pin(j: &Journey) -> (String, i64) {
    let selected = j.f.core.with_chat(&j.f.user, NOW, None, None, |chat| {
        chat.selected_target(&j.f.user.chat_auth(), &j.chat.id)
            .unwrap()
            .unwrap()
    });
    assert_eq!(selected.chat_id, j.chat.id);
    let stored: (String, i64) =
        j.f.observer()
            .query_row(
                "SELECT t.bot_id,t.bot_config_version FROM chat_chats c
         JOIN chat_targets t ON c.target_id=t.id AND t.chat_id=c.id WHERE c.id=?1",
                [&j.chat.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
    assert_eq!(
        stored,
        (
            selected.bot_id.unwrap(),
            selected.bot_config_version.unwrap()
        )
    );
    stored
}

#[test]
fn combined_p7_selected_bot_receives_one_excerpt() {
    // SaveBot checks the catalog against the host clock. Start the short
    // synthetic grant and catalog lifetimes at the same UTC instant.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let mut j = Journey::with_harness_time(now);
    let target = route(&mut j, now);
    let v1 = save(&j, &target, None, "initial");
    let mut host = HostChoice::new(&j);
    host.current.selection = choose(&mut j, &target, &v1);
    let v2 = save(&j, &target, Some(&v1), "edited");
    assert_eq!(v1.id, v2.id);
    assert_eq!(v2.config_version, 2);
    assert_eq!(pin(&j), (v1.id.clone(), 1));
    host.current.bot = Some(pin(&j));
    let mut slot = ProjectContext::default();
    let old = slot.preview(&host.live(&j)).unwrap();
    assert_eq!(old.scope().bot, Some((v1.id, 1)));
    host.allowed = Some(old.scope().clone());
    slot.confirm(&host.live(&j), &old, old.scope()).unwrap();
    host.current.selection = choose(&mut j, &target, &v2);
    host.current.bot = Some(pin(&j));
    let sink = recipient(&j);
    assert!(slot.handoff(&host.live(&j), &old, &sink).is_err());
    assert_eq!(sink.checks.get(), 0);
    assert!(sink.seen.borrow().is_empty());
    let new = slot.preview(&host.live(&j)).unwrap();
    assert_eq!(new.scope().bot, Some((v2.id.clone(), 2)));
    host.allowed = Some(new.scope().clone());
    slot.confirm(&host.live(&j), &new, new.scope()).unwrap();
    slot.handoff(&host.live(&j), &new, &sink).unwrap();
    j.f = j.f.reopen();
    assert_eq!(pin(&j), (v2.id, 2));
    sink.once(&j.f, &j.a, &j.to, "delivered");
    j.local();
}
