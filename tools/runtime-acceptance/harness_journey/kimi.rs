#[test]
fn h3_launch() {
    use mock_acp::kimi_code::{CommandStatus, Launch, LaunchError, Probe};
    let s = scope(CLIENT);
    let sample = || Probe {
        origin: &s,
        product: "Kimi Code CLI",
        version: Some(VERSION),
        args: &["acp"],
        status: CommandStatus::Supported,
    };
    for (probe, reason) in [
        (None, LaunchError::Missing),
        (
            Some(Probe {
                product: "other",
                ..sample()
            }),
            LaunchError::Incompatible,
        ),
        (
            Some(Probe {
                version: None,
                ..sample()
            }),
            LaunchError::Incompatible,
        ),
        (
            Some(Probe {
                status: CommandStatus::LoginRequired,
                ..sample()
            }),
            LaunchError::LoginRequired,
        ),
        (
            Some(Probe {
                status: CommandStatus::Unsupported,
                ..sample()
            }),
            LaunchError::Incompatible,
        ),
    ] {
        assert_eq!(
            Kimi::probe(
                grant(&s),
                VERSION,
                || probe,
                |_| panic!("unexpected transport")
            )
            .err(),
            Some(reason)
        );
    }
    for (arg, variant) in [("acp", Launch::Subcommand), ("--acp", Launch::LegacyFlag)] {
        let args = [arg];
        let start = || {
            Kimi::probe(
                grant(&s),
                VERSION,
                || {
                    Some(Probe {
                        args: &args,
                        ..sample()
                    })
                },
                |v| {
                    assert_eq!(v, variant);
                    MockPipe::new(s.clone())
                },
            )
            .unwrap()
        };
        let pending = start();
        setup_only(pending.sent());
        let live = pending
            .negotiate(&s, &hello("Kimi Code CLI", VERSION, 1))
            .unwrap();
        assert!(live.negotiated().unwrap().load_session);
        assert!(live.models().is_none());
        setup_only(live.sent());
        let mut frame: Value = serde_json::from_slice(&hello("Kimi Code CLI", VERSION, 1)).unwrap();
        frame["result"]["agentCapabilities"]["permissions"] = json!(true);
        assert!(start()
            .negotiate(&s, &serde_json::to_vec(&frame).unwrap())
            .is_err());
    }
}
