//! Synthetic CLI observations and isolated in-memory ACP traffic only.
use mock_acp::{
    kimi_code::{Bridge, Candidate, CommandStatus, Kimi, Launch, LaunchError, Probe, CLIENT},
    Admission, Error, Event, MockPipe, Open, Scope,
};
use serde_json::{json, Value};

const PIN: &str = "0.0.0-fixture.2";

fn scope() -> Scope {
    Scope {
        client: CLIENT.into(),
        account: "fixture".into(),
        profile: "isolated".into(),
        instance: "one".into(),
        generation: 1,
        connection: 1,
        chat: "chat".into(),
    }
}

fn grant(s: &Scope) -> Admission {
    Admission::Granted {
        scope: s.clone(),
        cwd: "/fixture".into(),
        operation: Open::Load {
            session: "same".into(),
        },
    }
}

fn hello() -> Value {
    json!({"jsonrpc":"2.0","id":1,"result":{
        "protocolVersion":1,"agentInfo":{"name":"Kimi Code CLI","version":PIN},
        "agentCapabilities":{"loadSession":true},
        "authMethods":[{"id":"local","name":"Local"}]
    }})
}

#[test]
fn legacy_initialize_event_cannot_enable_load_with_unknown_extensions() {
    let s = scope();
    let mut frame = hello();
    frame["result"]["agentCapabilities"]["future"] = json!(true);
    let mut k = Kimi::start(grant(&s), PIN, || MockPipe::new(s.clone())).unwrap();
    k.receive(&s, &serde_json::to_vec(&frame).unwrap()).unwrap();
    assert!(k.negotiated().is_none());
    let result = k.open();
    assert_eq!(k.sent().len(), 1);
    assert_eq!(result, Err(Error::Unsupported));
}

fn cli(s: &Scope) -> Probe<'_> {
    Probe {
        origin: s,
        product: "Kimi Code CLI",
        version: Some(PIN),
        args: &["acp"],
        status: CommandStatus::Supported,
    }
}

fn line(frame: Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(&frame).unwrap();
    bytes.push(b'\n');
    bytes
}

fn start(s: &Scope, target: Admission, arg: &str) -> Bridge {
    let mut calls = [0, 0];
    let [probes, connections] = &mut calls;
    let args = [arg];
    let (bridge, initialize) = Bridge::start(
        target,
        PIN,
        || {
            *probes += 1;
            Some(Candidate::Cli(Probe {
                args: &args,
                ..cli(s)
            }))
        },
        |launch| {
            *connections += 1;
            assert_eq!(
                launch,
                if arg == "acp" {
                    Launch::Subcommand
                } else {
                    Launch::LegacyFlag
                }
            );
            MockPipe::new(s.clone())
        },
    )
    .unwrap();
    assert_eq!(calls, [1, 1]);
    assert_eq!(bridge.sent().len(), 1);
    assert_eq!(
        initialize,
        line(json!({"jsonrpc":"2.0","id":1,"method":"initialize",
        "params":{"protocolVersion":1,"clientCapabilities":{}}}))
    );
    bridge
}

fn quiet(b: &mut Bridge, s: &Scope, bytes: &[u8]) -> Result<(), LaunchError> {
    b.feed(
        s,
        bytes,
        |_| panic!("unexpected delivery"),
        |_| panic!("unexpected text"),
    )
}

fn ready(b: &mut Bridge, s: &Scope) {
    let bytes = line(hello());
    let (prefix, end) = bytes.split_at(bytes.len() - 1);
    quiet(b, s, prefix).unwrap();
    assert_eq!(b.open(&grant(s)), Err(Error::State));
    let mut events = Vec::new();
    b.feed(
        s,
        end,
        |d| {
            assert_eq!(d.scope, *s);
            assert_eq!(d.session, None);
            events.push(d.event);
        },
        |_| panic!("unexpected text"),
    )
    .unwrap();
    assert_eq!(events, [Event::Initialized { load_session: true }]);
    assert_eq!(b.sent().len(), 1);
}

fn message(text: &str) -> Vec<u8> {
    line(json!({"jsonrpc":"2.0","method":"session/update","params":{
        "sessionId":"same","update":{"sessionUpdate":"agent_message_chunk",
        "content":{"type":"text","text":text}}
    }}))
}

#[test]
fn wave_a5_normal() {
    let s = scope();
    let mut b = start(&s, grant(&s), "acp");
    ready(&mut b, &s);
    let output = b.open(&grant(&s)).unwrap();
    assert_eq!(
        output,
        line(json!({"jsonrpc":"2.0","id":2,"method":"session/load",
        "params":{"sessionId":"same","cwd":"/fixture","mcpServers":[]}}))
    );
    assert_eq!(b.open(&grant(&s)), Err(Error::State));
    let opened = line(json!({"jsonrpc":"2.0","id":2,"result":{}}));
    let bytes = [message("replay"), opened, message("live")].concat();
    let mut events = Vec::new();
    let mut text = Vec::new();
    b.feed(
        &s,
        &bytes,
        |d| {
            assert_eq!(d.scope, s);
            assert_eq!(d.session.as_deref(), Some("same"));
            events.push(d.event);
        },
        |t| {
            assert_eq!(t.scope, &s);
            assert_eq!(t.session, "same");
            text.push(t.text.to_owned());
        },
    )
    .unwrap();
    let kind = "agent_message_chunk".to_string();
    assert_eq!(
        events,
        [
            Event::Replay { kind: kind.clone() },
            Event::Opened,
            Event::Live { kind }
        ]
    );
    assert_eq!(text, ["live"]);
    assert_eq!(b.eof(&s), Error::Unknown);
    assert_eq!(b.open(&grant(&s)), Err(Error::Unknown));
    assert_eq!(b.sent().len(), 2);
}

#[test]
fn wave_a5_reject() {
    let s = scope();
    for (candidate, reason) in [
        (None, LaunchError::Missing),
        (Some(Candidate::Desktop), LaunchError::DesktopOnly),
        (
            Some(Candidate::Cli(Probe {
                product: "Kimi",
                ..cli(&s)
            })),
            LaunchError::Incompatible,
        ),
        (
            Some(Candidate::Cli(Probe {
                args: &["acp", "--extra"],
                ..cli(&s)
            })),
            LaunchError::Incompatible,
        ),
        (
            Some(Candidate::Cli(Probe {
                status: CommandStatus::LoginRequired,
                ..cli(&s)
            })),
            LaunchError::LoginRequired,
        ),
    ] {
        let mut calls = 0;
        let result = Bridge::start(
            grant(&s),
            PIN,
            || {
                calls += 1;
                candidate
            },
            |_| panic!("unexpected connection"),
        );
        assert_eq!(calls, 1);
        assert_eq!(result.err(), Some(reason));
    }
    let mut extension = hello();
    extension["result"]["agentCapabilities"]["future"] = json!(true);
    let mut wrong = hello();
    wrong["result"]["agentInfo"]["version"] = json!("other");
    for (frame, reason) in [
        (extension, LaunchError::Protocol(Error::Unsupported)),
        (wrong, LaunchError::Protocol(Error::Mismatch)),
        (login(1), LaunchError::LoginRequired),
        (login(2), LaunchError::Protocol(Error::Mismatch)),
    ] {
        let mut b = start(&s, grant(&s), "acp");
        assert_eq!(quiet(&mut b, &s, &line(frame)), Err(reason));
        assert_eq!(b.open(&grant(&s)), Err(Error::Unknown));
        assert_eq!(b.sent().len(), 1);
    }
    let other = Scope {
        profile: "changed".into(),
        ..s.clone()
    };
    let mut b = start(&s, grant(&s), "acp");
    assert_eq!(
        quiet(&mut b, &other, &line(hello())),
        Err(LaunchError::Protocol(Error::Origin))
    );
    assert_eq!(b.open(&grant(&s)), Err(Error::State));
    ready(&mut b, &s);
    assert_eq!(b.open(&grant(&other)), Err(Error::Origin));
    assert_eq!(b.open(&grant(&s)), Err(Error::Unknown));
    assert_eq!(b.sent().len(), 1);
}

fn login(id: u32) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"fixture"}})
}

#[test]
fn recheck_the_entire_selected_route_and_operation_before_load() {
    let s = scope();
    for changed in [
        Scope {
            account: "other".into(),
            ..s.clone()
        },
        Scope {
            client: "opencode".into(),
            ..s.clone()
        },
        Scope {
            instance: "two".into(),
            ..s.clone()
        },
        Scope {
            chat: "other".into(),
            ..s.clone()
        },
        Scope {
            generation: 2,
            ..s.clone()
        },
        Scope {
            connection: 2,
            ..s.clone()
        },
    ] {
        let mut b = start(&s, grant(&s), "acp");
        ready(&mut b, &s);
        assert_eq!(b.open(&grant(&changed)), Err(Error::Origin));
        assert_eq!(b.open(&grant(&s)), Err(Error::Unknown));
        assert_eq!(b.sent().len(), 1);
    }
    let selected = |cwd: &str, operation| Admission::Granted {
        scope: s.clone(),
        cwd: cwd.into(),
        operation,
    };
    for (target, reason) in [
        (Admission::Denied, Error::Unauthorized),
        (Admission::ManualReport, Error::Unauthorized),
        (selected("/fixture", Open::New), Error::Mismatch),
        (
            selected(
                "/fixture",
                Open::Load {
                    session: "other".into(),
                },
            ),
            Error::Mismatch,
        ),
        (
            selected(
                "/changed",
                Open::Load {
                    session: "same".into(),
                },
            ),
            Error::Mismatch,
        ),
    ] {
        let mut b = start(&s, grant(&s), "acp");
        ready(&mut b, &s);
        assert_eq!(b.open(&target), Err(reason));
        assert_eq!(b.open(&grant(&s)), Err(Error::Unknown));
        assert_eq!(b.sent().len(), 1);
    }
}

#[test]
fn login_at_open_is_not_a_session_and_does_not_retry() {
    let s = scope();
    let new = || Admission::Granted {
        scope: s.clone(),
        cwd: "/fixture".into(),
        operation: Open::New,
    };
    let mut b = start(&s, new(), "--acp");
    let mut count = 0;
    b.feed(
        &s,
        &line(hello()),
        |d| {
            assert!(matches!(d.event, Event::Initialized { .. }));
            count += 1;
        },
        |_| panic!(),
    )
    .unwrap();
    assert_eq!(count, 1);
    assert_eq!(
        b.open(&new()).unwrap(),
        line(json!({"jsonrpc":"2.0","id":2,"method":"session/new",
        "params":{"cwd":"/fixture","mcpServers":[]}}))
    );
    assert_eq!(
        quiet(&mut b, &s, &line(login(2))),
        Err(LaunchError::LoginRequired)
    );
    assert_eq!(b.open(&new()), Err(Error::Unknown));
    assert_eq!(b.sent().len(), 2);
}

#[test]
fn untrusted_route_or_absent_load_capability_cannot_start_a_session() {
    let s = scope();
    for target in [Admission::Denied, Admission::ManualReport] {
        let result = Bridge::start(target, PIN, || panic!("probe"), |_| panic!("pipe"));
        assert_eq!(
            result.err(),
            Some(LaunchError::Protocol(Error::Unauthorized))
        );
    }
    let stale = Scope {
        connection: 2,
        ..s.clone()
    };
    let result = Bridge::start(
        grant(&s),
        PIN,
        || Some(Candidate::Cli(cli(&stale))),
        |_| panic!("pipe"),
    );
    assert_eq!(result.err(), Some(LaunchError::Protocol(Error::Origin)));
    let result = Bridge::start(
        grant(&s),
        PIN,
        || Some(Candidate::Cli(cli(&s))),
        |_| MockPipe::new(stale),
    );
    assert_eq!(result.err(), Some(LaunchError::Protocol(Error::Origin)));

    let mut b = start(&s, grant(&s), "acp");
    let mut frame = hello();
    frame["result"]["agentCapabilities"] = json!({});
    let mut events = vec![];
    b.feed(&s, &line(frame), |d| events.push(d.event), |_| panic!())
        .unwrap();
    assert_eq!(
        events,
        [Event::Initialized {
            load_session: false
        }]
    );
    assert_eq!(b.open(&grant(&s)), Err(Error::Unsupported));
    assert_eq!(b.sent().len(), 1);
}

#[test]
fn a_late_or_conflicting_open_response_never_delivers_a_session() {
    let s = scope();
    let mut b = start(&s, grant(&s), "acp");
    ready(&mut b, &s);
    b.open(&grant(&s)).unwrap();
    let stale = Scope {
        generation: 2,
        ..s.clone()
    };
    let opened = line(json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"same"}}));
    assert_eq!(
        quiet(&mut b, &stale, &opened),
        Err(LaunchError::Protocol(Error::Origin))
    );
    let conflict =
        line(json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"same","session_id":"other"}}));
    assert_eq!(
        quiet(
            &mut b,
            &s,
            &[conflict, opened.clone(), message("late")].concat()
        ),
        Err(LaunchError::Protocol(Error::Mismatch))
    );
    assert_eq!(
        quiet(&mut b, &s, &opened),
        Err(LaunchError::Protocol(Error::Unknown))
    );
    assert_eq!(b.open(&grant(&s)), Err(Error::Unknown));
    assert_eq!(b.sent().len(), 2);
}
