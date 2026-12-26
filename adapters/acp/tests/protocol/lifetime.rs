use super::*;

fn invalid_requests() -> Vec<Value> {
    let frame = permission(json!(11));
    let mut cross = frame.clone();
    cross["params"]["sessionId"] = json!("thread-8");
    cross["params"]["options"][0]["kind"] = json!("reject_once");
    cross["params"]["options"][1]["kind"] = json!("allow_once");
    let mut incomplete = frame.clone();
    incomplete["params"]["toolCall"] = json!({});
    let mut no_method = frame.clone();
    no_method.as_object_mut().unwrap().remove("method");
    let mut other = frame.clone();
    other["method"] = json!("session/update");
    let mut no_session = frame.clone();
    no_session["params"]
        .as_object_mut()
        .unwrap()
        .remove("sessionId");
    let mut mixed = frame;
    mixed["result"] = json!({});
    vec![
        cross,
        incomplete,
        no_method,
        other,
        no_session,
        mixed,
        json!({"jsonrpc":"2.0","id":11}),
        json!({"jsonrpc":"2.0","id":11,"method":"session/request_permission"}),
    ]
}

#[test]
fn failure_before_or_after_issue_seals_only_that_id() {
    let s = scope("fixture");
    for bad in invalid_requests() {
        for first in [true, false] {
            let mut p = ready(&s);
            let other = take(&mut p, &s, json!(12));
            let stale = first.then(|| take(&mut p, &s, json!(11)));
            assert!(send(&mut p, &s, bad.clone()).is_err());
            if let Some(ticket) = stale {
                assert!(p.reject(&ticket).is_err());
            }
            assert!(send(&mut p, &s, permission(json!(11))).is_err());
            assert_eq!(p.sent().len(), 2);
            p.reject(&other).unwrap();
            assert_eq!(p.sent()[2]["id"], 12);
        }
    }
}

#[test]
fn loading_or_initializing_cannot_arm_a_later_replay() {
    let s = scope("fixture");
    let mut p = Protocol::start(
        grant(
            &s,
            Open::Load {
                session: "thread-7".into(),
            },
        ),
        || MockPipe::new(s.clone()),
    )
    .unwrap();
    // Agent request ids may collide with outbound initialize and load ids.
    assert!(send(&mut p, &s, permission(json!(1))).is_err());
    send(
        &mut p,
        &s,
        reply(
            1,
            json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true}}),
        ),
    )
    .unwrap();
    assert!(send(&mut p, &s, permission(json!(11))).is_err());
    p.open().unwrap();
    assert!(send(&mut p, &s, permission(json!(2))).is_err());
    send(&mut p, &s, reply(2, json!({}))).unwrap();
    for id in [1, 2, 11] {
        assert!(send(&mut p, &s, permission(json!(id))).is_err());
    }
    let fresh = take(&mut p, &s, json!(12));
    p.reject(&fresh).unwrap();
    assert_eq!(p.sent().len(), 3);
}

#[test]
fn foreign_origin_and_reverse_direction_do_not_consume_or_revoke() {
    let s = scope("fixture");
    let mut other = s.clone();
    other.connection += 1;
    let mut p = ready(&s);
    for issued in [true, false] {
        let mut current = ready(&s);
        let existing = issued.then(|| take(&mut current, &s, json!(11)));
        for bad in invalid_requests() {
            assert_eq!(send(&mut current, &other, bad), Err(Error::Origin));
        }
        let ticket = existing.unwrap_or_else(|| take(&mut current, &s, json!(11)));
        current.reject(&ticket).unwrap();
    }
    let ticket = take(&mut p, &s, json!(2));
    assert!(send(&mut p, &s, reply(2, json!({}))).is_err());
    p.reject(&ticket).unwrap();
    assert_eq!(p.sent().len(), 3);
}

#[test]
fn duplicate_wire_ids_revoke_each_ambiguous_request() {
    let s = scope("fixture");
    let mut p = ready(&s);
    let stale = take(&mut p, &s, json!(11));
    let bytes =
        br#"{"jsonrpc":"2.0","id":11,"id":"11","method":"session/request_permission","params":{}}"#;
    assert_eq!(p.receive(&s, bytes), Err(Error::Malformed));
    assert!(p.reject(&stale).is_err());
    assert!(send(&mut p, &s, permission(json!("11"))).is_err());
    assert_eq!(p.sent().len(), 2);
}

#[test]
fn saturated_invalid_id_set_still_revokes_existing_conflicts() {
    let s = scope("fixture");
    let mut p = ready(&s);
    let stale = take(&mut p, &s, json!(11));
    let other = take(&mut p, &s, json!(12));
    for n in 100..354 {
        assert!(send(&mut p, &s, json!({"jsonrpc":"2.0","id":n,"params":{}})).is_err());
    }
    assert_eq!(send(&mut p, &s, permission(json!(500))), Err(Error::Limit));
    assert!(send(&mut p, &s, invalid_requests().remove(0)).is_err());
    assert!(p.reject(&stale).is_err());
    p.reject(&other).unwrap();
    assert_eq!(p.sent().len(), 3);
}
