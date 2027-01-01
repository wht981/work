//! Synthetic non-blocking peer. Observe bytes independently of the adapter codec.
use handoff::{Config, Lease};
use mock_codex::{Capabilities, ExecutionPayload, Gate, NativeSession, Notice, Permit, Scope};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::rc::Rc;

#[derive(Default)]
struct Bytes {
    incoming: VecDeque<u8>,
    outgoing: Vec<u8>,
    eof: bool,
}
#[derive(Default, Clone)]
pub struct Peer(Rc<RefCell<Bytes>>);
pub type Driver = NativeSession<Peer>;

impl Read for Peer {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        let mut stream = self.0.borrow_mut();
        if stream.incoming.is_empty() && !stream.eof {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        stream.incoming.read(dst)
    }
}
impl Write for Peer {
    fn write(&mut self, src: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().outgoing.write(src)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Peer {
    pub fn push(&self, bytes: &[u8]) {
        self.0.borrow_mut().incoming.extend(bytes);
    }
    pub fn eof(&self) {
        self.0.borrow_mut().eof = true;
    }
    pub fn frame(&self, driver: &mut Driver, frame: &str) -> Notice {
        self.push(frame.as_bytes());
        self.push(b"\n");
        let events = driver.poll();
        assert_eq!(events.len(), 1);
        events.into_iter().next().unwrap()
    }
    pub fn reply(&self, driver: &mut Driver, id: &str, body: &str) -> Notice {
        self.frame(driver, &format!(r#"{{"id":"{id}","result":{body}}}"#))
    }
    pub fn sent(&self, line: &str) {
        assert_eq!(
            std::mem::take(&mut self.0.borrow_mut().outgoing),
            format!("{line}\n").as_bytes()
        );
    }
    pub fn silent(&self) {
        assert!(self.0.borrow().outgoing.is_empty());
    }
    pub fn expect_initialize(&self, id: &str) {
        let version = env!("CARGO_PKG_VERSION");
        self.sent(&format!(r#"{{"id":"{id}","method":"initialize","params":{{"clientInfo":{{"name":"work","version":"{version}"}}}}}}"#));
    }
    pub fn ready(&self, driver: &mut Driver) {
        let id = driver.handshake().unwrap();
        self.expect_initialize(&id);
        assert!(matches!(
            self.reply(
                driver,
                &id,
                r#"{"userAgent":"fixture","codexHome":"/fixture"}"#
            ),
            Notice::Ready(_)
        ));
        self.sent(r#"{"method":"initialized"}"#);
    }
    pub fn start(&self, driver: &mut Driver, permit: &Permit) -> String {
        let id = driver.start_turn(permit, &payload()).unwrap();
        let thread = &permit.thread;
        self.sent(&format!(r#"{{"id":"{id}","method":"turn/start","params":{{"threadId":"{thread}","input":[{{"type":"text","text":"sample"}}]}}}}"#));
        id
    }
}

pub fn lease() -> Lease {
    Lease {
        instance: 3,
        generation: 2,
        id: 4,
    }
}

pub fn open() -> (Driver, Peer) {
    let peer = Peer::default();
    let config = Config {
        account: "a".into(),
        profile: "p".into(),
        launch: "fixture".into(),
    };
    let mut driver = NativeSession::new(
        peer.clone(),
        Gate::at(1),
        &lease(),
        1,
        &config,
        "/fixture",
        Capabilities::simulated("fixture"),
    )
    .unwrap();
    peer.ready(&mut driver);
    (driver, peer)
}

pub fn issue(driver: &mut Driver, thread: &str, id: &str, scope: Scope) -> Permit {
    let permit = Permit {
        id: id.into(),
        thread: thread.into(),
        account: "a".into(),
        profile: "p".into(),
        scope,
        revision: 1,
        expires: 10,
    };
    driver.gate_mut().issue(&permit);
    permit
}

pub fn execute(driver: &mut Driver, thread: &str) -> Permit {
    let id = format!("attempt-{thread}");
    issue(driver, thread, &id, Scope::Execute { turn: id.clone() })
}

pub fn payload() -> ExecutionPayload {
    ExecutionPayload {
        material_ref: "never-send".into(),
        instruction: "sample".into(),
    }
}
