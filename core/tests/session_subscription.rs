//! S06. Only the trusted Core and a counted, read-only synthetic adapter.
use handoff::api::{
    chat::CreateChat,
    events::{CancelView, ReadViewChanges},
    harness::*,
};
use records::{
    compose::SessionPrincipal,
    events::{Failure, NativeNotification},
    harness::*,
    Core,
};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const NOW: &str = "2026-12-25T00:00:00Z";
const END: &str = "2026-12-25T00:01:00Z";
const EXP: &str = "2026-12-26T00:00:00Z";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "w4-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn open(&self) -> Core {
        Core::open(&self.0.join("events.db")).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[derive(Default)]
struct Port {
    inspected: usize,
    opened: Vec<SubscribeRequest>,
    released: Vec<String>,
    on_open: Option<Box<dyn FnOnce()>>,
}

impl HarnessPort for Port {
    fn read_catalog(&mut self, q: &CatalogRequest) -> Option<CatalogPage> {
        Some(CatalogPage {
            scope_key: q.scope_key.clone(),
            generation: q.generation,
            revision: 1,
            complete: true,
            missing: None,
            model_ids: vec!["model".into()],
            actions: vec!["inspect".into(), "subscribe".into()],
            evidence_id: "offline".into(),
            observed_at: NOW.into(),
            expires_at: EXP.into(),
        })
    }

    fn inspect(&mut self, q: &InspectRequest) -> Option<NativeObservation> {
        self.inspected += 1;
        Some(NativeObservation {
            native_thread: q.key.native_thread.clone(),
            reachable: true,
            history: vec!["prior".into()],
            verified_at: NOW.into(),
        })
    }

    fn subscribe(&mut self, q: &SubscribeRequest) -> Option<String> {
        self.opened.push(q.clone());
        if let Some(action) = self.on_open.take() {
            action();
        }
        Some(format!("wire-{}", self.opened.len()))
    }

    fn unsubscribe(&mut self, handle: &str) {
        self.released.push(handle.into());
    }
}

fn reader() -> SessionPrincipal {
    SessionPrincipal::for_user(
        "owner",
        "vendor",
        "acct",
        "profile",
        "archive",
        "scope",
        &["read", "external_read"],
    )
}

fn grant(core: &mut Core, id: &str) {
    core.harness_register_read_grant(&ReadGrantInput {
        id: id.into(),
        source_id: "vendor".into(),
        account_id: "acct".into(),
        profile_id: "profile".into(),
        expires_at: EXP.into(),
    })
    .unwrap();
}

fn setup(core: &mut Core, port: &mut Port) -> (SubscribeNativeSession, String) {
    let s = reader().with_permission("write");
    let chat = core.with_chat(&s, 1_798_156_800, None, None, |c| {
        c.create_chat(
            &s.chat_auth(),
            &CreateChat {
                request_id: "create".into(),
                title: "A".into(),
                source_chat_id: None,
                expected_revision: None,
                cutoff_message_id: None,
                cutoff_revision: None,
                reference_ids: vec![],
            },
        )
        .unwrap()
        .chat
    });
    core.harness_register(
        &Harness {
            id: "a".into(),
            revision: 0,
            display_name: "A".into(),
            source_id: "vendor".into(),
            account_id: "acct".into(),
            profile_id: "profile".into(),
            client_version: "v1".into(),
            protocol_version: "v1".into(),
        },
        None,
    )
    .unwrap();
    grant(core, "first");
    let scope = core
        .harness_select_scope(
            &chat.id,
            "a",
            None,
            ScopeFacts {
                online: true,
                compatible: true,
                bounded: true,
                can_create_independent: true,
                host_id: "host".into(),
                root_id: "root".into(),
                directory_id: "dir".into(),
                inspect_side_effect_free: true,
                subscribe_side_effect_free: true,
                ..ScopeFacts::default()
            },
        )
        .unwrap();
    core.harness_refresh_capabilities(
        port,
        NOW,
        &RefreshHarnessCapabilities {
            request_id: "capabilities".into(),
            harness_id: "a".into(),
            scope_id: scope.scope_id.clone(),
            selection: scope.selection,
        },
    )
    .unwrap();
    let intent = core
        .harness_register_intent(&chat.id, "a", MODE_NEW, None, None, &scope.scope_id, None)
        .unwrap();
    let session = core
        .harness_bind_session(&intent, "thread", "origin", true)
        .unwrap();
    (
        SubscribeNativeSession {
            request_id: "listen".into(),
            session_id: session.id,
            scope_id: scope.scope_id,
            until: END.into(),
        },
        chat.id,
    )
}

fn event<'a>(id: &'a str, event_id: &'a str) -> NativeNotification<'a> {
    NativeNotification {
        subscription_id: id,
        generation: 1,
        event_id,
        content_ref: "message-ref",
    }
}

#[test]
fn regrant_between_polls() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut port = Port::default();
    let (req, _) = setup(&mut core, &mut port);
    let s = reader();
    let (sub, mut cursor) = core
        .compose_subscribe_native_session(&s, &mut port, NOW, &req)
        .unwrap();
    let key = port.opened[0].key.clone();
    core.harness_revoke_read_grant("first").unwrap();
    grant(&mut core, "new");
    assert!(core
        .compose_deliver_native_event(
            &s,
            &mut port,
            NOW,
            &mut cursor,
            &key,
            &event(&sub.subscription_id, "late")
        )
        .is_err());
    assert_eq!(port.released, ["wire-1"]);
    assert!(core
        .compose_subscribe_native_session(&s, &mut port, NOW, &req)
        .is_err());
    assert_eq!(port.opened.len(), 1);
}

fn no_control(db: &Scratch) {
    let observer = rusqlite::Connection::open_with_flags(
        db.0.join("events.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    for table in [
        "harness_writer",
        "dispatch_approval",
        "dispatch_grant",
        "dispatch_run",
        "chat_attempts",
        "chat_messages",
    ] {
        let count: i64 = observer
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0, "unexpected change in {table}");
    }
}

#[test]
fn w4_s06_normal() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut port = Port::default();
    let (req, _) = setup(&mut core, &mut port);
    let history = core
        .harness_inspect_session(
            &mut port,
            NOW,
            &InspectNativeSession {
                request_id: "history".into(),
                session_id: req.session_id.clone(),
                scope_id: req.scope_id.clone(),
            },
        )
        .unwrap();
    assert_eq!(history.history, ["prior"]);
    assert_eq!(port.inspected, 1);
    assert!(port.opened.is_empty());
    let a = reader().with_purpose("window-a");
    let b = reader().with_purpose("window-b");
    let (sub, mut cursor) = core
        .compose_subscribe_native_session(&a, &mut port, NOW, &req)
        .unwrap();
    let start = cursor.clone();
    assert_eq!(sub.until, END);
    let key = port.opened[0].key.clone();
    let first = event(&sub.subscription_id, "one");
    assert_eq!(
        core.compose_deliver_native_event(&a, &mut port, NOW, &mut cursor, &key, &first)
            .unwrap()
            .as_deref(),
        Some("message-ref")
    );
    assert_ne!(cursor, start);
    let (replay, progress) = core
        .compose_subscribe_native_session(&a, &mut port, NOW, &req)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(cursor, progress);
    assert_eq!(port.opened.len(), 1);
    assert_eq!(
        core.compose_deliver_native_event(&a, &mut port, NOW, &mut cursor, &key, &first)
            .unwrap(),
        None
    );
    assert_eq!(cursor, progress);
    let (other, mut other_cursor) = core
        .compose_subscribe_native_session(
            &b,
            &mut port,
            NOW,
            &SubscribeNativeSession {
                request_id: "second-window".into(),
                ..req.clone()
            },
        )
        .unwrap();
    let cancel = CancelView {
        subscription_id: sub.subscription_id.clone(),
    };
    assert!(core
        .compose_cancel_native_session(&a, &mut port, &cancel)
        .unwrap());
    assert!(!core
        .compose_cancel_native_session(&a, &mut port, &cancel)
        .unwrap());
    assert_eq!(port.released, ["wire-1"]);
    assert_eq!(
        core.compose_deliver_native_event(
            &b,
            &mut port,
            NOW,
            &mut other_cursor,
            &key,
            &event(&other.subscription_id, "one")
        )
        .unwrap()
        .as_deref(),
        Some("message-ref")
    );
    drop(core);
    check_reopen(&db, &mut port, req, &a, &key, cursor);
    assert_eq!(port.opened.len(), 3);
    assert_eq!(port.released, ["wire-1"]);
    no_control(&db);
}

fn check_reopen(
    db: &Scratch,
    port: &mut Port,
    req: SubscribeNativeSession,
    a: &SessionPrincipal,
    key: &NativeKey,
    cursor: ReadViewChanges,
) {
    let mut core = db.open();
    let (fresh, mut new_cursor) = core
        .compose_subscribe_native_session(
            a,
            port,
            NOW,
            &SubscribeNativeSession {
                request_id: "resub".into(),
                ..req
            },
        )
        .unwrap();
    assert_ne!(fresh.subscription_id, cursor.subscription_id);
    assert_ne!(new_cursor.change_cursor_id, cursor.change_cursor_id);
    let first = event(&cursor.subscription_id, "one");
    let mut stale = ReadViewChanges {
        subscription_id: fresh.subscription_id.clone(),
        ..cursor
    };
    let new = event(&fresh.subscription_id, "two");
    assert!(matches!(
        core.compose_deliver_native_event(a, port, NOW, &mut stale, key, &new),
        Err(Failure::Reset(_))
    ));
    assert!(core
        .compose_deliver_native_event(a, port, NOW, &mut new_cursor, key, &first)
        .is_err());
    assert_eq!(
        core.compose_deliver_native_event(
            a,
            port,
            NOW,
            &mut new_cursor,
            key,
            &event(&fresh.subscription_id, "one")
        )
        .unwrap(),
        None
    );
    assert_eq!(
        core.compose_deliver_native_event(a, port, NOW, &mut new_cursor, key, &new)
            .unwrap()
            .as_deref(),
        Some("message-ref")
    );
}

#[test]
fn malformed_references_never_advance_progress() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut port = Port::default();
    let (req, _) = setup(&mut core, &mut port);
    let s = reader();
    let (sub, mut cursor) = core
        .compose_subscribe_native_session(&s, &mut port, NOW, &req)
        .unwrap();
    let key = port.opened[0].key.clone();
    let start = cursor.clone();
    let mut notice = event(&sub.subscription_id, "id");
    for (id, content) in [
        ("", "ok"),
        ("id", "  "),
        ("id", "raw\nmessage"),
        ("../file", "ok"),
    ] {
        notice.event_id = id;
        notice.content_ref = content;
        assert!(matches!(
            core.compose_deliver_native_event(&s, &mut port, NOW, &mut cursor, &key, &notice),
            Err(Failure::Invalid(_))
        ));
        assert_eq!(cursor, start);
    }
    let mut valid = event(&sub.subscription_id, "id");
    core.compose_deliver_native_event(&s, &mut port, NOW, &mut cursor, &key, &valid)
        .unwrap()
        .unwrap();
    valid.content_ref = "different";
    let saved = cursor.clone();
    assert!(matches!(
        core.compose_deliver_native_event(&s, &mut port, NOW, &mut cursor, &key, &valid),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(cursor, saved);
}

#[test]
fn w4_s06_reject() {
    for reason in [
        "cancel",
        "local",
        "revoke",
        "expire",
        "generation",
        "reselect",
        "regrant",
        "disconnect",
        "host",
    ] {
        let db = Scratch::new();
        let mut core = db.open();
        let mut port = Port::default();
        let (req, chat) = setup(&mut core, &mut port);
        let mut s = reader();
        let (sub, mut cursor) = core
            .compose_subscribe_native_session(&s, &mut port, NOW, &req)
            .unwrap();
        let key = port.opened[0].key.clone();
        let original = cursor.clone();
        let cancel = CancelView {
            subscription_id: sub.subscription_id.clone(),
        };
        let mut now = NOW;
        match reason {
            "cancel" => assert!(core
                .compose_cancel_native_session(&s, &mut port, &cancel)
                .unwrap()),
            "local" => core
                .compose_cancel_view(&s, 1_798_156_800, &cancel)
                .unwrap(),
            "revoke" => core.harness_revoke_read_grant("first").unwrap(),
            "reselect" => {
                core.harness_select_scope(&chat, "a", None, ScopeFacts::default())
                    .unwrap();
            }
            "regrant" => {
                core.harness_revoke_read_grant("first").unwrap();
                grant(&mut core, "replacement");
            }
            "expire" => now = "2026-12-25T01:01:00+01:00",
            "generation" => assert_eq!(
                core.harness_advance_generation("a", Some(&mut port), NOW)
                    .unwrap(),
                2
            ),
            "disconnect" => s = s.offline(),
            "host" => s = s.without_permission("external_read"),
            _ => unreachable!(),
        }
        for user in [&s, &reader()] {
            let result = core.compose_deliver_native_event(
                user,
                &mut port,
                now,
                &mut cursor,
                &key,
                &event(&sub.subscription_id, "late"),
            );
            assert_eq!(result, Err(Failure::Closed), "{reason}");
            assert_eq!(cursor, original);
        }
        assert_eq!(port.released, ["wire-1"], "{reason}");
        assert_eq!(port.opened.len(), 1);
        no_control(&db);
    }
}

#[test]
fn missing_subscription_and_foreign_notifications_do_not_touch_owner_progress() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut port = Port::default();
    let (req, _) = setup(&mut core, &mut port);
    let s = reader();
    let key = NativeKey {
        source_id: "vendor".into(),
        account_id: "acct".into(),
        profile_id: "profile".into(),
        native_thread: "thread".into(),
    };
    let mut fake = ReadViewChanges {
        subscription_id: "hsub-1".into(),
        change_cursor_id: "cur-1".into(),
    };
    assert!(core
        .compose_deliver_native_event(&s, &mut port, NOW, &mut fake, &key, &event("hsub-1", "one"))
        .is_err());
    for guest in [
        s.clone().without_permission("read"),
        s.clone().without_permission("external_read"),
        SessionPrincipal::for_user(
            "stranger",
            "vendor",
            "acct",
            "profile",
            "archive",
            "scope",
            &["read", "external_read"],
        ),
        SessionPrincipal::for_user(
            "owner",
            "other",
            "acct",
            "profile",
            "archive",
            "scope",
            &["read", "external_read"],
        ),
    ] {
        assert!(core
            .compose_subscribe_native_session(&guest, &mut port, NOW, &req)
            .is_err());
    }
    assert!(port.opened.is_empty());
    let (sub, mut cursor) = core
        .compose_subscribe_native_session(&s, &mut port, NOW, &req)
        .unwrap();
    let original = cursor.clone();
    let foreign = s.clone().with_purpose("other");
    assert!(core
        .compose_subscribe_native_session(&foreign, &mut port, NOW, &req)
        .is_err());
    assert!(core
        .compose_cancel_native_session(
            &foreign,
            &mut port,
            &CancelView {
                subscription_id: sub.subscription_id.clone()
            }
        )
        .is_err());
    let other = NativeKey {
        profile_id: "other".into(),
        ..key.clone()
    };
    let wrong_thread = NativeKey {
        native_thread: "other".into(),
        ..key.clone()
    };
    let mut notice = event(&sub.subscription_id, "one");
    for (user, target, generation) in [
        (&foreign, &key, 1),
        (&s, &other, 1),
        (&s, &wrong_thread, 1),
        (&s, &key, 2),
    ] {
        notice.generation = generation;
        assert!(core
            .compose_deliver_native_event(user, &mut port, NOW, &mut cursor, target, &notice)
            .is_err());
        assert_eq!(cursor, original);
    }
    notice.generation = 1;
    assert_eq!(
        core.compose_deliver_native_event(&s, &mut port, NOW, &mut cursor, &key, &notice)
            .unwrap()
            .as_deref(),
        Some("message-ref")
    );
    assert!(port.released.is_empty());
    assert_eq!(port.opened.len(), 1);
}

#[test]
fn failed_cursor_write_rolls_back_seen_marker() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut port = Port::default();
    let (req, _) = setup(&mut core, &mut port);
    let s = reader();
    let (sub, mut cursor) = core
        .compose_subscribe_native_session(&s, &mut port, NOW, &req)
        .unwrap();
    let key = port.opened[0].key.clone();
    let before = cursor.clone();
    let fault = rusqlite::Connection::open(db.0.join("events.db")).unwrap();
    fault
        .execute_batch(
            "CREATE TRIGGER fail_progress BEFORE UPDATE ON events_subscription_progress
        BEGIN SELECT RAISE(ABORT, 'simulated interruption'); END;",
        )
        .unwrap();
    let notice = event(&sub.subscription_id, "one");
    assert!(matches!(
        core.compose_deliver_native_event(&s, &mut port, NOW, &mut cursor, &key, &notice),
        Err(Failure::Unavailable(_))
    ));
    assert_eq!(cursor, before);
    fault.execute_batch("DROP TRIGGER fail_progress").unwrap();
    assert_eq!(
        core.compose_deliver_native_event(&s, &mut port, NOW, &mut cursor, &key, &notice)
            .unwrap()
            .as_deref(),
        Some("message-ref")
    );
    assert_ne!(cursor, before);
}

#[test]
fn host_deadline_limits_the_wire() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut port = Port::default();
    let (req, _) = setup(&mut core, &mut port);
    let s = reader().with_grant_expiry(2, 1_798_156_830);
    let (sub, mut cursor) = core
        .compose_subscribe_native_session(&s, &mut port, NOW, &req)
        .unwrap();
    let key = port.opened[0].key.clone();
    let deadline = "2026-12-25T00:00:30Z";
    assert_eq!(port.opened[0].until, deadline);
    assert_eq!(sub.until, deadline);
    let changed = SubscribeNativeSession {
        until: "2026-12-25T00:00:45Z".into(),
        ..req
    };
    assert_eq!(
        core.compose_subscribe_native_session(&s, &mut port, NOW, &changed)
            .unwrap_err()
            .code,
        handoff::api::code::REQUEST_MISMATCH
    );
    let invalid = SubscribeNativeSession {
        until: "2026-02-31T00:00:00Z".into(),
        ..changed
    };
    assert_eq!(
        core.compose_subscribe_native_session(&s, &mut port, NOW, &invalid)
            .unwrap_err()
            .code,
        handoff::api::code::INVALID
    );
    assert_eq!(port.opened.len(), 1);
    assert!(core
        .compose_deliver_native_event(
            &s,
            &mut port,
            deadline,
            &mut cursor,
            &key,
            &event(&sub.subscription_id, "late")
        )
        .is_err());
    assert_eq!(port.released, ["wire-1"]);
}

#[test]
fn same_actor_label_does_not_let_a_bot_cancel_the_user() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut port = Port::default();
    let (req, _) = setup(&mut core, &mut port);
    let owner = reader();
    let (sub, mut cursor) = core
        .compose_subscribe_native_session(&owner, &mut port, NOW, &req)
        .unwrap();
    let bot = reader().as_bot_actor("owner");
    let cancel = CancelView {
        subscription_id: sub.subscription_id.clone(),
    };
    core.compose_cancel_view(&bot, 1_798_156_800, &cancel)
        .unwrap();
    assert_eq!(
        core.compose_cancel_native_session(&bot, &mut port, &cancel),
        Err(Failure::Denied)
    );
    assert!(port.released.is_empty());
    let key = port.opened[0].key.clone();
    assert_eq!(
        core.compose_deliver_native_event(
            &owner,
            &mut port,
            NOW,
            &mut cursor,
            &key,
            &event(&sub.subscription_id, "authorized")
        )
        .unwrap()
        .as_deref(),
        Some("message-ref")
    );
}

#[test]
fn subscription_seals_the_original_grant_before_the_first_poll() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut port = Port::default();
    let (mut req, _) = setup(&mut core, &mut port);
    let sub = core
        .harness_subscribe_session(&mut port, NOW, &req)
        .unwrap();
    drop(core);
    let mut core = db.open();
    let replay = core
        .harness_subscribe_session(&mut port, NOW, &req)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.subscription_id, sub.subscription_id);
    assert_eq!(replay.until, sub.until);
    core.harness_revoke_read_grant("first").unwrap();
    grant(&mut core, "replacement");
    let old = core
        .harness_subscribe_session(&mut port, NOW, &req)
        .unwrap();
    assert!(old.replayed);
    assert_eq!(old.subscription_id, sub.subscription_id);
    let log = rusqlite::Connection::open(db.0.join("events.db")).unwrap();
    let original: String = log
        .query_row(
            "SELECT outcome FROM harness_read_log WHERE request_id='listen'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let original: serde_json::Value = serde_json::from_str(&original).unwrap();
    assert_eq!(original["observationBasis"]["grant_id"], "first");
    assert_eq!(port.opened.len(), 1);
    req.request_id = "explicit-new".into();
    let new = core
        .harness_subscribe_session(&mut port, NOW, &req)
        .unwrap();
    assert_ne!(sub.subscription_id, new.subscription_id);
    assert_eq!(port.opened.len(), 2);
}

#[test]
fn grant_changed_while_subscribing_releases_the_wire_without_reregistering() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut port = Port::default();
    let (req, _) = setup(&mut core, &mut port);
    let mut other = db.open();
    port.on_open = Some(Box::new(move || {
        other.harness_revoke_read_grant("first").unwrap();
        grant(&mut other, "replacement");
    }));
    assert!(core
        .harness_subscribe_session(&mut port, NOW, &req)
        .is_err());
    drop(core);
    assert!(db
        .open()
        .harness_subscribe_session(&mut port, NOW, &req)
        .is_err());
    assert_eq!(port.opened.len(), 1);
    assert_eq!(port.released, ["wire-1"]);
}
