use super::{environment::*, fixture::*};
use handoff::api::{events::CancelView, harness::SubscribeNativeSession};
use records::{events::NativeNotification, harness::ReadGrantInput};

pub(super) fn regrant() -> (
    Scratch,
    Probe,
    String,
    handoff::api::events::ReadViewChanges,
) {
    let db = Scratch::new();
    let mut core = db.open();
    register(&mut core);
    let mut p = Probe::default();
    let (r, _) = bound(&mut core, &mut p, "shared");
    let reader = user("local").with_purpose("left");
    let req = SubscribeNativeSession {
        request_id: "first".into(),
        session_id: r.session_id.unwrap(),
        scope_id: r.scope_id,
        until: EXP.into(),
    };
    let (sub, cursor) = core
        .compose_subscribe_native_session(&reader, &mut p, NOW, &req)
        .unwrap();
    core.harness_revoke_read_grant("read").unwrap();
    core.harness_register_read_grant(&ReadGrantInput {
        id: "replacement".into(),
        source_id: SOURCE.into(),
        account_id: "account-local".into(),
        profile_id: "profile-local".into(),
        expires_at: EXP.into(),
    })
    .unwrap();
    (db, p, sub.subscription_id, cursor)
}

#[test]
fn h6_delivery_reject() {
    let (db, mut p, id, mut cursor) = regrant();
    let reader = user("local").with_purpose("left");
    let before = cursor.clone();
    let origin = p.subscriptions[0].clone();
    let mut core = db.open();
    let result = core.compose_deliver_native_event(
        &reader,
        &mut p,
        NOW,
        &mut cursor,
        &origin.key,
        &NativeNotification {
            subscription_id: &id,
            generation: origin.generation,
            event_id: "late",
            content_ref: "synthetic",
        },
    );
    assert!(result.is_err());
    assert_eq!(cursor, before);
    assert_eq!(p.closed, ["handle-1"]);
    assert_eq!(p.subscriptions.len(), 1);
    assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 0);
}

#[test]
fn h6_normal() {
    let db = Scratch::new();
    let mut core = db.open();
    register(&mut core);
    let mut p = Probe::default();
    let (r, _) = bound(&mut core, &mut p, "shared");
    let a = user("local").with_purpose("a");
    let b = user("local").with_purpose("b");
    let mut req = SubscribeNativeSession {
        request_id: "a".into(),
        session_id: r.session_id.unwrap(),
        scope_id: r.scope_id,
        until: EXP.into(),
    };
    let (_, left) = core
        .compose_subscribe_native_session(&a, &mut p, NOW, &req)
        .unwrap();
    req.request_id = "b".into();
    let (sub, mut right) = core
        .compose_subscribe_native_session(&b, &mut p, NOW, &req)
        .unwrap();
    assert!(core
        .compose_cancel_native_session(
            &a,
            &mut p,
            &CancelView {
                subscription_id: left.subscription_id
            }
        )
        .unwrap());
    assert_eq!(p.closed, ["handle-1"]);
    let origin = p.subscriptions[1].clone();
    let event = NativeNotification {
        subscription_id: &sub.subscription_id,
        generation: origin.generation,
        event_id: "once",
        content_ref: "ref",
    };
    let old = right.clone();
    assert_eq!(
        core.compose_deliver_native_event(&b, &mut p, NOW, &mut right, &origin.key, &event)
            .unwrap()
            .as_deref(),
        Some("ref")
    );
    assert_ne!(right, old);
    let after = right.clone();
    assert!(core
        .compose_deliver_native_event(&b, &mut p, NOW, &mut right, &origin.key, &event)
        .unwrap()
        .is_none());
    assert_eq!(right, after);
    core.harness_advance_generation(ENV, Some(&mut p), NOW)
        .unwrap();
    let late = NativeNotification {
        event_id: "late",
        ..event
    };
    assert!(core
        .compose_deliver_native_event(&b, &mut p, NOW, &mut right, &origin.key, &late)
        .is_err());
    assert_eq!(right, after);
    assert_eq!(p.closed, ["handle-1", "handle-2"]);
    assert_eq!(p.subscriptions.len(), 2);
    assert!(p.inspections.is_empty());
    assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 0);
}
