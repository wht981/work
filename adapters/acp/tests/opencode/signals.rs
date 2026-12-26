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

fn require_clean_parent(s: &Scope, mut c: Client, wrong: Value) {
    let foreign = Scope {
        connection: s.connection + 1,
        ..s.clone()
    };
    let bytes = raw(wrong);
    assert_eq!(c.receive(&foreign, &bytes), Err(Error::Origin));
    assert_eq!(c.receive(s, &bytes), Err(Error::Mismatch));
    assert!(c.models(s, CWD).is_none());
    assert_eq!(c.sent().len(), 2);
    let valid = c.receive(s, &raw(opened())).unwrap();
    assert_eq!(valid.session.as_deref(), Some(ROOT));
    assert_eq!(c.models(s, CWD).unwrap().selected, "mock/one");
    assert_eq!(c.sent().len(), 2);
}

#[test]
fn response_metadata_must_not_seed_the_parent_catalogue() {
    let s = scope("opencode");
    for operation in [load(), Open::New] {
        for on_result in [true, false] {
            let mut wrong = opened();
            wrong["result"]["configOptions"] = config("mock/child");
            let body = if on_result {
                &mut wrong["result"]
            } else {
                &mut wrong
            };
            body["_meta"] = child();
            require_clean_parent(&s, opening(&s, operation.clone()), wrong);
        }
    }
}

#[test]
fn mismatched_result_coordinates_cannot_consume_the_expected_reply() {
    let s = scope("opencode");
    for (field, val) in [
        ("sessionId", "other"),
        ("cwd", "/other"),
        ("directory", "/other"),
    ] {
        let mut wrong = opened();
        wrong["result"][field] = json!(val);
        require_clean_parent(&s, opening(&s, load()), wrong);
    }
    let mut wrong = opened();
    wrong["sessionId"] = json!("another");
    require_clean_parent(&s, opening(&s, Open::New), wrong);
}

#[test]
fn only_correlated_limits_may_stop_an_open() {
    let s = scope("opencode");
    for data in [
        json!({"sessionId":"another","errorName":"provider.quota"}),
        json!({"sessionId":"wrong","cwd":CWD}),
        json!({"cwd":"/other","errorName":"provider.rate-limit"}),
        json!({"directory":"/other","errorName":"provider.quota"}),
        json!({"sessionId":ROOT,"cwd":CWD,"errorName":"provider.quota","_meta":child()}),
    ] {
        for code in [-32000, -32602] {
            let mut wrong = failure(data.clone());
            wrong["error"]["code"] = json!(code);
            require_clean_parent(&s, opening(&s, load()), wrong);
        }
    }
    let mut c = opening(&s, load());
    let mut correlated = failure(json!({"sessionId":ROOT,"cwd":CWD,"errorName":"provider.quota"}));
    correlated["error"]["code"] = json!(-32000);
    assert_eq!(
        c.receive(&s, &raw(correlated)).unwrap().refusal,
        Some(Refusal::ProviderLimit)
    );
    assert!(c.open().is_err());
    assert_eq!(c.sent().len(), 2);
}
