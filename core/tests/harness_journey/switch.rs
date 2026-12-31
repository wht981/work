use super::{
    fixture::*,
    ports::{Catalog, Lookup, Wire},
};
use records::chat::{AttemptState, SendVerdict};

fn exercise(client: &str, revoke: bool) {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire::default();
    let s = user(client);
    let t = ready(&mut core, &s, &mut wire);
    if revoke {
        core.harness_revoke_read_grant(&format!("read-{}", s.profile_id()))
            .unwrap();
    }
    let reply = send(&core, &s, &mut wire, &t.req);
    let calls = usize::from(!revoke);
    assert_eq!(wire.counts(), [calls; 4], "{reply:?}");
    assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), calls as i64);
    assert_eq!(
        db.count("SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL"),
        calls as i64
    );
    if revoke {
        assert!(!matches!(reply, Ok(SendVerdict::Attempt(_))));
    } else {
        assert_eq!(reply.unwrap(), SendVerdict::Attempt(AttemptState::Unknown));
        assert_eq!(wire.acquisitions[0].source_id, s.source_id());
        assert_eq!(wire.sends[0].route_ref, t.route.id);
        assert_eq!(wire.sends[0].run_id, run(&core, &s, &t).id);
        drop(core);
        let core = db.open();
        let mut probe = Lookup {
            reply: Some(wire.receipt(0, "accepted")),
            ..Default::default()
        };
        core.with_chat(&s, CLOCK, None, Some(&mut probe), |c| {
            for expected in [true, false] {
                assert_eq!(
                    c.reconcile(&s.chat_auth(), &t.req.request_id, "read-original")
                        .unwrap()
                        .queried,
                    expected
                );
            }
        });
        assert_eq!(probe.calls.len(), 1);
        assert_eq!(probe.calls[0].run_id, wire.sends[0].run_id);
        assert_eq!(run(&core, &s, &t).state, "accepted");
        assert_eq!(wire.counts(), [1; 4]);
    }
}

macro_rules! execution {
    ($source:literal,$normal:ident,$reject:ident) => {
        #[test]
        fn $normal() {
            exercise($source, false)
        }
        #[test]
        fn $reject() {
            exercise($source, true)
        }
    };
}
execution!("codex", codex_normal, codex_reject);
execution!("opencode", opencode_normal, opencode_reject);
execution!("kimi-code", kimi_normal, kimi_reject);

#[test]
fn cross_client_late_event() {
    for (from, to) in [
        ("codex", "opencode"),
        ("opencode", "kimi-code"),
        ("kimi-code", "codex"),
    ] {
        let db = Scratch::new();
        let mut core = db.open();
        let mut wire = Wire::default();
        let (a, b) = (user(from), user(to));
        let mut chat = create(&core, &a, &mut wire, "same");
        let dir = directory(&mut core, &a, &chat, &mut Catalog::default());
        let first = turn(&mut core, &a, &mut chat, &dir, "A");
        assert!(observe(&core, &a, &first.obs));
        approve(&core, &a, &first, scope(&a, &first)).unwrap();
        let unknown = send(&core, &a, &mut wire, &first.req).unwrap();
        assert_eq!(unknown, SendVerdict::Attempt(AttemptState::Unknown));
        let old = run(&core, &a, &first);
        let next = directory(&mut core, &b, &chat, &mut Catalog::default());
        let second = change_target(&mut core, &b, &mut chat, &next);
        assert_ne!(first.route.id, second.thread);
        core.harness_revoke_read_grant(&format!("read-{}", a.profile_id()))
            .unwrap();
        core.compose_advance_harness_generation(&first.route.harness_id, &first.route.id, NOW)
            .unwrap();
        drop(core);
        let core = db.open();
        let mut lookup = Lookup::default();
        core.with_chat(&a, CLOCK, None, Some(&mut lookup), |c| {
            let result = c.reconcile(&a.chat_auth(), &first.req.request_id, "revoked");
            assert!(!result.is_ok_and(|r| r.queried));
        });
        assert!(lookup.calls.is_empty());
        for mut wrong in [wire.receipt(0, "accepted"), wire.receipt(0, "succeeded")] {
            if wrong.kind == "accepted" {
                wrong.source_id = b.source_id().into()
            } else {
                wrong.generation += 1
            }
            assert!(
                !core
                    .execution_observe_receipt(NOW, &wrong)
                    .unwrap()
                    .recorded
            );
        }
        assert!(core.execution_receipts(&old.id).unwrap().is_empty());
        assert_eq!(run(&core, &a, &first).state, "unknown");
        assert!(!matches!(
            send(&core, &b, &mut wire, &second),
            Ok(SendVerdict::Attempt(_))
        ));
        assert_eq!(wire.counts(), [1; 4]);
        assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 1);
        let valid = wire.receipt(0, "succeeded");
        for recorded in [true, false] {
            assert_eq!(
                core.execution_observe_receipt(NOW, &valid)
                    .unwrap()
                    .recorded,
                recorded
            );
        }
        assert_eq!(run(&core, &a, &first).state, "succeeded");
        assert_eq!(core.execution_receipts(&old.id).unwrap().len(), 1);
        assert_eq!(db.count("SELECT count(*) FROM chat_attempts"), 1);
        assert!(wire.stops.is_empty() && wire.answers.is_empty());
        assert_eq!(wire.counts(), [1; 4]);
    }
}

fn change_target(
    core: &mut records::Core,
    s: &records::compose::SessionPrincipal,
    chat: &mut handoff::api::chat::Chat,
    dir: &Directory,
) -> records::chat::SendRequest {
    use handoff::api::{
        chat::{ReadChat, SelectChatTarget},
        code,
        harness::PreviewSessionRoute,
    };
    use records::chat::{CatalogObservation, ReadChatResult, SendRequest};
    let route = core
        .harness_preview_route(
            NOW,
            &PreviewSessionRoute {
                chat_id: chat.id.clone(),
                harness_id: dir.caps.harness_id.clone(),
                selection: dir.selection,
                mode: "new".into(),
                scope_id: dir.caps.scope_id.clone(),
                model_id: Some("A".into()),
                session_id: None,
                source_session_id: None,
                cutoff_id: None,
                material_ids: vec![],
            },
        )
        .unwrap()
        .route
        .unwrap();
    let selected = core.with_chat(s, CLOCK, None, None, |c| {
        let auth = s.chat_auth();
        let ReadChatResult::Targets(page) = c
            .read_chat(
                &auth,
                &ReadChat {
                    route_id: Some(route.id.clone()),
                    ..read(&chat.id, "targets")
                },
            )
            .unwrap()
        else {
            panic!()
        };
        let mut req = SelectChatTarget {
            request_id: "model-only".into(),
            chat_id: chat.id.clone(),
            expected_revision: chat.revision,
            target_id: Some(page.target.unwrap().id),
            location_id: None,
        };
        assert_eq!(
            c.switch_model(&auth, &req).unwrap_err().code,
            code::TARGET_MISMATCH
        );
        req.request_id = "explicit-target".into();
        c.select_chat_target(&auth, &req).unwrap()
    });
    *chat = selected.chat;
    assert!(observe(
        core,
        s,
        &CatalogObservation {
            chat_id: chat.id.clone(),
            route_id: route.id.clone(),
            selection: selected.selection,
            generation: dir.generation,
            revision: dir.caps.revision,
            expires_at: CLOCK + 86400,
            complete: true,
            model_ids: dir.caps.model_ids.clone()
        }
    ));
    let message = save(core, s, chat, "new recipient");
    SendRequest {
        request_id: "unapproved".into(),
        chat_id: chat.id.clone(),
        thread: route.id,
        message_id: message.id,
    }
}
