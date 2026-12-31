#[test]
fn h2_initialize_handoff() {
    use mock_acp::opencode::handshake::{Failure, Handshake, Input, Launch, Status};
    let s = scope("opencode");
    let mut frame = hello("opencode", "1.19.6", 1);
    frame.push(b'\n');
    let start = || {
        Handshake::start(
            grant(&s),
            Launch {
                cwd: ROOT,
                version: "1.19.6",
                args: &["acp"],
            },
            1,
            10,
            || MockPipe::new(s.clone()),
        )
        .unwrap()
    };
    let (mut live, init) = start();
    let (mut untaken, unused) = start();
    let (mut wrong, other) = start();
    let mut mismatched = s.clone();
    mismatched.profile = "different".into();
    assert_eq!(other.into_bytes(&mismatched).unwrap_err(), Error::Origin);
    assert!(!init.into_bytes(&s).unwrap().is_empty());
    let observe =
        |link: &mut Handshake, data: &[u8]| link.observe(&s, 2, Input::Bytes(data)).unwrap();
    let rejected = Status::Failed(Failure::Negotiation);
    assert_eq!(observe(&mut untaken, &frame[..5]), rejected);
    assert!(unused.into_bytes(&s).is_err());
    assert_eq!(observe(&mut untaken, &frame[5..]), rejected);
    assert_eq!(observe(&mut wrong, &frame), rejected);
    assert_eq!(observe(&mut live, &frame[..5]), Status::Waiting);
    assert_eq!(
        observe(&mut live, &frame[5..]),
        Status::Ready { load_session: true }
    );
    for link in [untaken, wrong, live] {
        setup_only(link.sent());
    }
}

#[test]
fn h3_legacy_is_not_strict() {
    let s = scope(CLIENT);
    let mut k = Kimi::start(grant(&s), VERSION, || MockPipe::new(s.clone())).unwrap();
    let notice = k.receive(&s, &hello("Kimi Code CLI", VERSION, 1)).unwrap();
    assert_eq!(
        notice.signal,
        Signal::Acp(Event::Initialized { load_session: true })
    );
    assert!(k.negotiated().is_none());
    assert!(k.models().is_none());
    setup_only(k.sent());
}
