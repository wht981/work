//! Synthetic App Server. Count every outbound line, including after refusal.
use handoff::{Config, Lease};
use mock_codex::{Capabilities, Gate, NativeSession, Notice, Permit, Scope};
use std::{
    cell::RefCell,
    collections::VecDeque,
    io::{self, Read, Write},
    rc::Rc,
};

#[derive(Default, Clone)]
struct Channel {
    input: Rc<RefCell<VecDeque<u8>>>,
    lines: Rc<RefCell<Vec<u8>>>,
}
impl Read for Channel {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut input = self.input.borrow_mut();
        if input.is_empty() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        input.read(out)
    }
}
impl Write for Channel {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.lines.borrow_mut().write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Channel {
    fn reply(&self, s: &mut NativeSession<Self>, id: &str, body: &str) -> Vec<Notice> {
        writeln!(
            self.input.borrow_mut(),
            r#"{{"id":"{id}","result":{body}}}"#
        )
        .unwrap();
        s.poll()
    }
    fn methods(&self, expected: &[&str]) {
        let output = String::from_utf8(self.lines.borrow().clone()).unwrap();
        assert_eq!(output.lines().count(), expected.len());
        for (line, method) in output.lines().zip(expected) {
            assert!(line.contains(&format!(r#""method":"{method}""#)));
        }
    }
}
fn lease() -> Lease {
    Lease {
        instance: 1,
        generation: 1,
        id: 1,
    }
}
fn setup() -> (Channel, NativeSession<Channel>, Permit) {
    let ch = Channel::default();
    let cfg = Config {
        account: "local".into(),
        profile: "p".into(),
        launch: "fixture".into(),
    };
    let mut s = NativeSession::new(
        ch.clone(),
        Gate::at(1),
        &lease(),
        1,
        &cfg,
        "/h8",
        Capabilities::simulated("fixture"),
    )
    .unwrap();
    handshake(&ch, &mut s);
    let permit = Permit {
        id: "read".into(),
        account: cfg.account,
        profile: cfg.profile,
        thread: "shared".into(),
        scope: Scope::ReadHistory,
        expires: 10,
        revision: 1,
    };
    s.gate_mut().issue(&permit);
    (ch, s, permit)
}
fn handshake(ch: &Channel, s: &mut NativeSession<Channel>) {
    let id = s.handshake().unwrap();
    ch.methods(&["initialize"]);
    assert!(matches!(
        ch.reply(s, &id, r#"{"userAgent":"fixture","codexHome":"/h8"}"#)
            .as_slice(),
        [Notice::Ready(_)]
    ));
    ch.methods(&["initialize", "initialized"]);
}
const PAGE: &str = r#"{"threadId":"shared","data":[{"id":"t","items":[{"text":"fixture-secret"}]}],"nextCursor":"more"}"#;
const READ: &str = "thread/turns/list";

#[test]
fn h1_normal() {
    let (ch, mut s, p) = setup();
    let id = s.read_history_page(&p, None).unwrap();
    let result = ch.reply(&mut s, &id, PAGE);
    let [Notice::HistoryPage { page, .. }] = result.as_slice() else {
        panic!()
    };
    assert_eq!(s.history_refs(&p, page).unwrap(), ["t"]);
    assert!(!format!("{result:?}").contains("fixture-secret"));
    let next = s.read_history_page(&p, Some(page)).unwrap();
    let empty = ch.reply(
        &mut s,
        &next,
        r#"{"threadId":"shared","cursor":"more","data":[],"nextCursor":null}"#,
    );
    let [Notice::HistoryPage { page, .. }] = empty.as_slice() else {
        panic!()
    };
    assert!(s.history_refs(&p, page).unwrap().is_empty());
    assert!(!s.history_has_more(&p, page).unwrap());
    ch.methods(&["initialize", "initialized", READ, READ]);
}

#[test]
fn h1_reject() {
    let (ch, mut s, p) = setup();
    let wrong = s.read_history_page(&p, None).unwrap();
    let rejected = ch.reply(&mut s, &wrong, &PAGE.replace("shared", "different"));
    assert!(matches!(rejected.as_slice(), [Notice::Rejected(_)]));
    let id = s.read_history_page(&p, None).unwrap();
    let result = ch.reply(&mut s, &id, PAGE);
    let [Notice::HistoryPage { page, .. }] = result.as_slice() else {
        panic!()
    };
    let next = s.read_history_page(&p, Some(page)).unwrap();
    let fresh = Channel::default();
    s.reconnect(fresh.clone(), &lease(), 2).unwrap();
    handshake(&fresh, &mut s);
    assert!(matches!(
        fresh.reply(&mut s, &next, PAGE).as_slice(),
        [Notice::Rejected(_)]
    ));
    assert!(s.read_history_page(&p, Some(page)).is_err());
    let pending = s.read_history_page(&p, None).unwrap();
    s.gate_mut().revoke(&p.id);
    assert!(matches!(
        fresh.reply(&mut s, &pending, PAGE).as_slice(),
        [Notice::Rejected(_)]
    ));
    assert!(s.read_history_page(&p, None).is_err());
    assert!(s.unknown_attempts().is_empty());
    ch.methods(&["initialize", "initialized", READ, READ, READ]);
    fresh.methods(&["initialize", "initialized", READ]);
}
