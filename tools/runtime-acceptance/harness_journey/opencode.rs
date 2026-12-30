#[test]
fn h2_launch() {
    use mock_acp::opencode::handshake::{Failure, Handshake, Input, Launch, Status};
    let s = scope("opencode");
    let launch = || Launch {
        cwd: ROOT,
        version: "1.19.6",
        args: &["acp"],
    };
    let mut frame = hello("opencode", "1.19.6", 1);
    frame.push(b'\n');
    let bad = Launch {
        args: &["--acp"],
        ..launch()
    };
    assert!(matches!(
        Handshake::start(grant(&s), bad, 1, 10, || panic!()),
        Err(Failure::Arguments)
    ));
    let mut wrong = hello("opencode", "1.19.6", 2);
    wrong.push(b'\n');
    for (time, input, expected) in [
        (
            2,
            Input::Bytes(&frame),
            Status::Ready { load_session: true },
        ),
        (
            2,
            Input::Exited(Some(1)),
            Status::Failed(Failure::Exited(Some(1))),
        ),
        (11, Input::Tick, Status::Failed(Failure::Timeout)),
        (2, Input::Bytes(b"bad\n"), Status::Failed(Failure::Format)),
        (
            2,
            Input::Bytes(&wrong),
            Status::Failed(Failure::Negotiation),
        ),
        (2, Input::Revoked, Status::Failed(Failure::Revoked)),
        (3, Input::Eof, Status::Failed(Failure::Truncated)),
    ] {
        let (mut link, init) =
            Handshake::start(grant(&s), launch(), 1, 10, || MockPipe::new(s.clone())).unwrap();
        assert!(!init.into_bytes(&s).unwrap().is_empty());
        if expected == Status::Failed(Failure::Truncated) {
            assert_eq!(
                link.observe(&s, 2, Input::Bytes(&frame[..7])).unwrap(),
                Status::Waiting
            );
        }
        assert_eq!(link.observe(&s, time, input).unwrap(), expected);
        if matches!(expected, Status::Failed(_)) {
            assert_eq!(
                link.observe(&s, 12, Input::Bytes(&frame)).unwrap(),
                expected
            );
        }
        setup_only(link.sent());
    }
}
