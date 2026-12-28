use mock_acp::{
    kimi_code::{Kimi, Signal, Stop, ToolStatus, Update, CLIENT},
    Admission, Error, Event, MockPipe, Open, Permission, Protocol, Scope,
};
use serde_json::{json, Value};

const VERSION: &str = "0.0.0-fixture";
const SESSION: &str = "thread-7";

fn scope() -> Scope {
    Scope {
        client: CLIENT.into(),
        account: "account-a".into(),
        profile: "isolated-home-a".into(),
        instance: "pipe-a".into(),
        generation: 1,
        connection: 1,
        chat: "same-chat".into(),
    }
}

fn grant(s: &Scope, operation: Open) -> Admission {
    Admission::Granted {
        scope: s.clone(),
        cwd: "/fixture/project".into(),
        operation,
    }
}

fn start(s: &Scope, operation: Open) -> Kimi {
    Kimi::start(grant(s, operation), VERSION, || MockPipe::new(s.clone())).unwrap()
}

fn reply(n: i64, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":n,"result":result})
}

fn hello() -> Value {
    reply(
        1,
        json!({"agentInfo":{"name":"Kimi Code CLI","version":VERSION},
        "protocolVersion":1,"agentCapabilities":{"loadSession":true}}),
    )
}

fn receive(k: &mut Kimi, s: &Scope, frame: Value) -> Result<Signal, Error> {
    let d = k.receive(s, &serde_json::to_vec(&frame).unwrap())?;
    assert_eq!(&d.scope, s);
    if !matches!(
        d.signal,
        Signal::Acp(Event::Initialized { .. } | Event::RemoteError)
    ) {
        assert_eq!(d.session.as_deref(), Some(SESSION));
    }
    Ok(d.signal)
}

fn update(body: Value) -> Value {
    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":SESSION,"update":body}})
}

fn options(model: &str) -> Value {
    json!([{"id":"model","category":"model","type":"select","currentValue":model,"options":[{"value":model},{"value":"other"}]},
           {"id":"mode","category":"mode","type":"select","currentValue":"auto"}])
}

fn ready(s: &Scope) -> Kimi {
    let mut k = start(s, Open::New);
    assert_eq!(
        receive(&mut k, s, hello()),
        Ok(Signal::Acp(Event::Initialized { load_session: true }))
    );
    k.open().unwrap();
    receive(
        &mut k,
        s,
        reply(
            2,
            json!({"sessionId":SESSION,"configOptions":options("initial")}),
        ),
    )
    .unwrap();
    k
}

fn tool() -> Value {
    update(
        json!({"sessionUpdate":"tool_call","kind":"execute","title":"Bash","status":"pending","toolCallId":"tool-1"}),
    )
}

fn approval(n: i64) -> Value {
    json!({"jsonrpc":"2.0","method":"session/request_permission","id":n,
        "params":{"sessionId":SESSION,"toolCall":{"title":"Bash","toolCallId":"tool-1","kind":"execute","status":"pending",
        "content":[{"type":"content","content":{"type":"text","text":"Requesting approval to list fixture files"}}]},
        "options":[{"optionId":"affirm","name":"Allow once","kind":"allow_once"},
                   {"optionId":"deny","name":"Reject once","kind":"reject_once"}]}})
}

fn ticket(k: &mut Kimi, s: &Scope) -> Box<Permission> {
    receive(k, s, tool()).unwrap();
    match receive(k, s, approval(7)).unwrap() {
        Signal::Acp(Event::Permission(ticket)) => ticket,
        _ => panic!("expected a denial ticket"),
    }
}

#[test]
fn observed_end_does_not_close_the_session_or_claim_background_events() {
    let s = scope();
    let mut k = ready(&s);
    k.watch_prompt(&s, SESSION, json!(3)).unwrap();
    let t = ticket(&mut k, &s);
    assert_eq!(
        receive(&mut k, &s, reply(3, json!({"stopReason":"end_turn"}))),
        Ok(Signal::Prompt {
            request: json!(3),
            stop: Stop::Ended
        })
    );
    assert!(k.reject(&t).is_err());
    let message = update(
        json!({"sessionUpdate":"agent_message_chunk","messageId":"late","content":{"type":"text","text":"background"}}),
    );
    assert_eq!(
        receive(&mut k, &s, message),
        Ok(Signal::Session(Update::AgentMessage {
            message_id: Some("late".into())
        }))
    );
    assert_eq!(
        receive(&mut k, &s, tool()),
        Ok(Signal::Session(Update::Tool {
            call: "tool-1".into(),
            status: ToolStatus::Pending
        }))
    );
    assert_eq!(k.sent().len(), 2);
}

mod interactions;

#[test]
fn no_transport_for_denied_unversioned_or_wrong_client() {
    for mode in [Admission::Denied, Admission::ManualReport] {
        assert!(matches!(
            Kimi::start(mode, VERSION, || panic!("must not inject")),
            Err(Error::Unauthorized)
        ));
    }
    let mut s = scope();
    assert!(matches!(
        Kimi::start(grant(&s, Open::New), " ", || panic!()),
        Err(Error::Malformed)
    ));
    s.client = "opencode".into();
    assert!(matches!(
        Kimi::start(grant(&s, Open::New), VERSION, || panic!()),
        Err(Error::Origin)
    ));
    let mut s = scope();
    s.profile.clear();
    assert!(matches!(
        Kimi::start(grant(&s, Open::New), VERSION, || panic!()),
        Err(Error::Origin)
    ));
}

#[test]
fn exact_agent_version_and_load_capability_are_required() {
    let s = scope();
    for agent in [
        json!({"name":"Other","version":VERSION}),
        json!({"name":"Kimi Code CLI","version":"other"}),
        Value::Null,
    ] {
        let mut k = start(&s, Open::New);
        let mut bad = hello();
        bad["result"]["agentInfo"] = agent;
        assert_eq!(receive(&mut k, &s, bad), Err(Error::Mismatch));
        assert!(k.open().is_err());
        assert_eq!(k.sent().len(), 1);
    }
    let mut k = start(
        &s,
        Open::Load {
            session: SESSION.into(),
        },
    );
    let mut absent = hello();
    absent["result"]["agentCapabilities"] = json!({"sessionCapabilities":{"resume":{}}});
    assert_eq!(
        receive(&mut k, &s, absent),
        Ok(Signal::Acp(Event::Initialized {
            load_session: false
        }))
    );
    assert_eq!(k.open(), Err(Error::Unsupported));
    assert_eq!(k.sent().len(), 1);
    let mut k = start(&s, Open::New);
    let mut wrong = hello();
    wrong["result"]["protocolVersion"] = json!(2);
    assert_eq!(receive(&mut k, &s, wrong), Err(Error::Unsupported));
    assert!(k.open().is_err());
}

#[test]
fn loading_history_cannot_issue_permissions_or_change_live_models() {
    let s = scope();
    let mut k = start(
        &s,
        Open::Load {
            session: SESSION.into(),
        },
    );
    receive(&mut k, &s, hello()).unwrap();
    k.open().unwrap();
    assert_eq!(k.sent()[1]["method"], "session/load");
    for frame in [
        tool(),
        update(json!({"sessionUpdate":"config_option_update","configOptions":options("old")})),
    ] {
        assert!(matches!(
            receive(&mut k, &s, frame),
            Ok(Signal::Acp(Event::Replay { .. }))
        ));
    }
    assert!(k.models().is_none());
    assert!(receive(&mut k, &s, approval(6)).is_err());
    receive(
        &mut k,
        &s,
        reply(2, json!({"configOptions":options("loaded")})),
    )
    .unwrap();
    assert_eq!(k.models().unwrap().selected, "loaded");
    assert!(receive(&mut k, &s, approval(7)).is_err());
    receive(&mut k, &s, tool()).unwrap();
    assert!(receive(&mut k, &s, approval(6)).is_err());
    assert_eq!(k.sent().len(), 2);
}

#[test]
fn models_remain_local_to_the_originating_profile_and_session() {
    let s = scope();
    let mut b = s.clone();
    b.profile = "isolated-home-b".into();
    let (mut a, mut other) = (ready(&s), ready(&b));
    let frame =
        update(json!({"sessionUpdate":"config_option_update","configOptions":options("local")}));
    assert_eq!(
        receive(&mut a, &s, frame.clone()),
        Ok(Signal::Session(Update::Config))
    );
    assert_eq!(a.models().unwrap().selected, "local");
    let mut wrong = frame.clone();
    wrong["params"]["sessionId"] = json!("foreign");
    assert_eq!(receive(&mut other, &b, wrong), Err(Error::Mismatch));
    for field in 0..7 {
        let mut foreign = s.clone();
        match field {
            0 => foreign.client = "opencode".into(),
            1 => foreign.profile = b.profile.clone(),
            2 => foreign.account = "other".into(),
            3 => foreign.instance = "other".into(),
            4 => foreign.connection += 1,
            5 => foreign.generation += 1,
            _ => foreign.chat = "another".into(),
        }
        assert_eq!(receive(&mut a, &foreign, frame.clone()), Err(Error::Origin));
        assert_eq!(receive(&mut a, &foreign, approval(7)), Err(Error::Origin));
    }
    assert_eq!(other.models().unwrap().selected, "initial");
    let mut ambiguous = options("new");
    ambiguous
        .as_array_mut()
        .unwrap()
        .push(options("duplicate")[0].clone());
    for opts in [ambiguous, json!([]), Value::Null] {
        receive(
            &mut a,
            &s,
            update(json!({"sessionUpdate":"config_option_update","configOptions":opts})),
        )
        .unwrap();
        assert!(a.models().is_none());
    }
    assert_eq!(a.sent().len(), 2);
    assert_eq!(other.models().unwrap().selected, "initial");
    let t = ticket(&mut a, &s);
    a.reject(&t).unwrap();
}

#[test]
fn same_chat_thread_and_request_with_opencode_stay_independent() {
    let s = scope();
    let mut other = s.clone();
    other.client = "opencode".into();
    let mut k = ready(&s);
    let mut peer =
        Protocol::start(grant(&other, Open::New), || MockPipe::new(other.clone())).unwrap();
    let bytes = |v: &Value| serde_json::to_vec(v).unwrap();
    peer.receive(
        &other,
        &bytes(&reply(
            1,
            json!({"protocolVersion":1,"agentInfo":{"name":"OpenCode","version":"fixture"}}),
        )),
    )
    .unwrap();
    peer.open().unwrap();
    peer.receive(
        &other,
        &bytes(&reply(
            2,
            json!({"sessionId":SESSION,"configOptions":options("peer")}),
        )),
    )
    .unwrap();
    let shared = approval(7);
    let Event::Permission(peer_ticket) = peer.receive(&other, &bytes(&shared)).unwrap().event
    else {
        panic!()
    };
    let ours = ticket(&mut k, &s);
    assert!(k.reject(&peer_ticket).is_err());
    assert!(peer.reject(&ours).is_err());
    assert_eq!(receive(&mut k, &other, shared), Err(Error::Origin));
    assert_eq!((k.sent().len(), peer.sent().len()), (2, 2));
    peer.reject(&peer_ticket).unwrap();
    assert_eq!(k.sent().len(), 2);
    k.reject(&ours).unwrap();
    assert_eq!((k.sent().len(), peer.sent().len()), (3, 3));
    assert_eq!(peer.models().unwrap().selected, "peer");
    assert_eq!(k.models().unwrap().selected, "initial");
}

mod conflicts;
mod replay;
