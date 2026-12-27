use mock_acp::{Admission, Delivery, Error, Event, MockPipe, Open, Permission, Protocol, Scope};
use serde_json::{json, Value};

fn scope(client: &str) -> Scope {
    Scope {
        client: client.into(),
        account: "account".into(),
        profile: "profile".into(),
        instance: "instance".into(),
        generation: 1,
        connection: 1,
        chat: "same-chat".into(),
    }
}

fn grant(owner: &Scope, operation: Open) -> Admission {
    Admission::Granted {
        scope: owner.clone(),
        cwd: "/fixture".into(),
        operation,
    }
}

fn send(p: &mut Protocol, s: &Scope, v: Value) -> Result<Delivery, Error> {
    p.receive(s, &serde_json::to_vec(&v).unwrap())
}

fn reply(n: u64, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":n,"result":result})
}

fn setup(s: &Scope, operation: Open) -> Protocol {
    let mut p = Protocol::start(grant(s, operation), || MockPipe::new(s.clone())).unwrap();
    assert_eq!(p.open(), Err(Error::State));
    let frame = reply(
        1,
        json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true}}),
    );
    send(&mut p, s, frame).unwrap();
    p.open().unwrap();
    p
}

fn selected(model: &str) -> Value {
    json!({"type":"select","id":"model-choice","category":"model","currentValue":model,
        "options":[{"value":model},{"value":"second"}]})
}

fn ready(s: &Scope) -> Protocol {
    let mut p = setup(s, Open::New);
    let response = reply(
        2,
        json!({"sessionId":"thread-7","configOptions":[selected(&s.client)]}),
    );
    let event = send(&mut p, s, response).unwrap();
    assert_eq!(event.session.as_deref(), Some("thread-7"));
    assert_eq!(event.scope, *s);
    assert_eq!(p.sent()[1]["method"], "session/new");
    p
}

fn permission(id: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission","params":{
        "sessionId":"thread-7","toolCall":{"toolCallId":"tool-1"},
        "options":[{"optionId":"yes","kind":"allow_once","name":"Allow once"},
                   {"optionId":"no","kind":"reject_once","name":"Reject once"}]}})
}

fn take(p: &mut Protocol, s: &Scope, id: Value) -> Permission {
    match send(p, s, permission(id)).unwrap().event {
        Event::Permission(v) => *v,
        _ => panic!("expected permission"),
    }
}

fn update(session: &str, update: Value) -> Value {
    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":update}})
}

#[test]
fn report_and_unauthorized_do_not_even_open_a_mock_transport() {
    for mode in [Admission::ManualReport, Admission::Denied] {
        let r = Protocol::start(mode, || panic!("unexpected startup"));
        assert!(matches!(r, Err(Error::Unauthorized)));
    }
    let mut blank = scope("fixture");
    blank.account.clear();
    assert!(matches!(
        Protocol::start(grant(&blank, Open::New), || panic!("missing account")),
        Err(Error::Origin)
    ));
    assert!(matches!(
        Protocol::start(grant(&scope("a"), Open::New), || MockPipe::new(scope("b"))),
        Err(Error::Origin)
    ));
}

#[test]
fn missing_load_capability_and_version_mismatch_do_not_fall_back_to_new() {
    let s = scope("fixture");
    for caps in [json!({}), json!({"loadSession":false,"other":true})] {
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
        let event = send(
            &mut p,
            &s,
            reply(1, json!({"protocolVersion":1,"agentCapabilities":caps})),
        )
        .unwrap();
        assert_eq!(
            event.event,
            Event::Initialized {
                load_session: false
            }
        );
        assert_eq!(p.open(), Err(Error::Unsupported));
        assert_eq!(p.sent().len(), 1);
    }
    let mut p = Protocol::start(grant(&s, Open::New), || MockPipe::new(s.clone())).unwrap();
    assert_eq!(
        send(&mut p, &s, reply(1, json!({"protocolVersion":2}))),
        Err(Error::Unsupported)
    );
    assert!(p.open().is_err());
    assert_eq!(p.sent().len(), 1);
}

#[test]
fn load_is_explicit_replay_only_until_response_and_never_arms_old_permissions() {
    let s = scope("fixture");
    let mut p = setup(
        &s,
        Open::Load {
            session: "thread-7".into(),
        },
    );
    assert_eq!(p.sent()[1]["method"], "session/load");
    let u = update(
        "thread-7",
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"old"}}),
    );
    assert!(matches!(
        send(&mut p, &s, u.clone()).unwrap().event,
        Event::Replay { .. }
    ));
    assert!(send(&mut p, &s, permission(json!(1))).is_err());
    assert_eq!(
        send(&mut p, &s, reply(2, json!({"sessionId":"other"}))),
        Err(Error::Mismatch)
    );
    assert!(matches!(
        send(&mut p, &s, u.clone()).unwrap().event,
        Event::Replay { .. }
    ));
    send(&mut p, &s, reply(2, json!({}))).unwrap();
    assert!(matches!(
        send(&mut p, &s, u).unwrap().event,
        Event::Live { .. }
    ));
    assert_eq!(p.sent().len(), 2);
    assert!(p.models().is_none());
}

#[test]
fn same_chat_and_native_ids_are_isolated_by_each_trusted_coordinate() {
    let a = scope("opencode");
    let mut p = ready(&a);
    let ticket = take(&mut p, &a, json!(7));
    let mut peers = vec![scope("kimi-code")];
    for key in [
        "account",
        "profile",
        "instance",
        "generation",
        "connection",
        "chat",
    ] {
        let mut b = a.clone();
        match key {
            "account" => b.account.push('2'),
            "profile" => b.profile.push('2'),
            "instance" => b.instance.push('2'),
            "generation" => b.generation += 1,
            "connection" => b.connection += 1,
            _ => b.chat.push('2'),
        }
        peers.push(b);
    }
    for b in peers {
        let mut other = ready(&b);
        assert_eq!(other.models().unwrap().selected, b.client);
        let twin = take(&mut other, &b, json!(7));
        assert_eq!(send(&mut p, &b, permission(json!(8))), Err(Error::Origin));
        assert_eq!(p.reject(&twin), Err(Error::Mismatch));
        assert_eq!(other.reject(&ticket), Err(Error::Mismatch));
        assert_eq!(other.sent().len(), 2);
        other.reject(&twin).unwrap();
    }
    assert_eq!(p.sent().len(), 2);
    assert_eq!(p.models().unwrap().selected, "opencode");
    p.reject(&ticket).unwrap();
}

#[test]
fn malformed_rpc_does_not_consume_a_pending_call() {
    let s = scope("fixture");
    let mut p = setup(&s, Open::New);
    for bad in [
        br#"{"jsonrpc":"2.0","id":3,"result":{"sessionId":"wrong"}}"#.as_slice(),
        br#"{"jsonrpc":"2.0","id":"2","result":{"sessionId":"wrong"}}"#,
        br#"{"jsonrpc":"2.0","id":3,"id":2,"result":{"sessionId":"wrong"}}"#,
        br#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"a","sessionId":"b"}}"#,
        br#"{"jsonrpc":"2.0","id":2,"method":"foo","result":{"sessionId":"a"}}"#,
        br#"{"jsonrpc":"2.0","id":2,"error":{},"result":{"sessionId":"a"}}"#,
        br#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":" "}}"#,
        br#"[]"#,
    ] {
        assert!(p.receive(&s, bad).is_err());
        assert!(p.models().is_none());
    }
    let good = reply(2, json!({"sessionId":"thread-7"}));
    send(&mut p, &s, good.clone()).unwrap();
    assert!(send(&mut p, &s, good).is_err());
    assert_eq!(p.sent().len(), 2);
}

#[test]
fn reject_only_the_exact_dialogue_once_preserving_rpc_id_type() {
    let s = scope("fixture");
    let mut p = ready(&s);
    let a = take(&mut p, &s, json!(7));
    let b = take(&mut p, &s, json!("7"));
    assert_eq!(
        send(&mut p, &s, permission(json!(7))),
        Err(Error::Duplicate)
    );
    let mut wrong = a.clone();
    wrong.reject_once = "yes".into();
    assert_eq!(p.reject(&wrong), Err(Error::Mismatch));
    wrong = a.clone();
    wrong.call = "tool-2".into();
    assert_eq!(p.reject(&wrong), Err(Error::Mismatch));
    wrong = a.clone();
    wrong.session = "s2".into();
    assert_eq!(p.reject(&wrong), Err(Error::Mismatch));
    assert_eq!(p.sent().len(), 2);
    p.reject(&a).unwrap();
    assert!(p.reject(&a).is_err());
    assert_eq!(
        send(&mut p, &s, permission(json!(7))),
        Err(Error::Duplicate)
    );
    p.reject(&b).unwrap();
    assert_eq!(p.sent().len(), 4);
    assert_eq!(
        p.sent()[2],
        reply(7, json!({"outcome":{"outcome":"selected","optionId":"no"}}))
    );
    assert_eq!(p.sent()[3]["id"], "7");
}

#[test]
fn foreign_session_and_ambiguous_options_cannot_prompt_or_reply() {
    let s = scope("fixture");
    let mut p = ready(&s);
    let mut bad = permission(json!(1));
    bad["params"]["sessionId"] = json!("other");
    assert_eq!(send(&mut p, &s, bad), Err(Error::Mismatch));
    for opts in [
        json!([]),
        json!([{"optionId":"yes","kind":"allow_once"}]),
        json!([{"optionId":"x","kind":"allow_once"},{"optionId":"x","kind":"reject_once"}]),
        json!([{"optionId":"a","kind":"reject_once"},{"optionId":"b","kind":"reject_once"}]),
    ] {
        let mut f = permission(json!(2));
        f["params"]["options"] = opts;
        assert!(send(&mut p, &s, f).is_err());
    }
    assert_eq!(p.sent().len(), 2);
}

#[test]
fn grouped_and_live_model_options_replace_but_never_invent_candidates() {
    let s = scope("fixture");
    let mut p = ready(&s);
    let set = |value: Value| {
        update(
            "thread-7",
            json!({"sessionUpdate":"config_option_update","configOptions":[value]}),
        )
    };
    let mut grouped = selected("x");
    grouped["options"] = json!([{"group":"g","options":[{"value":"x"},{"value":"y"}]}]);
    send(&mut p, &s, set(grouped)).unwrap();
    assert_eq!(p.models().unwrap().values, ["x", "y"]);
    let mut foreign = set(selected("bad"));
    foreign["params"]["sessionId"] = json!("other");
    assert!(send(&mut p, &s, foreign).is_err());
    assert_eq!(p.models().unwrap().selected, "x");
    for options in [
        json!([]),
        json!([selected("second")]),
        json!([selected("x"), selected("y")]),
        json!([{"category":"model","type":"select","id":"m","currentValue":"x","options":[{"value":"y"}]}]),
    ] {
        send(
            &mut p,
            &s,
            update(
                "thread-7",
                json!({"sessionUpdate":"config_option_update","configOptions":options}),
            ),
        )
        .unwrap();
        assert!(p.models().is_none());
    }
}

#[test]
fn failed_open_and_lost_receipt_never_resend() {
    let s = scope("fixture");
    let mut p = setup(&s, Open::New);
    let failure = json!({"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"offline"}});
    assert_eq!(send(&mut p, &s, failure).unwrap().event, Event::RemoteError);
    assert!(p.models().is_none());
    assert!(p.open().is_err());
    assert_eq!(p.sent().len(), 2);
    let mut p = setup(
        &s,
        Open::Load {
            session: "thread-7".into(),
        },
    );
    assert_eq!(p.disconnect(), Error::Unknown);
    assert_eq!(send(&mut p, &s, reply(2, json!({}))), Err(Error::Unknown));
    assert_eq!(p.open(), Err(Error::Unknown));
    assert_eq!(p.sent().len(), 2);
    let mut p = ready(&s);
    let a = take(&mut p, &s, json!(2));
    p.disconnect();
    assert!(p.models().is_none());
    assert_eq!(p.reject(&a), Err(Error::Unknown));
    assert_eq!(p.sent().len(), 2);
}

#[test]
fn rewriting_visible_fields_cannot_spend_another_pending_request() {
    let s = scope("fixture");
    let mut p = ready(&s);
    let mut a = take(&mut p, &s, json!(10));
    let b = take(&mut p, &s, json!(11));
    a.request = b.request.clone();
    assert_eq!(p.reject(&a), Err(Error::Mismatch));
    assert_eq!(p.sent().len(), 2);
    p.reject(&b).unwrap();
    let mut duplicate = ready(&s);
    let b2 = take(&mut duplicate, &s, json!(11));
    assert_eq!(duplicate.reject(&b), Err(Error::Mismatch));
    duplicate.reject(&b2).unwrap();
}

#[test]
fn capacity_does_not_evict_consumed_ids() {
    let s = scope("fixture");
    let mut p = ready(&s);
    for i in 0..256 {
        let t = take(&mut p, &s, json!(i));
        p.reject(&t).unwrap();
    }
    assert_eq!(send(&mut p, &s, permission(json!(256))), Err(Error::Limit));
    assert_eq!(
        send(&mut p, &s, permission(json!(0))),
        Err(Error::Duplicate)
    );
    assert_eq!(p.sent().len(), 258);
}

#[test]
fn conflicting_replay_cannot_turn_a_previous_rejection_into_an_allow() {
    let s = scope("fixture");
    let mut p = ready(&s);
    let stale = take(&mut p, &s, json!(11));
    let intact = take(&mut p, &s, json!(12));
    let mut changed = permission(json!(11));
    changed["params"]["options"][0]["kind"] = json!("reject_once");
    changed["params"]["options"][1]["kind"] = json!("allow_once");
    assert!(send(&mut p, &s, changed).is_err());
    assert!(p.reject(&stale).is_err());
    assert_eq!(p.sent().len(), 2);
    p.reject(&intact).unwrap();
    assert_eq!(p.sent()[2]["id"], 12);
}

#[path = "protocol/lifetime.rs"]
mod lifetime;

/// Shared synthetic inbound transcript. The caller opens explicitly after line 1,
/// observes an existing prompt 3 after line 2 and may reject 7 after line 5.
const SHARED: &str = include_str!("protocol/shared.jsonl");

#[test]
fn shared_frames_keep_mock_pipe_as_a_single_frame_fallback() {
    let s = scope("fixture");
    let mut p = Protocol::start(grant(&s, Open::New), || MockPipe::new(s.clone())).unwrap();
    let mut lines = SHARED.lines().map(str::as_bytes);
    let mut next = |p: &mut Protocol| p.receive(&s, lines.next().unwrap()).map(|d| d.event);
    assert_eq!(next(&mut p), Ok(Event::Initialized { load_session: true }));
    p.open().unwrap();
    assert_eq!(next(&mut p), Ok(Event::Opened));
    for kind in ["agent_message_chunk", "tool_call"] {
        assert_eq!(next(&mut p), Ok(Event::Live { kind: kind.into() }));
    }
    let Event::Permission(ticket) = next(&mut p).unwrap() else {
        panic!("expected permission");
    };
    assert_eq!(p.sent().len(), 2);
    p.reject(&ticket).unwrap();
    assert_eq!(
        p.sent()[2],
        reply(
            7,
            json!({"outcome":{"outcome":"selected","optionId":"deny"}})
        )
    );
    // No prompt is registered by the original single-frame API.
    assert_eq!(next(&mut p), Err(Error::State));
    assert!(lines.next().is_none());
    assert_eq!(p.sent().len(), 3);
}

#[path = "protocol/stream.rs"]
mod stream;
