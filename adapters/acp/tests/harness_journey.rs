//! H2/H3. Labels and wire ids deliberately collide between dialects.
use mock_acp::{
    kimi_code::{Kimi, Signal, CLIENT},
    opencode::{
        timing::{Timing, Unresolved},
        Client,
    },
    transport::Stream,
    Admission, Error, Event, MockPipe, Open, Scope,
};
use serde_json::{json, Value};
use std::time::Duration;

const VERSION: &str = "0.0.0-fixture";
const ROOT: &str = "/h8";
fn scope(client: &str) -> Scope {
    Scope {
        client: client.into(),
        account: "local".into(),
        profile: "p".into(),
        instance: "shared".into(),
        generation: 1,
        connection: 1,
        chat: "same".into(),
    }
}
fn grant(s: &Scope) -> Admission {
    Admission::Granted {
        scope: s.clone(),
        cwd: ROOT.into(),
        operation: Open::New,
    }
}
fn hello(name: &str, version: &str, protocol: i64) -> Vec<u8> {
    serde_json::to_vec(&json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":protocol,"agentInfo":{"name":name,"version":version},"agentCapabilities":{"loadSession":true}}})).unwrap()
}
fn setup_only(sent: &[Value]) {
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["method"], "initialize");
    assert_eq!(sent[0]["id"], 1);
}

#[test]
fn h2_normal() {
    let s = scope("opencode");
    let mut c = Client::start(grant(&s), ROOT, || MockPipe::new(s.clone())).unwrap();
    let frame = hello("OpenCode", "1.19.6", 1);
    assert_eq!(
        c.receive(&scope(CLIENT), &frame).unwrap_err(),
        Error::Origin
    );
    let notice = c.receive(&s, &frame).unwrap();
    assert_eq!(notice.scope, s);
    assert_eq!(notice.event, Event::Initialized { load_session: true });
    assert!(c.models(&s, ROOT).is_none());
    setup_only(c.sent());
}
#[test]
fn h2_reject() {
    let s = scope("opencode");
    assert!(Client::start(grant(&s), "/other", || panic!("wrong directory")).is_err());
    let (mut stream, init) = Stream::start(grant(&s), || MockPipe::new(s.clone())).unwrap();
    assert!(!init.into_bytes(&s).unwrap().is_empty());
    stream
        .feed(&s, br#"{"jsonrpc":"2.0","id":1"#, |_| panic!("partial"))
        .unwrap();
    assert_eq!(stream.eof(&s), Error::Truncated);
    assert!(stream.open().is_err());
    setup_only(stream.sent());
    for reason in ["exit", "timeout", "protocol", "format"] {
        let mut c = Client::start(grant(&s), ROOT, || MockPipe::new(s.clone())).unwrap();
        match reason {
            "protocol" => assert_eq!(
                c.receive(&s, &hello("OpenCode", "1.19.6", 2)).unwrap_err(),
                Error::Unsupported
            ),
            "format" => assert!(c.receive(&s, b"invalid").is_err()),
            "timeout" => {
                let mut timing = Timing::new(&c, Duration::ZERO, Duration::from_secs(1)).unwrap();
                let pending = timing.snapshot(Duration::from_secs(2)).unwrap();
                assert_eq!(pending.unresolved(), Some(Unresolved::AwaitingHandshake));
                c.disconnect();
            }
            _ => {
                c.disconnect();
            }
        }
        assert!(c.open().is_err());
        assert!(c.models(&s, ROOT).is_none());
        setup_only(c.sent());
    }
}

#[test]
fn h3_normal() {
    let s = scope(CLIENT);
    let mut k = Kimi::start(grant(&s), VERSION, || MockPipe::new(s.clone())).unwrap();
    let frame = hello("Kimi Code CLI", VERSION, 1);
    assert!(matches!(
        k.receive(&scope("opencode"), &frame),
        Err(Error::Origin)
    ));
    let result = k.receive(&s, &frame).unwrap();
    assert_eq!(result.scope, s);
    assert_eq!(
        result.signal,
        Signal::Acp(Event::Initialized { load_session: true })
    );
    assert!(k.models().is_none());
    setup_only(k.sent());
}

#[test]
fn h3_reject() {
    let s = scope(CLIENT);
    assert!(Kimi::start(grant(&s), "", || panic!("no version")).is_err());
    assert!(Kimi::start(Admission::Denied, VERSION, || panic!("no grant")).is_err());
    for (name, v, protocol) in [
        ("Kimi", VERSION, 1),
        ("Kimi Code CLI", "", 1),
        ("Kimi Code CLI", "other", 1),
        ("Kimi Code CLI", VERSION, 2),
    ] {
        let mut k = Kimi::start(grant(&s), VERSION, || MockPipe::new(s.clone())).unwrap();
        assert!(k.receive(&s, &hello(name, v, protocol)).is_err());
        assert!(k.open().is_err());
        assert!(k.models().is_none());
        setup_only(k.sent());
    }
}
