use super::*;

fn failure(data: Value) -> Value {
    json!({"jsonrpc":"2.0","id":2,"error":{"code":-32602,"message":"synthetic rate limit text","data":data}})
}

#[test]
fn directory_mismatch_requires_the_correct_operation_and_never_redirects() {
    let s = scope("opencode");
    for (op, data, want) in [
        (
            load(),
            json!({"directory":"/elsewhere"}),
            Refusal::OtherDirectory,
        ),
        (
            load(),
            json!({"sessionId":ROOT,"cwd":CWD}),
            Refusal::OtherDirectory,
        ),
        (
            load(),
            json!({"sessionId":"wrong","cwd":CWD}),
            Refusal::Unclassified,
        ),
        (load(), json!({"cwd":CWD}), Refusal::Unclassified),
        (
            Open::New,
            json!({"directory":"/elsewhere"}),
            Refusal::Unclassified,
        ),
        (
            Open::New,
            json!({"errorName":"provider.quota"}),
            Refusal::ProviderLimit,
        ),
    ] {
        let mut c = opening(&s, op);
        let got = c.receive(&s, &raw(failure(data))).unwrap();
        assert_eq!(got.refusal, Some(want));
        assert!(c.open().is_err());
        assert!(c.models(&s, CWD).is_none());
        assert_eq!(c.sent().len(), 2);
    }
}

#[test]
fn retries_are_scoped_observations_not_actions() {
    let s = scope("opencode");
    let mut c = opening(&s, load());
    let info = json!({"attempt":1,"nextRetryAt":"2026-10-02T12:00:05.000Z","error":{"type":"provider.rate-limit","status":429,"message":"synthetic"}});
    let notice = |m: Value| {
        raw(update(
            json!({"sessionUpdate":"session_info_update","_meta":m}),
        ))
    };
    let retry = notice(json!({"opencode/retry":info}));
    let old = c.receive(&s, &retry).unwrap();
    assert!(matches!(old.event, Event::Replay { .. }));
    assert_eq!(old.retry, None);
    c.receive(&s, &raw(opened())).unwrap();
    let current = c.receive(&s, &retry).unwrap();
    assert_eq!(
        current.retry,
        Some(Retry::Scheduled {
            attempt: 1,
            rate_limited: true
        })
    );
    let mut sub = child();
    sub["opencode/retry"] = info;
    let n = c.receive(&s, &notice(sub)).unwrap();
    assert_eq!(n.session.as_deref(), Some("ses_child"));
    assert_eq!(n.retry, current.retry);
    assert_eq!(
        c.receive(&s, &notice(json!({"opencode/retry":null})))
            .unwrap()
            .retry,
        Some(Retry::Cleared)
    );
    assert_eq!(
        c.receive(&s, &notice(json!({"opencode/retry":{}}))),
        Err(Error::Malformed)
    );
    assert_eq!(c.sent().len(), 2);
    assert_eq!(c.disconnect(), Error::Unknown);
    assert_eq!(c.receive(&s, &retry), Err(Error::Unknown));
    assert_eq!(c.sent().len(), 2);
}
