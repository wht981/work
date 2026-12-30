use super::super::{harness, page, refresh};
use super::*;
use crate::compose::SessionPrincipal;
use crate::events::NativeNotification;
use crate::harness::{AvailabilitySignal::Lost, InspectRequest, NativeKey, MODE_NEW};
use crate::Core;
use handoff::api::chat::CreateChat;
use handoff::api::events::{CancelView, ReadViewChanges};
use handoff::api::harness::ReadHarness;
use std::path::PathBuf;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "h6-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn open(&self) -> Core {
        Core::open(&self.0.join("local.db")).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

struct End {
    reader: SessionPrincipal,
    target: InspectRequest,
    inspect: InspectNativeSession,
    chat: String,
    port: MockPort,
}

impl End {
    fn bind(core: &mut Core, profile: &str) -> Self {
        let reader = SessionPrincipal::for_user(
            "owner",
            "vendor",
            "account",
            profile,
            "archive",
            "scope",
            &["read", "external_read"],
        );
        let author = reader.clone().with_permission("write");
        let chat = core.with_chat(&author, 1_798_156_800, None, None, |c| {
            c.create_chat(
                &author.chat_auth(),
                &CreateChat {
                    request_id: format!("chat-{profile}"),
                    title: "same".into(),
                    source_chat_id: None,
                    expected_revision: None,
                    cutoff_message_id: None,
                    cutoff_revision: None,
                    reference_ids: vec![],
                },
            )
            .unwrap()
            .chat
            .id
        });
        core.harness_register(&harness(profile, "vendor", "account", profile), None)
            .unwrap();
        core.harness_register_read_grant(&grant(profile, "vendor", "account", profile, EXPIRES))
            .unwrap();
        let scope = core
            .harness_select_scope(&chat, profile, None, facts_full())
            .unwrap();
        let mut port = MockPort {
            page: Some(page(&scope, &facts_full(), 1, 1)),
            observation: Some(NativeObservation {
                native_thread: "shared".into(),
                reachable: true,
                history: vec![format!("ref-{profile}")],
                verified_at: NOW.into(),
            }),
            ..Default::default()
        };
        core.harness_refresh_capabilities(
            &mut port,
            NOW,
            &refresh(&scope, &format!("caps-{profile}")),
        )
        .unwrap();
        let id = core
            .harness_register_intent(&chat, profile, MODE_NEW, None, None, &scope.scope_id, None)
            .unwrap();
        let session = core
            .harness_bind_session(&id, "shared", &format!("run-{profile}"), true)
            .unwrap();
        let target = InspectRequest {
            key: NativeKey {
                source_id: "vendor".into(),
                account_id: "account".into(),
                profile_id: profile.into(),
                native_thread: "shared".into(),
            },
            generation: 1,
        };
        let inspect = InspectNativeSession {
            request_id: format!("read-{profile}"),
            scope_id: scope.scope_id,
            session_id: session.id,
        };
        Self {
            reader,
            target,
            inspect,
            chat,
            port,
        }
    }

    fn subscribe(&mut self, core: &mut Core, id: &str) -> ReadViewChanges {
        self.port.handle = Some(id.into());
        core.compose_subscribe_native_session(
            &self.reader,
            &mut self.port,
            NOW,
            &SubscribeNativeSession {
                request_id: id.into(),
                session_id: self.inspect.session_id.clone(),
                scope_id: self.inspect.scope_id.clone(),
                until: EXPIRES.into(),
            },
        )
        .unwrap()
        .1
    }

    fn deliver(
        &mut self,
        core: &mut Core,
        cursor: &mut ReadViewChanges,
        event_id: &str,
    ) -> Result<Option<String>, crate::events::Failure> {
        let id = cursor.subscription_id.clone();
        core.compose_deliver_native_event(
            &self.reader,
            &mut self.port,
            NOW,
            cursor,
            &self.target.key,
            &NativeNotification {
                subscription_id: &id,
                generation: self.target.generation,
                event_id,
                content_ref: "new-ref",
            },
        )
    }

    fn state(&self, core: &Core) -> String {
        let view = core
            .harness_read(
                NOW,
                &ReadHarness {
                    chat_id: self.chat.clone(),
                    harness_id: None,
                    session_id: Some(self.inspect.session_id.clone()),
                },
            )
            .unwrap();
        assert_eq!(view.sessions.len(), 1);
        view.sessions[0].state.clone()
    }
}

fn no_execution(core: &Core) {
    for table in [
        "harness_writer",
        "harness_route",
        "dispatch_approval",
        "dispatch_grant",
        "dispatch_run",
        "chat_attempts",
        "chat_messages",
    ] {
        let count: i64 = core
            .db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
}

#[test]
fn two_ends_reopen_regrant_and_cancel_independently() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut a = End::bind(&mut core, "left");
    let mut b = End::bind(&mut core, "right");
    assert_ne!(a.inspect.session_id, b.inspect.session_id);
    assert_eq!(a.target.key.native_thread, b.target.key.native_thread);
    let mut first = a.subscribe(&mut core, "window-a");
    let mut second = a.subscribe(&mut core, "window-b");
    let mut other = b.subscribe(&mut core, "other-end");
    let mut old = second.clone();
    assert_eq!(
        a.deliver(&mut core, &mut second, "one").unwrap().as_deref(),
        Some("new-ref")
    );
    let cancel = CancelView {
        subscription_id: first.subscription_id.clone(),
    };
    assert!(core
        .compose_cancel_native_session(&a.reader, &mut a.port, &cancel)
        .unwrap());
    drop(core);
    let mut core = db.open();
    assert!(a.deliver(&mut core, &mut first, "late").is_err());
    assert!(a.deliver(&mut core, &mut old, "two").is_err());
    assert!(b.deliver(&mut core, &mut second, "two").is_err());
    assert!(a.deliver(&mut core, &mut second, "two").unwrap().is_some());
    core.harness_revoke_read_grant("left").unwrap();
    core.harness_register_read_grant(&grant("again", "vendor", "account", "left", EXPIRES))
        .unwrap();
    drop(core);
    let mut core = db.open();
    let before = second.clone();
    for _ in 0..2 {
        assert_eq!(
            core.harness_poll_subscription(&mut a.port, &second.subscription_id, NOW)
                .unwrap(),
            "stopped"
        );
        assert!(a.deliver(&mut core, &mut second, "late").is_err());
        assert_eq!(second, before);
    }
    assert!(b.deliver(&mut core, &mut other, "one").unwrap().is_some());
    assert_eq!(a.port.unsubscribed, ["window-a", "window-b"]);
    assert!(b.port.unsubscribed.is_empty());
    assert_eq!((a.port.subscribe_calls, b.port.subscribe_calls), (2, 1));
    let mut next = a.subscribe(&mut core, "window-c");
    assert_ne!(next, second);
    assert_eq!(a.deliver(&mut core, &mut next, "one").unwrap(), None);
    assert!(a.deliver(&mut core, &mut next, "fresh").unwrap().is_some());
    assert_eq!(a.port.subscribe_calls, 3);
    no_execution(&core);
}

#[test]
fn reconcile_is_read_only_until_explicit_recovery_after_reopen() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut a = End::bind(&mut core, "left");
    let mut b = End::bind(&mut core, "right");
    for end in [&mut a, &mut b] {
        core.harness_note_availability(&end.inspect.session_id, Lost, false)
            .unwrap();
        assert_eq!(end.state(&core), "unavailable");
        assert_eq!(end.port.inspect_calls, 0);
    }
    assert!(core
        .harness_reconcile_session(&mut b.port, NOW, &a.inspect, &b.target)
        .is_err());
    assert_eq!(b.port.inspect_calls, 0);
    for end in [&mut a, &mut b] {
        let view = core
            .harness_reconcile_session(&mut end.port, NOW, &end.inspect, &end.target)
            .unwrap();
        assert_eq!(view.history, [format!("ref-{}", end.target.key.profile_id)]);
        assert_eq!(end.state(&core), "unavailable");
    }
    drop(core);
    let mut core = db.open();
    let replay = core
        .harness_reconcile_session(&mut a.port, NOW, &a.inspect, &a.target)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(a.state(&core), "unavailable");
    assert!(core
        .harness_recover_session(NOW, &a.inspect, &b.target)
        .is_err());
    let restored = core
        .harness_recover_session(NOW, &a.inspect, &a.target)
        .unwrap();
    assert_eq!((restored.state.as_str(), restored.revision), ("bound", 3));
    assert!(core
        .harness_recover_session(NOW, &a.inspect, &a.target)
        .is_err());
    assert_eq!(b.state(&core), "unavailable");
    for end in [&a, &b] {
        assert_eq!((end.port.inspect_calls, end.port.subscribe_calls), (1, 0));
    }
    no_execution(&core);
}

#[test]
fn old_observation_does_not_prove_current_ownership() {
    for reason in [
        "regrant",
        "generation",
        "profile",
        "thread",
        "unknown",
        "future",
        "old",
        "plain",
        "lost-again",
        "writer",
        "expiry",
    ] {
        let db = Scratch::new();
        let mut core = db.open();
        let mut a = End::bind(&mut core, "left");
        let id = &a.inspect.session_id;
        if reason == "writer" {
            core.harness_note_writer(id, "another-window").unwrap();
        }
        core.harness_note_availability(id, Lost, false).unwrap();
        match reason {
            "unknown" => a.port.observation.as_mut().unwrap().reachable = false,
            "old" => a.port.observation.as_mut().unwrap().verified_at = PAST.into(),
            "future" => a.port.observation.as_mut().unwrap().verified_at = EXPIRES.into(),
            _ => {}
        }
        if reason == "plain" {
            core.harness_inspect_session(&mut a.port, NOW, &a.inspect)
                .unwrap();
        } else {
            let result = core.harness_reconcile_session(&mut a.port, NOW, &a.inspect, &a.target);
            assert_eq!(
                result.is_err(),
                matches!(reason, "future" | "old"),
                "{reason}"
            );
        }
        match reason {
            "regrant" => {
                core.harness_revoke_read_grant("left").unwrap();
                core.harness_register_read_grant(&grant(
                    "replacement",
                    "vendor",
                    "account",
                    "left",
                    EXPIRES,
                ))
                .unwrap();
            }
            "generation" => {
                core.harness_advance_generation("left", None, NOW).unwrap();
            }
            "profile" => {
                End::bind(&mut core, "right");
                core.harness_select_scope(&a.chat, "right", None, facts_full())
                    .unwrap();
            }
            "thread" => {
                core.db.execute(
                    "UPDATE harness_session SET native_key=json_array('vendor','account','left','other') WHERE id=?",
                    [id],
                ).unwrap();
            }
            "lost-again" => {
                core.harness_note_availability(
                    id,
                    crate::harness::AvailabilitySignal::Recovered,
                    true,
                )
                .unwrap();
                core.harness_note_availability(id, Lost, false).unwrap();
            }
            _ => {}
        }
        drop(core);
        let mut core = db.open();
        let now = if reason == "expiry" { EXPIRES } else { NOW };
        let writes = core.db.total_changes();
        assert!(
            core.harness_recover_session(now, &a.inspect, &a.target)
                .is_err(),
            "{reason}"
        );
        assert_eq!(core.db.total_changes(), writes, "{reason}");
        assert_eq!(a.state(&core), "unavailable");
        assert_eq!((a.port.inspect_calls, a.port.subscribe_calls), (1, 0));
        if reason != "writer" {
            no_execution(&core);
        }
    }
}

#[test]
fn reopened_cursor_rechecks_thread_profile_generation_and_authority() {
    for drift in [
        "key",
        "selection",
        "generation",
        "revision",
        "host",
        "overlap",
    ] {
        let db = Scratch::new();
        let mut core = db.open();
        let mut a = End::bind(&mut core, "left");
        let mut cursor = a.subscribe(&mut core, "window");
        let original = cursor.clone();
        match drift {
            "key" => {
                let mut other = a.target.key.clone();
                other.native_thread = "replacement".into();
                core.db
                    .execute(
                        "UPDATE harness_session SET native_key=? WHERE id=?",
                        [&other.encode(), &a.inspect.session_id],
                    )
                    .unwrap();
                a.target.key = other;
            }
            "selection" => {
                End::bind(&mut core, "right");
                core.harness_select_scope(&a.chat, "right", None, facts_full())
                    .unwrap();
            }
            "generation" => {
                core.harness_advance_generation("left", Some(&mut a.port), NOW)
                    .unwrap();
            }
            "revision" => {
                core.db
                    .execute(
                        "UPDATE harness_read_grant SET revision=revision+1 WHERE id='left'",
                        [],
                    )
                    .unwrap();
            }
            "host" => a.reader = a.reader.with_grant_expiry(2, 4_000_000_000),
            "overlap" => {
                core.harness_register_read_grant(&grant(
                    "second", "vendor", "account", "left", EXPIRES,
                ))
                .unwrap();
                core.harness_revoke_read_grant("second").unwrap();
            }
            _ => unreachable!(),
        }
        drop(core);
        let mut core = db.open();
        assert!(
            a.deliver(&mut core, &mut cursor, "late").is_err(),
            "{drift}"
        );
        assert_eq!(cursor, original, "{drift}");
        assert_ne!(
            core.harness_poll_subscription(&mut a.port, &cursor.subscription_id, NOW)
                .unwrap(),
            "active",
            "{drift}"
        );
        assert_eq!(a.port.unsubscribed, ["window"], "{drift}");
        assert_eq!(a.port.subscribe_calls, 1);
        no_execution(&core);
    }
}
