//! Use only negotiated in-memory connections. Opening one would load a
//! session and invalidate the zero-effect control.
use mock_acp::{
    kimi_code::{Kimi, Signal, CLIENT},
    opencode::Client,
    Admission, Error, Event, HistoryGrant, MockPipe, Open, Scope,
};
use serde_json::json;

const THREAD: &str = "same";
const CWD: &str = "/fixture";
const VERSION: &str = "0.0.0-fixture";

fn scope(client: &str) -> Scope {
    Scope {
        client: client.into(),
        account: "a".into(),
        profile: "p".into(),
        instance: "i".into(),
        generation: 2,
        connection: 3,
        chat: "chat".into(),
    }
}

fn admission(origin: &Scope) -> Admission {
    Admission::Granted {
        scope: origin.clone(),
        cwd: CWD.into(),
        operation: Open::Load {
            session: THREAD.into(),
        },
    }
}

fn grant(scope: &Scope) -> Option<HistoryGrant<'_>> {
    Some(HistoryGrant {
        scope,
        session: THREAD,
    })
}

fn hello(client: &str, load: bool) -> Vec<u8> {
    let name = if client == CLIENT {
        "Kimi Code CLI"
    } else {
        "OpenCode"
    };
    serde_json::to_vec(&json!({
        "jsonrpc":"2.0", "id":1, "result":{
            "protocolVersion":1, "agentInfo":{"name":name,"version":VERSION},
            "agentCapabilities":{
                "loadSession":load,
                "sessionCapabilities":{"resume":{}},
                "readHistory":true
            }
        }
    }))
    .unwrap()
}

fn only_initialize(frames: &[serde_json::Value]) {
    assert_eq!(
        frames,
        &[json!({
            "jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"protocolVersion":1,"clientCapabilities":{}}
        })]
    );
}

fn opencode(origin: &Scope, load: bool) -> Client {
    let mut client =
        Client::start(admission(origin), CWD, || MockPipe::new(origin.clone())).unwrap();
    let hello = hello(&origin.client, load);
    let notice = client.receive(origin, &hello).unwrap();
    assert_eq!(notice.event, Event::Initialized { load_session: load });
    client
}

fn kimi(origin: &Scope, load: bool) -> Kimi {
    let mut client =
        Kimi::start(admission(origin), VERSION, || MockPipe::new(origin.clone())).unwrap();
    let hello = hello(&origin.client, load);
    let observation = client.receive(origin, &hello).unwrap();
    assert_eq!(
        observation.signal,
        Signal::Acp(Event::Initialized { load_session: load })
    );
    client
}

#[test]
fn w3_s04_normal() {
    for name in ["opencode", "opencode2"] {
        let origin = scope(name);
        for load in [false, true] {
            let client = opencode(&origin, load);
            assert_eq!(
                client.check_history(&origin, THREAD, grant(&origin)),
                Err(Error::Unsupported)
            );
            assert!(client.models(&origin, CWD).is_none());
            only_initialize(client.sent());
        }
    }
}

#[test]
fn w3_s05_normal() {
    let origin = scope(CLIENT);
    for load in [false, true] {
        let client = kimi(&origin, load);
        assert_eq!(
            client.check_history(&origin, THREAD, grant(&origin)),
            Err(Error::Unsupported)
        );
        assert_eq!(client.compatibility(), None);
        only_initialize(client.sent());
    }
}

fn other_scopes(origin: &Scope) -> [Scope; 7] {
    [
        Scope {
            account: "b".into(),
            ..origin.clone()
        },
        Scope {
            profile: "another".into(),
            ..origin.clone()
        },
        Scope {
            client: "other".into(),
            ..origin.clone()
        },
        Scope {
            instance: "new".into(),
            ..origin.clone()
        },
        Scope {
            chat: "other".into(),
            ..origin.clone()
        },
        Scope {
            generation: 3,
            ..origin.clone()
        },
        Scope {
            connection: 4,
            ..origin.clone()
        },
    ]
}

// Even if the transport presents the next request id or a load replay,
// neither dialect may accept it as a read-only page before an explicit open.
const UNSOLICITED: [&[u8]; 3] = [
    br#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"same","data":[{"id":"x"}]}}"#,
    br#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"other","data":[{"id":"x"}]}}"#,
    br#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"same","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"private"}}}}"#,
];

#[test]
fn w3_s04_reject() {
    let origin = scope("opencode");
    let mut client = opencode(&origin, true);
    assert_eq!(
        client.check_history(&origin, THREAD, None),
        Err(Error::Unauthorized)
    );
    assert_eq!(
        client.check_history(&origin, "other", grant(&origin)),
        Err(Error::Unauthorized)
    );
    let wrong = HistoryGrant {
        scope: &origin,
        session: "other",
    };
    assert_eq!(
        client.check_history(&origin, "other", Some(wrong)),
        Err(Error::Mismatch)
    );
    for other in other_scopes(&origin) {
        assert_eq!(
            client.check_history(&other, THREAD, grant(&other)),
            Err(Error::Origin)
        );
        assert_eq!(
            client.check_history(&origin, THREAD, grant(&other)),
            Err(Error::Unauthorized)
        );
        assert_eq!(client.receive(&other, UNSOLICITED[0]), Err(Error::Origin));
    }
    for frame in UNSOLICITED {
        assert!(client.receive(&origin, frame).is_err());
    }
    assert_eq!(
        client.check_history(&origin, THREAD, grant(&origin)),
        Err(Error::Unsupported)
    );
    assert!(client.models(&origin, CWD).is_none());
    client.disconnect();
    assert_eq!(
        client.check_history(&origin, THREAD, grant(&origin)),
        Err(Error::Unknown)
    );
    only_initialize(client.sent());
}

#[test]
fn w3_s05_reject() {
    let origin = scope(CLIENT);
    let mut client = kimi(&origin, true);
    assert_eq!(
        client.check_history(&origin, THREAD, None),
        Err(Error::Unauthorized)
    );
    assert_eq!(
        client.check_history(&origin, "other", grant(&origin)),
        Err(Error::Unauthorized)
    );
    let wrong = HistoryGrant {
        scope: &origin,
        session: "other",
    };
    assert_eq!(
        client.check_history(&origin, "other", Some(wrong)),
        Err(Error::Mismatch)
    );
    for other in other_scopes(&origin) {
        assert_eq!(
            client.check_history(&other, THREAD, grant(&other)),
            Err(Error::Origin)
        );
        assert_eq!(
            client.check_history(&origin, THREAD, grant(&other)),
            Err(Error::Unauthorized)
        );
        assert_eq!(client.receive(&other, UNSOLICITED[0]), Err(Error::Origin));
    }
    for frame in UNSOLICITED {
        assert!(client
            .receive_with_text(&origin, frame, |_| panic!("unexpected text"))
            .is_err());
    }
    assert_eq!(
        client.check_history(&origin, THREAD, grant(&origin)),
        Err(Error::Unsupported)
    );
    assert_eq!(client.compatibility(), None);
    client.disconnect();
    assert_eq!(
        client.check_history(&origin, THREAD, grant(&origin)),
        Err(Error::Unknown)
    );
    only_initialize(client.sent());
}
