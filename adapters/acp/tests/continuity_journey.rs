//! ACP v1 replay is not a read-only history API. Neither client should
//! manufacture a page from an unsolicited update or a session load.
use mock_acp::{
    kimi_code::{Kimi, Signal, CLIENT},
    opencode::Client,
    Admission, Error, Event, MockPipe, Open, Scope,
};
use serde_json::{json, Value};

const DIR: &str = "/w8";
const VERSION: &str = "0.0.0-fixture";

fn scope(client: &str) -> Scope {
    Scope {
        client: client.into(),
        account: "owner".into(),
        profile: "local".into(),
        instance: "mock".into(),
        generation: 3,
        connection: 2,
        chat: "A".into(),
    }
}
fn admission(s: &Scope) -> Admission {
    Admission::Granted {
        scope: s.clone(),
        cwd: DIR.into(),
        operation: Open::Load {
            session: "thread".into(),
        },
    }
}
fn init(s: &Scope, load: bool) -> Vec<u8> {
    let name = if s.client == CLIENT {
        "Kimi Code CLI"
    } else {
        "OpenCode"
    };
    serde_json::to_vec(&json!({"jsonrpc":"2.0","id":1,"result":{
        "protocolVersion":1,"agentInfo":{"name":name,"version":VERSION},
        "agentCapabilities":{"loadSession":load}
    }}))
    .unwrap()
}
fn unsolicited() -> Vec<u8> {
    serde_json::to_vec(&json!({"jsonrpc":"2.0","method":"session/update","params":{
        "sessionId":"thread","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"private"}}
    }})).unwrap()
}
fn only_negotiation(frames: &[Value]) {
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["method"], "initialize");
}
fn opencode(s: &Scope) -> Client {
    Client::start(admission(s), DIR, || MockPipe::new(s.clone())).unwrap()
}
fn kimi(s: &Scope) -> Kimi {
    Kimi::start(admission(s), VERSION, || MockPipe::new(s.clone())).unwrap()
}
fn other(s: &Scope) -> Scope {
    Scope {
        account: "different".into(),
        ..s.clone()
    }
}

#[test]
fn w8_s04_normal() {
    let s = scope("opencode");
    let mut client = opencode(&s);
    assert_eq!(
        client.receive(&s, &init(&s, false)).unwrap().event,
        Event::Initialized {
            load_session: false
        }
    );
    assert_eq!(client.open(), Err(Error::Unsupported));
    assert!(client.models(&s, DIR).is_none());
    only_negotiation(client.sent());
}

#[test]
fn w8_s04_reject() {
    let s = scope("opencode");
    assert!(matches!(
        Client::start(Admission::Denied, DIR, || panic!("injected")),
        Err(Error::Unauthorized)
    ));
    let mut client = opencode(&s);
    assert_eq!(
        client.receive(&other(&s), &init(&s, true)),
        Err(Error::Origin)
    );
    assert_eq!(
        client.receive(&s, &init(&s, true)).unwrap().event,
        Event::Initialized { load_session: true }
    );
    assert_eq!(
        client.receive(&other(&s), &unsolicited()),
        Err(Error::Origin)
    );
    assert!(client.receive(&s, &unsolicited()).is_err());
    only_negotiation(client.sent());
}

#[test]
fn w8_s05_normal() {
    let s = scope(CLIENT);
    let mut client = kimi(&s);
    assert_eq!(
        client.receive(&s, &init(&s, false)).unwrap().signal,
        Signal::Acp(Event::Initialized {
            load_session: false
        })
    );
    assert_eq!(client.open(), Err(Error::Unsupported));
    assert!(client.models().is_none());
    only_negotiation(client.sent());
}

#[test]
fn w8_s05_reject() {
    let s = scope(CLIENT);
    assert!(matches!(
        Kimi::start(Admission::Denied, VERSION, || panic!("injected")),
        Err(Error::Unauthorized)
    ));
    let mut client = kimi(&s);
    assert_eq!(
        client.receive(&other(&s), &init(&s, true)),
        Err(Error::Origin)
    );
    assert_eq!(
        client.receive(&s, &init(&s, true)).unwrap().signal,
        Signal::Acp(Event::Initialized { load_session: true })
    );
    assert_eq!(
        client.receive(&other(&s), &unsolicited()),
        Err(Error::Origin)
    );
    assert!(client.receive(&s, &unsolicited()).is_err());
    only_negotiation(client.sent());
}
