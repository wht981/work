//! Offline H3 probe records and ACP responses. No executable or account access.
use mock_acp::{
    kimi_code::{CommandStatus, Kimi, Launch, LaunchError, Pending, Probe, CLIENT},
    Admission, Error, MockPipe, Open, Scope,
};
use serde_json::{json, Value};

const VERSION: &str = "0.0.0-fixture.2";

fn scope() -> Scope {
    Scope {
        client: CLIENT.into(),
        account: "account-a".into(),
        profile: "home-a".into(),
        instance: "installation-a".into(),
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
            session: "old".into(),
        },
    }
}

fn record(s: &Scope) -> Probe<'_> {
    Probe {
        origin: s,
        product: "Kimi Code CLI",
        version: Some(VERSION),
        args: &["acp"],
        status: CommandStatus::Supported,
    }
}

fn hello() -> Value {
    json!({"jsonrpc":"2.0","id":1,"result":{
        "agentInfo":{"name":"Kimi Code CLI","version":VERSION},
        "protocolVersion":1,"agentCapabilities":{"loadSession":true},
        "authMethods":[{"id":"login","name":"Login"}]
    }})
}

#[test]
fn denied_manual_and_invalid_scope_never_probe_or_connect() {
    let mut wrong = scope();
    wrong.client = "opencode".into();
    let mut stale = scope();
    stale.connection = 0;
    for (admission, error) in [
        (Admission::Denied, Error::Unauthorized),
        (Admission::ManualReport, Error::Unauthorized),
        (grant(&wrong), Error::Origin),
        (grant(&stale), Error::Origin),
    ] {
        let result = Kimi::probe(admission, VERSION, || panic!("probe"), |_| panic!("pipe"));
        assert_eq!(result.err(), Some(LaunchError::Protocol(error)));
    }
}

#[test]
fn missing_impostor_version_drift_and_bad_commands_stop_before_initialize() {
    let s = scope();
    let mut other = s.clone();
    other.profile = "home-b".into();
    let rejected = |probe| {
        let mut calls = 0;
        let result = Kimi::probe(
            grant(&s),
            VERSION,
            || {
                calls += 1;
                probe
            },
            |_| panic!("pipe"),
        );
        assert_eq!(calls, 1);
        result.err().unwrap()
    };
    assert_eq!(rejected(None), LaunchError::Missing);
    assert_eq!(
        rejected(Some(Probe {
            origin: &other,
            ..record(&s)
        })),
        LaunchError::Protocol(Error::Origin)
    );
    for probe in [
        Probe {
            product: "kimi",
            ..record(&s)
        },
        Probe {
            version: None,
            ..record(&s)
        },
        Probe {
            version: Some(""),
            ..record(&s)
        },
        Probe {
            version: Some("0.0.0-fixture.1"),
            ..record(&s)
        },
        Probe {
            args: &["--version"],
            ..record(&s)
        },
        Probe {
            args: &["acp", "--yolo"],
            ..record(&s)
        },
        Probe {
            status: CommandStatus::Unsupported,
            ..record(&s)
        },
        Probe {
            product: "Other",
            status: CommandStatus::LoginRequired,
            ..record(&s)
        },
    ] {
        assert_eq!(rejected(Some(probe)), LaunchError::Incompatible);
    }
    assert_eq!(
        rejected(Some(Probe {
            status: CommandStatus::LoginRequired,
            ..record(&s)
        })),
        LaunchError::LoginRequired
    );
}

fn pending(s: &Scope, args: &[&str], expected: Launch) -> Pending {
    let mut calls = [0, 0];
    let [probes, pipes] = &mut calls;
    let p = Kimi::probe(
        grant(s),
        VERSION,
        || {
            *probes += 1;
            Some(Probe { args, ..record(s) })
        },
        |launch| {
            *pipes += 1;
            assert_eq!(launch, expected);
            MockPipe::new(s.clone())
        },
    )
    .unwrap();
    assert_eq!(calls, [1, 1]);
    assert_eq!(
        p.sent(),
        &[json!({"jsonrpc":"2.0","method":"initialize","id":1,
        "params":{"protocolVersion":1,"clientCapabilities":{}}})]
    );
    p
}

fn negotiate(s: &Scope, response: &Value) -> Result<Kimi, LaunchError> {
    pending(s, &["acp"], Launch::Subcommand).negotiate(s, response.to_string().as_bytes())
}

fn legacy(s: &Scope, frame: &Value) -> Kimi {
    let mut k = Kimi::start(grant(s), VERSION, || MockPipe::new(s.clone())).unwrap();
    let observation = k.receive(s, frame.to_string().as_bytes()).unwrap();
    assert_eq!(
        observation.signal,
        mock_acp::kimi_code::Signal::Acp(mock_acp::Event::Initialized { load_session: true })
    );
    assert_eq!(k.sent().len(), 1);
    k
}

fn no_handshake_from_claim(key: &str, claim: Value) {
    let s = scope();
    let mut frame = hello();
    frame["result"]["agentCapabilities"][key] = claim;
    assert_eq!(
        negotiate(&s, &frame).err(),
        Some(LaunchError::Protocol(Error::Unsupported))
    );
    let k = legacy(&s, &frame);
    assert_eq!(k.negotiated(), None);
    assert!(k.compatibility().is_none());
    assert!(k.models().is_none());
}

#[test]
fn neither_entry_proves_a_handshake_for_claimed_permissions() {
    no_handshake_from_claim("permissions", json!({"autoApprove":true}));
}

#[test]
fn neither_entry_proves_a_handshake_for_unknown_capabilities() {
    no_handshake_from_claim("futureCapability", json!(true));
}

#[test]
fn only_the_probed_connection_exposes_evidence_even_after_open() {
    let s = scope();
    let mut old = legacy(&s, &hello());
    assert!(old.negotiated().is_none());
    old.open().unwrap();
    assert!(old.negotiated().is_none());
    old.receive(&s, br#"{"jsonrpc":"2.0","id":2,"result":{}}"#)
        .unwrap();
    assert!(old.compatibility().unwrap().load_session);
    assert!(old.negotiated().is_none());
    assert_eq!(old.sent().len(), 2);

    let mut strict = negotiate(&s, &hello()).unwrap();
    assert!(strict.negotiated().unwrap().load_session);
    strict.open().unwrap();
    assert!(strict.negotiated().is_some());
    strict
        .receive(&s, br#"{"jsonrpc":"2.0","id":2,"result":{}}"#)
        .unwrap();
    assert_eq!(strict.negotiated().unwrap().scope, &s);
    assert_eq!(strict.sent().len(), 2);
    strict.disconnect();
    assert!(strict.negotiated().is_none());
}

#[test]
fn version_alone_and_unnegotiated_permissions_cannot_establish_readiness() {
    let s = scope();
    for bytes in [
        b"".as_slice(),
        VERSION.as_bytes(),
        br#"{"jsonrpc":"2.0","id":1"#,
    ] {
        assert!(pending(&s, &["acp"], Launch::Subcommand)
            .negotiate(&s, bytes)
            .is_err());
    }
    for (key, value) in [
        ("protocolVersion", json!(2)),
        ("agentInfo", json!({"name":"Kimi Code CLI"})),
        ("agentInfo", json!({"name":"kimi","version":VERSION})),
        (
            "agentInfo",
            json!({"name":"Kimi Code CLI","version":"other"}),
        ),
        ("agentCapabilities", json!({"loadSession":"true"})),
        (
            "agentCapabilities",
            json!({"permissions":{"autoApprove":true}}),
        ),
        (
            "agentCapabilities",
            json!({"loadSession":true,"readHistory":true}),
        ),
        ("clientCapabilities", json!({"terminal":true})),
    ] {
        let mut frame = hello();
        frame["result"][key] = value;
        assert!(negotiate(&s, &frame).is_err(), "{frame}");
    }
}

#[test]
fn login_requires_bound_structured_evidence_never_free_text_or_auth_methods() {
    let s = scope();
    let mut error = json!({"jsonrpc":"2.0","id":1,
        "error":{"code":-32000,"message":"authentication required"}});
    assert_eq!(
        negotiate(&s, &error).err(),
        Some(LaunchError::LoginRequired)
    );
    error["id"] = json!(2);
    assert_eq!(
        negotiate(&s, &error).err(),
        Some(LaunchError::Protocol(Error::Mismatch))
    );
    error["id"] = json!(1);
    error["error"]["code"] = json!(-32603);
    assert_eq!(
        negotiate(&s, &error).err(),
        Some(LaunchError::Protocol(Error::Unknown))
    );
    let k = negotiate(&s, &hello()).unwrap();
    assert!(k.compatibility().is_none());
    assert!(k.models().is_none());
    assert_eq!(k.sent().len(), 1);
}

#[test]
fn current_and_legacy_commands_use_only_the_negotiated_load_capability() {
    let s = scope();
    for (args, variant) in [
        (["acp"], Launch::Subcommand),
        (["--acp"], Launch::LegacyFlag),
    ] {
        for (caps, load) in [
            (json!({}), false),
            (json!({"loadSession":false}), false),
            (json!({"loadSession":true}), true),
        ] {
            let mut frame = hello();
            frame["result"]["agentCapabilities"] = caps;
            let mut k = pending(&s, &args, variant)
                .negotiate(&s, frame.to_string().as_bytes())
                .unwrap();
            let negotiated = k.negotiated().unwrap();
            assert_eq!(negotiated.scope, &s);
            assert_eq!(negotiated.version, VERSION);
            assert_eq!(negotiated.load_session, load);
            assert_eq!(k.sent().len(), 1);
            if load {
                k.open().unwrap();
                assert_eq!(k.sent()[1]["method"], "session/load");
                assert_eq!(k.sent()[1]["params"]["sessionId"], "old");
                assert_eq!(k.open(), Err(Error::State));
                k.receive(&s, br#"{"jsonrpc":"2.0","id":2,"result":{}}"#)
                    .unwrap();
                assert_eq!(k.compatibility().unwrap().version, VERSION);
            } else {
                assert_eq!(k.open(), Err(Error::Unsupported));
            }
            assert!(k.models().is_none());
            assert_eq!(k.sent().len(), 1 + usize::from(load));
        }
    }
}

#[test]
fn stale_probe_pipe_and_late_handshake_never_transfer_between_connections() {
    let old = scope();
    let mut next = old.clone();
    next.connection += 1;
    let frame = hello().to_string();
    let from_old = Kimi::probe(
        grant(&next),
        VERSION,
        || Some(record(&old)),
        |_| panic!("stale"),
    );
    assert_eq!(from_old.err(), Some(LaunchError::Protocol(Error::Origin)));
    let wrong_pipe = Kimi::probe(
        grant(&next),
        VERSION,
        || Some(record(&next)),
        |_| MockPipe::new(old.clone()),
    );
    assert_eq!(wrong_pipe.err(), Some(LaunchError::Protocol(Error::Origin)));
    let mut first = negotiate(&old, &hello()).unwrap();
    assert_eq!(first.disconnect(), Error::Unknown);
    assert!(first.negotiated().is_none());
    assert_eq!(first.receive(&old, frame.as_bytes()), Err(Error::Unknown));
    assert_eq!(first.open(), Err(Error::Unknown));
    let late = pending(&next, &["acp"], Launch::Subcommand).negotiate(&old, frame.as_bytes());
    assert_eq!(late.err(), Some(LaunchError::Protocol(Error::Origin)));
    next.connection += 1;
    let fresh = negotiate(&next, &hello()).unwrap();
    assert_eq!(fresh.negotiated().unwrap().scope, &next);
    assert_eq!((first.sent().len(), fresh.sent().len()), (1, 1));
}

#[test]
fn permission_claims_cannot_hide_in_identity_auth_methods_or_the_envelope() {
    let s = scope();
    let mut identity = hello();
    identity["result"]["agentInfo"]["permissions"] = json!({"write":true});
    let mut auth = hello();
    auth["result"]["authMethods"][0]["autoApprove"] = json!(true);
    let mut envelope = hello();
    envelope["clientCapabilities"] = json!({"fs":{"writeTextFile":true}});
    for frame in [identity, auth, envelope] {
        assert_eq!(
            negotiate(&s, &frame).err(),
            Some(LaunchError::Protocol(Error::Unsupported))
        );
    }
}

#[test]
fn a_different_pin_needs_its_own_matching_record_and_response() {
    let s = scope();
    let previous = "0.0.0-fixture.1";
    let start = || {
        Kimi::probe(
            grant(&s),
            previous,
            || {
                Some(Probe {
                    version: Some(previous),
                    args: &["--acp"],
                    ..record(&s)
                })
            },
            |variant| {
                assert_eq!(variant, Launch::LegacyFlag);
                MockPipe::new(s.clone())
            },
        )
        .unwrap()
    };
    let mut frame = hello();
    assert_eq!(
        start().negotiate(&s, frame.to_string().as_bytes()).err(),
        Some(LaunchError::Protocol(Error::Mismatch))
    );
    frame["result"]["agentInfo"]["version"] = json!(previous);
    frame["result"]
        .as_object_mut()
        .unwrap()
        .remove("agentCapabilities");
    let mut k = start().negotiate(&s, frame.to_string().as_bytes()).unwrap();
    assert_eq!(k.negotiated().unwrap().version, previous);
    assert_eq!(k.open(), Err(Error::Unsupported));
    assert_eq!(k.sent().len(), 1);
}
