use super::*;
use crate::harness::AvailabilitySignal::{Lost, Recovered};

#[test]
fn loss_between_polls_retires_only_the_original_session() {
    let mut w = fresh();
    let original = w.bind_session("W", "thread");
    let other = w.bind_session("W", "neighbor");
    let mut port = MockPort::default();
    let mut subscribe = |id: &str, handle: &str| {
        port.handle = Some(handle.into());
        w.core
            .harness_subscribe_session(
                &mut port,
                NOW,
                &SubscribeNativeSession {
                    request_id: handle.into(),
                    session_id: id.into(),
                    scope_id: w.scope.scope_id.clone(),
                    until: EXPIRES.into(),
                },
            )
            .unwrap()
            .subscription_id
    };
    let old = subscribe(&original.id, "first");
    let neighbor = subscribe(&other.id, "other");
    w.core
        .harness_note_availability(&original.id, Lost, false)
        .unwrap();
    w.core
        .harness_note_availability(&original.id, Recovered, true)
        .unwrap();
    w.core.harness_sweep(NOW, Some(&mut port)).unwrap();
    assert_eq!(
        w.core
            .harness_poll_subscription(&mut port, &old, NOW)
            .unwrap(),
        "stopped"
    );
    assert_eq!(
        w.core
            .harness_poll_subscription(&mut port, &neighbor, NOW)
            .unwrap(),
        "active"
    );
    assert_eq!(port.unsubscribed, ["first"]);
    assert_eq!(port.subscribe_calls, 2);
}

#[test]
fn missing_handle_never_means_active() {
    let mut w = fresh();
    let original = w.bind_session("W", "thread");
    let mut port = MockPort {
        handle: Some(" ".into()),
        ..Default::default()
    };
    let sub = w
        .core
        .harness_subscribe_session(
            &mut port,
            NOW,
            &SubscribeNativeSession {
                request_id: "empty".into(),
                session_id: original.id,
                scope_id: w.scope.scope_id,
                until: EXPIRES.into(),
            },
        )
        .unwrap();
    for _ in 0..2 {
        assert_eq!(
            w.core
                .harness_poll_subscription(&mut port, &sub.subscription_id, NOW)
                .unwrap(),
            "stopped"
        );
    }
    assert_eq!(port.subscribe_calls, 1);
    assert!(port.unsubscribed.is_empty());
}

#[test]
fn external_writer_cannot_be_replaced_by_another_request() {
    let mut w = fresh();
    let s = w.bind_session("W", "thread");
    w.core.harness_note_writer(&s.id, "outside").unwrap();
    w.core.harness_note_writer(&s.id, "outside").unwrap();
    assert_eq!(
        err_code(w.core.harness_note_writer(&s.id, "mine")),
        code::WRITE_LOCK_HELD
    );
    assert_eq!(
        err_code(w.preview(&w.resume_req(&s.id))),
        code::WRITE_LOCK_HELD
    );
}

#[test]
fn regrant_between_live_polls_cannot_reauthorize_existing_handle() {
    let mut w = fresh();
    let s = w.bind_session("W", "thread");
    let mut port = MockPort {
        handle: Some("first".into()),
        ..Default::default()
    };
    let mut req = SubscribeNativeSession {
        request_id: "old".into(),
        session_id: s.id,
        scope_id: w.scope.scope_id,
        until: EXPIRES.into(),
    };
    let old = w
        .core
        .harness_subscribe_session(&mut port, NOW, &req)
        .unwrap()
        .subscription_id;
    assert_eq!(
        w.core
            .harness_poll_subscription(&mut port, &old, NOW)
            .unwrap(),
        "active"
    );
    w.core.harness_revoke_read_grant("g1").unwrap();
    w.core
        .harness_register_read_grant(&grant("g2", "vendorA", "account1", "profile1", EXPIRES))
        .unwrap();
    for _ in 0..2 {
        assert_eq!(
            w.core
                .harness_poll_subscription(&mut port, &old, NOW)
                .unwrap(),
            "stopped"
        );
    }
    assert!(
        w.core
            .harness_subscribe_session(&mut port, NOW, &req)
            .unwrap()
            .replayed
    );
    assert_eq!(port.subscribe_calls, 1);
    assert_eq!(port.unsubscribed, ["first"]);
    port.handle = Some("second".into());
    req.request_id = "fresh".into();
    let next = w
        .core
        .harness_subscribe_session(&mut port, NOW, &req)
        .unwrap()
        .subscription_id;
    assert_ne!(next, old);
    assert_eq!(
        w.core
            .harness_poll_subscription(&mut port, &next, NOW)
            .unwrap(),
        "active"
    );
    assert_eq!(port.subscribe_calls, 2);
}

#[test]
fn legacy_receipt_without_creation_evidence_cannot_start_delivery() {
    check_first_poll(true);
}

#[test]
fn regrant_before_first_poll_cannot_extend_the_original_receipt() {
    check_first_poll(false);
}

fn check_first_poll(legacy: bool) {
    let mut w = fresh();
    let session = w.bind_session("W", "old-thread");
    let deadline = "2026-12-25T01:00:00Z";
    w.core
        .harness_register_read_grant(&grant("short", "vendorA", "account1", "profile1", deadline))
        .unwrap();
    let mut port = MockPort {
        handle: Some("old-wire".into()),
        ..Default::default()
    };
    let mut req = SubscribeNativeSession {
        request_id: "original".into(),
        session_id: session.id,
        scope_id: w.scope.scope_id,
        until: EXPIRES.into(),
    };
    let first = w
        .core
        .harness_subscribe_session(&mut port, NOW, &req)
        .unwrap();
    assert_eq!(first.until, deadline);
    if legacy {
        // Prior releases stored an otherwise valid receipt without the basis.
        // Even unchanged live authority must not be used to backfill this row.
        assert_eq!(
            w.core
                .db
                .execute(
                    "UPDATE harness_read_log SET outcome=json_remove(outcome,'$.observationBasis')
             WHERE request_id=? AND json_type(outcome,'$.observationBasis')='object'",
                    [&req.request_id],
                )
                .unwrap(),
            1
        );
    } else {
        w.core
            .harness_revoke_read_grants_for_subject("vendorA", "account1", "profile1")
            .unwrap();
        w.core
            .harness_register_read_grant(&grant(
                "replacement",
                "vendorA",
                "account1",
                "profile1",
                EXPIRES,
            ))
            .unwrap();
    }
    let receipt = |db: &rusqlite::Connection| -> String {
        db.query_row(
            "SELECT outcome FROM harness_read_log WHERE request_id='original'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    let original = receipt(&w.core.db);
    for _ in 0..2 {
        let replay = w
            .core
            .harness_subscribe_session(&mut port, NOW, &req)
            .unwrap();
        assert!(replay.replayed);
        assert_eq!(replay.subscription_id, first.subscription_id);
        assert_eq!(replay.until, deadline);
        assert_eq!(
            w.core
                .harness_poll_subscription(&mut port, &first.subscription_id, NOW)
                .unwrap(),
            "stopped"
        );
        assert_eq!(receipt(&w.core.db), original);
        assert_eq!(port.unsubscribed, ["old-wire"]);
        assert_eq!(port.subscribe_calls, 1);
    }
    req.request_id = "explicit-new".into();
    port.handle = Some("new-wire".into());
    let new = w
        .core
        .harness_subscribe_session(&mut port, NOW, &req)
        .unwrap();
    assert!(!new.replayed);
    assert_ne!(new.subscription_id, first.subscription_id);
    assert_eq!(new.until, if legacy { deadline } else { EXPIRES });
    assert_eq!(
        w.core
            .harness_poll_subscription(&mut port, &new.subscription_id, NOW)
            .unwrap(),
        "active"
    );
    assert_eq!(port.unsubscribed, ["old-wire"]);
    assert_eq!((port.subscribe_calls, port.inspect_calls), (2, 0));
}
