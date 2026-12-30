//! W4's public event port. Rejecting a late event must not advance the cursor.
use super::{environment::*, fixture::*, subscription::request};
use handoff::api::events::{CancelView, ReadViewChanges};
use records::{
    compose::SessionPrincipal,
    events::{Failure, NativeNotification},
    harness::SubscribeRequest,
    Core,
};

fn deliver(
    core: &mut Core,
    p: &mut Probe,
    s: &SessionPrincipal,
    cursor: &mut ReadViewChanges,
    origin: &SubscribeRequest,
    (id, event): (&str, &str),
    when: &str,
) -> Result<Option<String>, Failure> {
    core.compose_deliver_native_event(
        s,
        p,
        when,
        cursor,
        &origin.key,
        &NativeNotification {
            subscription_id: id,
            generation: origin.generation,
            event_id: event,
            content_ref: "message-ref",
        },
    )
}

#[test]
fn native_delivery_is_fenced_by_subscription_and_generation() {
    let db = Scratch::new();
    let mut core = db.open();
    register(&mut core);
    let mut p = Probe::default();
    let (r, _) = bound(&mut core, &mut p, "thread");
    let reader = SessionPrincipal::for_user(
        "owner",
        SOURCE,
        "account-local",
        "profile-local",
        "archive",
        "local",
        &["read", "external_read"],
    );
    let left = reader.with_purpose("left");
    let right = user("local").with_purpose("right");
    let (a, mut ac) = core
        .compose_subscribe_native_session(&left, &mut p, NOW, &request(&r, "sub-a"))
        .unwrap();
    let (b, mut bc) = core
        .compose_subscribe_native_session(&right, &mut p, NOW, &request(&r, "sub-b"))
        .unwrap();
    let aid = &a.subscription_id;
    let bid = &b.subscription_id;
    assert_ne!(aid, bid);
    let origin = p.subscriptions[0].clone();
    let before = ac.clone();
    assert!(deliver(&mut core, &mut p, &right, &mut ac, &origin, (aid, "1"), NOW).is_err());
    assert_eq!(ac, before);
    assert!(deliver(&mut core, &mut p, &left, &mut ac, &origin, (bid, "1"), NOW).is_err());
    assert_eq!(ac, before);
    let value = deliver(&mut core, &mut p, &left, &mut ac, &origin, (aid, "1"), NOW).unwrap();
    assert_eq!(value.as_deref(), Some("message-ref"));
    let after = ac.clone();
    assert_eq!(
        deliver(&mut core, &mut p, &left, &mut ac, &origin, (aid, "1"), NOW).unwrap(),
        None
    );
    assert_eq!(ac, after);
    let cancel = CancelView {
        subscription_id: ac.subscription_id.clone(),
    };
    assert!(core
        .compose_cancel_native_session(&left, &mut p, &cancel)
        .unwrap());
    assert!(deliver(
        &mut core,
        &mut p,
        &left,
        &mut ac,
        &origin,
        (aid, "late"),
        NOW
    )
    .is_err());
    assert_eq!(ac, after);
    assert_eq!(
        deliver(&mut core, &mut p, &right, &mut bc, &origin, (bid, "1"), NOW).unwrap(),
        value
    );
    let (again, mut next) = core
        .compose_subscribe_native_session(&left, &mut p, NOW, &request(&r, "sub-again"))
        .unwrap();
    assert_ne!(next.change_cursor_id, ac.change_cursor_id);
    ac.subscription_id.clone_from(&again.subscription_id);
    assert_eq!(
        deliver(
            &mut core,
            &mut p,
            &left,
            &mut next,
            &origin,
            (&again.subscription_id, "1"),
            NOW
        )
        .unwrap(),
        None
    );
    assert!(deliver(
        &mut core,
        &mut p,
        &left,
        &mut ac,
        &origin,
        (&again.subscription_id, "late"),
        NOW
    )
    .is_err());
    assert_eq!(
        deliver(
            &mut core,
            &mut p,
            &left,
            &mut next,
            &origin,
            (&again.subscription_id, "2"),
            NOW
        )
        .unwrap(),
        value
    );
    core.harness_advance_generation(ENV, Some(&mut p), NOW)
        .unwrap();
    assert!(deliver(
        &mut core,
        &mut p,
        &right,
        &mut bc,
        &origin,
        (bid, "late"),
        NOW
    )
    .is_err());
    assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 0);
    assert_eq!(db.count("SELECT count(*) FROM dispatch_approval"), 0);
    assert_eq!(db.count("SELECT count(*) FROM dispatch_grant"), 0);
    for when in [NOW, EXP] {
        let isolated = Scratch::new();
        let mut core = isolated.open();
        register(&mut core);
        let mut port = Probe::default();
        let (target, _) = bound(&mut core, &mut port, "late");
        let (view, mut cursor) = core
            .compose_subscribe_native_session(&left, &mut port, NOW, &request(&target, "watch"))
            .unwrap();
        let start = cursor.clone();
        let key = port.subscriptions[0].clone();
        if when == NOW {
            core.harness_revoke_read_grant("read").unwrap();
        }
        assert!(deliver(
            &mut core,
            &mut port,
            &left,
            &mut cursor,
            &key,
            (&view.subscription_id, "after"),
            when
        )
        .is_err());
        assert_eq!(cursor, start);
        assert_eq!(port.closed, ["handle-1"]);
    }
}
