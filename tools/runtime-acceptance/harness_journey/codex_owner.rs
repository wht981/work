#[test]
fn h1_nested_owner() {
    let (ch, mut s, p) = setup();
    let id = s.read_history_page(&p, None).unwrap();
    let refs = ch.reply(&mut s, &id, PAGE);
    let [Notice::HistoryPage { page, .. }] = refs.as_slice() else {
        panic!()
    };
    let body = r#"{"threadId":"shared","data":[{"turnId":"t","item":{"type":"agentMessage","id":"m","text":"only-here","turn":{"id":"t","thread":{"id":"shared","turn":{"id":"t","itemId":"m"}}}}}]}"#;
    for (hint, expected) in [("other", false), ("m", true)] {
        let id = s.read_history_content(&p, page, "t").unwrap();
        let frame = body.replace(r#""itemId":"m""#, &format!(r#""itemId":"{hint}""#));
        let reply = ch.reply(&mut s, &id, &frame);
        assert!(!format!("{reply:?}").contains("only-here"));
        if expected {
            let [Notice::HistoryPage { page, .. }] = reply.as_slice() else {
                panic!()
            };
            let mut calls = 0;
            s.take_history_content(&p, page, "t", |id, _, text| {
                assert_eq!((id, text), ("m", "only-here"));
                calls += 1;
            })
            .unwrap();
            assert_eq!(calls, 1);
        } else {
            assert!(matches!(reply.as_slice(), [Notice::Rejected(_)]));
        }
    }
    ch.methods(&[
        "initialize",
        "initialized",
        READ,
        "thread/items/list",
        "thread/items/list",
    ]);
}
