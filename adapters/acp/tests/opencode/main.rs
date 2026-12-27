use mock_acp::opencode::{Client, Refusal, Retry};
use mock_acp::{Admission, Error, Event, MockPipe, Open, Protocol, Scope};
use serde_json::{json, Value};

fn scope(name: &str) -> Scope {
    Scope {
        client: name.into(),
        account: "alice".into(),
        profile: "work".into(),
        instance: "i".into(),
        generation: 1,
        connection: 1,
        chat: "shared".into(),
    }
}
const ROOT: &str = "ses_1";
const CWD: &str = "/demo";
fn grant(s: &Scope, operation: Open) -> Admission {
    Admission::Granted {
        scope: s.clone(),
        cwd: CWD.into(),
        operation,
    }
}
fn init() -> Value {
    json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}})
}
fn config(model: &str) -> Value {
    json!([{"id":"model","category":"model","type":"select","currentValue":model,"options":[{"value":model}]}])
}
fn opened() -> Value {
    json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":ROOT,"configOptions":config("mock/one")}})
}
fn child() -> Value {
    json!({"opencode/child-session":{"id":"ses_child","parentID":ROOT,"depth":1}})
}
fn update(u: Value) -> Value {
    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":ROOT,"update":u}})
}
fn raw(v: Value) -> Vec<u8> {
    serde_json::to_vec(&v).unwrap()
}
#[test]
fn child_must_not_overwrite_parent_models() {
    let s = scope("opencode");
    let mut client = Client::start(grant(&s, Open::New), CWD, || MockPipe::new(s.clone())).unwrap();
    client.receive(&s, &raw(init())).unwrap();
    client.open().unwrap();
    client.receive(&s, &raw(opened())).unwrap();
    let frame = update(
        json!({"sessionUpdate":"config_option_update","_meta":child(),"configOptions":config("mock/other")}),
    );
    assert_eq!(client.receive(&s, &raw(frame)), Err(Error::Unsupported));
    assert_eq!(client.models(&s, CWD).unwrap().selected, "mock/one");
}

mod routing;
mod signals;
mod timing;

fn new(s: &Scope, operation: Open) -> Client {
    Client::start(grant(s, operation), CWD, || MockPipe::new(s.clone())).unwrap()
}
fn opening(s: &Scope, operation: Open) -> Client {
    let mut c = new(s, operation);
    c.receive(s, &raw(init())).unwrap();
    c.open().unwrap();
    c
}
fn live(s: &Scope) -> Client {
    let mut c = opening(s, Open::New);
    c.receive(s, &raw(opened())).unwrap();
    c
}
fn load() -> Open {
    Open::Load {
        session: ROOT.into(),
    }
}

#[test]
fn denies_before_injection_including_a_different_configured_directory() {
    for (admission, dir, reason) in [
        (Admission::Denied, CWD, Error::Unauthorized),
        (Admission::ManualReport, CWD, Error::Unauthorized),
        (grant(&scope("kimi-code"), Open::New), CWD, Error::Origin),
        (
            grant(&scope("opencode"), load()),
            "/elsewhere",
            Error::Mismatch,
        ),
    ] {
        let result = Client::start(admission, dir, || panic!("transport requested"));
        assert_eq!(result.err(), Some(reason));
    }
}

#[test]
fn one_entry_for_alias_with_explicit_negotiation() {
    for client in ["opencode", "opencode2"] {
        let s = scope(client);
        let mut c = new(&s, load());
        let mut v = init();
        v["result"]["protocolVersion"] = json!(2);
        assert_eq!(c.receive(&s, &raw(v)), Err(Error::Unsupported));
        assert!(c.open().is_err());
        assert_eq!(c.sent().len(), 1);
        let mut c = new(&s, load());
        c.receive(
            &s,
            &raw(json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}})),
        )
        .unwrap();
        assert_eq!(c.open(), Err(Error::Unsupported));
        assert_eq!(c.sent().len(), 1);
        let ready = live(&s);
        assert_eq!(ready.sent()[1]["params"]["cwd"], CWD);
        assert_eq!(ready.sent()[1]["method"], "session/new");
    }
}

#[test]
fn models_belong_to_the_account_profile_and_directory() {
    let s = scope("opencode");
    let mut c = live(&s);
    let mut switched = s.clone();
    switched.account = "bob".into();
    let mut profile = s.clone();
    profile.profile = "private".into();
    let change = raw(update(
        json!({"sessionUpdate":"config_option_update","configOptions":config("mock/two")}),
    ));
    for other in [&switched, &profile] {
        assert!(c.models(other, CWD).is_none());
        assert_eq!(c.receive(other, &change), Err(Error::Origin));
    }
    assert!(c.models(&s, "/elsewhere").is_none());
    assert_eq!(c.models(&s, CWD).unwrap().selected, "mock/one");
    let mut next = live(&switched);
    next.receive(&switched, &change).unwrap();
    assert_eq!(next.models(&switched, CWD).unwrap().values, ["mock/two"]);
    assert_eq!(c.models(&s, CWD).unwrap().values, ["mock/one"]);
    c.receive(
        &s,
        &raw(update(
            json!({"sessionUpdate":"config_option_update","configOptions":[]}),
        )),
    )
    .unwrap();
    assert_eq!(c.models(&s, CWD), None);
    assert_eq!(next.models(&switched, CWD).unwrap().selected, "mock/two");
}

#[test]
fn same_session_and_permission_numbers_on_kimi_are_not_authority() {
    let s = scope("opencode");
    let mut c = live(&s);
    let other = scope("kimi-code");
    let mut k = Protocol::start(grant(&other, Open::New), || MockPipe::new(other.clone())).unwrap();
    k.receive(&other, &raw(init())).unwrap();
    k.open().unwrap();
    k.receive(&other, &raw(opened())).unwrap();
    let frame = raw(routing::permission());
    let Event::Permission(kt) = k.receive(&other, &frame).unwrap().event else {
        panic!()
    };
    assert_eq!(c.receive(&other, &frame), Err(Error::Origin));
    let Event::Permission(ot) = c.receive(&s, &frame).unwrap().event else {
        panic!()
    };
    assert!(k.reject(&ot).is_err());
    assert!(c.reject(&s, ROOT, &kt).is_err());
    assert_eq!((k.sent().len(), c.sent().len()), (2, 2));
    c.reject(&s, ROOT, &ot).unwrap();
    assert_eq!((k.sent().len(), c.sent().len()), (2, 3));
    k.reject(&kt).unwrap();
}
