//! A memory-only NDJSON peer. Check the entire outbound trace, including
//! unsolicited reads, approval replies and writes after authority changes.
use handoff::{Config, Lease};
use mock_codex::{Capabilities, Gate, NativeSession, Notice, Permit, Scope, Value};
use serde_json::{json, Value as Json};
use std::{
    cell::RefCell,
    collections::VecDeque,
    io::{self, Read, Write},
    rc::Rc,
};

#[derive(Default, Clone)]
pub(super) struct Peer {
    input: Rc<RefCell<VecDeque<u8>>>,
    pub(super) sent: Rc<RefCell<Vec<u8>>>,
}
impl Read for Peer {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let mut q = self.input.borrow_mut();
        if q.is_empty() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        q.read(b)
    }
}
impl Write for Peer {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.sent.borrow_mut().write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Peer {
    pub(super) fn feed(&self, frame: Json) {
        let mut q = self.input.borrow_mut();
        q.extend(frame.to_string().bytes());
        q.push_back(b'\n');
    }
    pub(super) fn one(&self, method: &str) -> Json {
        let bytes = std::mem::take(&mut *self.sent.borrow_mut());
        let frame: Json = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(frame["method"], method);
        frame
    }
}
pub(super) fn connect(read: bool) -> (NativeSession<Peer>, Peer, Permit) {
    let peer = Peer::default();
    let mut caps = Capabilities::simulated("fixture");
    caps.read = read;
    let mut session = NativeSession::new(
        peer.clone(),
        Gate::at(5),
        &Lease {
            instance: 3,
            generation: 2,
            id: 1,
        },
        1,
        &Config {
            account: "owner".into(),
            profile: "profile".into(),
            launch: "fixture".into(),
        },
        "/w8",
        caps,
    )
    .unwrap();
    let id = session.handshake().unwrap();
    assert_eq!(peer.one("initialize")["id"], id);
    peer.feed(json!({"id":id,"result":{"userAgent":"fixture","codexHome":"/w8"}}));
    assert!(matches!(session.poll().as_slice(), [Notice::Ready(_)]));
    peer.one("initialized");
    let permit = Permit {
        id: "inspect".into(),
        account: "owner".into(),
        profile: "profile".into(),
        thread: "thread".into(),
        scope: Scope::ReadHistory,
        revision: 1,
        expires: 20,
    };
    session.gate_mut().issue(&permit);
    (session, peer, permit)
}

#[test]
fn w8_s03_normal() {
    let (mut session, peer, permit) = connect(true);
    let id = session.read_history(&permit).unwrap();
    let frame = peer.one("thread/read");
    assert_eq!(frame["id"], id);
    assert_eq!(frame["params"], json!({"threadId":"thread"}));
    peer.feed(json!({"id":id,"result":{"thread":{"id":"thread","preview":"摘要","path":"private","turns":[]}}}));
    let expected = Value::from(vec![
        ("threadId", "thread".into()),
        ("preview", "摘要".into()),
    ]);
    assert!(
        matches!(session.poll().as_slice(),[Notice::Response{id:actual,result}] if actual==&id && result==&expected)
    );
    peer.feed(json!({"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"turn","status":"completed"}}}));
    assert!(matches!(session.poll().as_slice(), [Notice::Rejected(_)]));
    assert!(peer.sent.borrow().is_empty());
    assert!(session.unknown_attempts().is_empty());
}

#[test]
fn w8_s03_reject() {
    let (mut denied, peer, p) = connect(false);
    assert!(denied.read_history(&p).is_err());
    assert!(peer.sent.borrow().is_empty());
    for revoked in [false, true] {
        let (mut session, peer, permit) = connect(true);
        let other = Permit {
            account: "other".into(),
            id: "wrong".into(),
            ..permit.clone()
        };
        session.gate_mut().issue(&other);
        assert!(session.read_history(&other).is_err());
        assert!(peer.sent.borrow().is_empty());
        let id = session.read_history(&permit).unwrap();
        peer.one("thread/read");
        if revoked {
            session.gate_mut().revoke(&permit.id);
        }
        let thread = if revoked { "thread" } else { "other" };
        peer.feed(
            json!({"id":id,"result":{"thread":{"id":thread,"preview":"withheld","turns":[]}}}),
        );
        assert!(matches!(session.poll().as_slice(), [Notice::Rejected(_)]));
        assert!(peer.sent.borrow().is_empty());
    }
}
