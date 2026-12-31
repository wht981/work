// H1 candidate, appended to the independent byte channel fixture.
#[test]
fn h1_content() {
    let (ch, mut s, p) = setup();
    let id = s.read_history_page(&p, None).unwrap();
    let refs = ch.reply(&mut s, &id, PAGE);
    let [Notice::HistoryPage { page: source, .. }] = refs.as_slice() else {
        panic!()
    };
    assert!(s.read_history_content(&p, source, "absent").is_err());
    let first = s.read_history_content(&p, source, "t").unwrap();
    let body = r#"{"threadId":"shared","data":[{"turnId":"t","item":{"type":"agentMessage","id":"r","text":"fixture-only","truncated":true}}],"nextCursor":"more"}"#;
    let notice = ch.reply(&mut s, &first, body);
    assert!(!format!("{notice:?}").contains("fixture-only"));
    let [Notice::HistoryPage { page, .. }] = notice.as_slice() else {
        panic!()
    };
    let mut calls = 0;
    assert!(s
        .take_history_content(&p, page, "t", |id, role, text| {
            calls += 1;
            assert_eq!((id, role, text), ("r", "assistant", "fixture-only"));
        })
        .unwrap());
    assert!(s
        .take_history_content(&p, &page.clone(), "t", |_, _, _| panic!())
        .is_err());
    let next = s.read_history_content(&p, page, "t").unwrap();
    let empty = ch.reply(
        &mut s,
        &next,
        r#"{"threadId":"shared","cursor":"more","data":[],"nextCursor":null}"#,
    );
    let [Notice::HistoryPage { page: empty, .. }] = empty.as_slice() else {
        panic!()
    };
    assert!(!s
        .take_history_content(&p, empty, "t", |_, _, _| panic!())
        .unwrap());
    assert!(s.read_history_content(&p, page, "t").is_err());
    for bad in [
        body.replace("shared", "other"),
        body.replace("agentMessage", "unknown"),
    ] {
        let id = s.read_history_content(&p, source, "t").unwrap();
        assert!(matches!(
            ch.reply(&mut s, &id, &bad).as_slice(),
            [Notice::Rejected(_)]
        ));
    }
    let id = s.read_history_content(&p, source, "t").unwrap();
    s.gate_mut().revoke(&p.id);
    assert!(matches!(
        ch.reply(&mut s, &id, body).as_slice(),
        [Notice::Rejected(_)]
    ));
    assert_eq!(calls, 1);
    let items = "thread/items/list";
    ch.methods(&[
        "initialize",
        "initialized",
        READ,
        items,
        items,
        items,
        items,
        items,
    ]);
}
