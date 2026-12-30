use super::{environment::*, fixture::*};
use handoff::api::{
    code,
    harness::{InspectNativeSession, PreviewSessionRoute, SubscribeNativeSession},
};

pub fn request(r: &PreviewSessionRoute, id: &str) -> SubscribeNativeSession {
    SubscribeNativeSession {
        request_id: id.into(),
        session_id: r.session_id.clone().unwrap(),
        scope_id: r.scope_id.clone(),
        until: EXP.into(),
    }
}

#[test]
fn w8_s06_normal() {
    let db = Scratch::new();
    let mut core = db.open();
    register(&mut core);
    let mut p = Probe::default();
    let (a, _) = bound(&mut core, &mut p, "one");
    let (b, _) = bound(&mut core, &mut p, "two");
    let inspect = InspectNativeSession {
        request_id: "read-only".into(),
        session_id: a.session_id.clone().unwrap(),
        scope_id: a.scope_id.clone(),
    };
    let history = core.harness_inspect_session(&mut p, NOW, &inspect).unwrap();
    assert_eq!(history.history, ["turn-ref"]);
    assert_eq!(p.inspections.len(), 1);
    assert!(p.subscriptions.is_empty());
    let first = request(&a, "watch-a");
    let left = core.harness_subscribe_session(&mut p, NOW, &first).unwrap();
    let right = core
        .harness_subscribe_session(&mut p, NOW, &request(&b, "watch-b"))
        .unwrap();
    assert_ne!(left.subscription_id, right.subscription_id);
    assert_eq!(p.subscriptions[0].key, p.inspections[0].key);
    assert_eq!(p.subscriptions[1].key.native_thread, "two");
    let replay = core.harness_subscribe_session(&mut p, NOW, &first).unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.subscription_id, left.subscription_id);
    assert_eq!(p.subscriptions.len(), 2);
    for cancelled in [true, false] {
        assert_eq!(
            core.harness_cancel_subscription(&mut p, &left.subscription_id)
                .unwrap(),
            cancelled
        );
    }
    assert_eq!(p.closed, ["handle-1"]);
    assert_eq!(
        core.harness_poll_subscription(&mut p, &right.subscription_id, NOW)
            .unwrap(),
        "active"
    );
    let again = core
        .harness_subscribe_session(&mut p, NOW, &request(&a, "resubscribe"))
        .unwrap();
    assert_ne!(again.subscription_id, left.subscription_id);
    assert_eq!(
        core.harness_poll_subscription(&mut p, &left.subscription_id, NOW)
            .unwrap(),
        "cancelled"
    );
    assert_eq!(
        core.harness_poll_subscription(&mut p, &again.subscription_id, NOW)
            .unwrap(),
        "active"
    );
    assert_eq!(p.subscriptions.len(), 3);
    for id in [right.subscription_id, again.subscription_id] {
        assert!(core.harness_cancel_subscription(&mut p, &id).unwrap());
    }
    assert_eq!(p.closed, ["handle-1", "handle-2", "handle-3"]);
}

#[test]
fn w8_s06_reject() {
    for reason in ["withdrawn", "expired", "generation"] {
        let db = Scratch::new();
        let mut core = db.open();
        register(&mut core);
        let mut p = Probe::default();
        let (r, _) = bound(&mut core, &mut p, "observed");
        let req = request(&r, "watch");
        let id = core
            .harness_subscribe_session(&mut p, NOW, &req)
            .unwrap()
            .subscription_id;
        let when = match reason {
            "withdrawn" => {
                core.harness_revoke_read_grant("read").unwrap();
                NOW
            }
            "generation" => {
                core.harness_advance_generation(ENV, Some(&mut p), NOW)
                    .unwrap();
                NOW
            }
            _ => EXP,
        };
        for _ in 0..2 {
            assert_eq!(
                core.harness_poll_subscription(&mut p, &id, when).unwrap(),
                "stopped"
            );
        }
        assert!(!core.harness_cancel_subscription(&mut p, &id).unwrap());
        let error = core
            .harness_subscribe_session(&mut p, when, &request(&r, "late"))
            .unwrap_err();
        assert!(
            [
                code::AUTHORIZATION_WITHDRAWN,
                code::AUTHORIZATION_EXPIRED,
                code::REVISION_MISMATCH
            ]
            .contains(&error.code.as_str()),
            "{error:?}"
        );
        assert_eq!(p.subscriptions.len(), 1);
        assert_eq!(p.closed, ["handle-1"]);
        assert!(p.inspections.is_empty());
    }
}
