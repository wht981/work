//! A counted, in-memory byte channel. The peer sees the actual native frames.
use handoff::{Config, Lease};
use mock_codex::{Capabilities, Gate, HistoryPage, NativeSession, Notice, Permit, Scope};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::rc::Rc;

#[derive(Default, Clone)]
pub struct Peer {
    input: Rc<RefCell<VecDeque<u8>>>,
    output: Rc<RefCell<Vec<u8>>>,
}

impl Read for Peer {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut input = self.input.borrow_mut();
        if input.is_empty() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        input.read(buf)
    }
}

impl Write for Peer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.output.borrow_mut().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub type Driver = NativeSession<Peer>;

impl Peer {
    pub fn sent(&self) -> String {
        String::from_utf8(std::mem::take(&mut *self.output.borrow_mut())).unwrap()
    }

    pub fn frame(&self, driver: &mut Driver, line: &str) -> Vec<Notice> {
        writeln!(self.input.borrow_mut(), "{line}").unwrap();
        driver.poll()
    }

    pub fn reply(&self, driver: &mut Driver, id: &str, body: &str) -> Vec<Notice> {
        self.frame(driver, &format!(r#"{{"id":"{id}","result":{body}}}"#))
    }
}

pub fn lease() -> Lease {
    Lease {
        instance: 4,
        generation: 2,
        id: 9,
    }
}

pub fn ready(driver: &mut Driver, peer: &Peer) {
    let id = driver.handshake().unwrap();
    let outgoing = peer.sent();
    assert_eq!(outgoing.lines().count(), 1);
    assert!(outgoing.contains(r#""method":"initialize""#));
    let hello = r#"{"userAgent":"fixture","codexHome":"/synthetic"}"#;
    assert!(matches!(
        peer.reply(driver, &id, hello).as_slice(),
        [Notice::Ready(_)]
    ));
    assert_eq!(peer.sent(), "{\"method\":\"initialized\"}\n");
}

pub fn setup(account: &str, read: bool) -> (Driver, Peer, Permit) {
    let peer = Peer::default();
    let mut caps = Capabilities::simulated("fixture");
    caps.read = read;
    let config = Config {
        account: account.into(),
        profile: "p".into(),
        launch: "offline".into(),
    };
    let mut driver = Driver::new(
        peer.clone(),
        Gate::at(1),
        &lease(),
        3,
        &config,
        "/synthetic",
        caps,
    )
    .unwrap();
    ready(&mut driver, &peer);
    let permit = Permit {
        id: "g".into(),
        account: account.into(),
        profile: "p".into(),
        thread: "same".into(),
        scope: Scope::ReadHistory,
        expires: 10,
        revision: 1,
    };
    driver.gate_mut().issue(&permit);
    (driver, peer, permit)
}

impl Peer {
    pub fn refs(&self, driver: &mut Driver, grant: &Permit) -> Box<HistoryPage> {
        let id = driver.read_history_page(grant, None).unwrap();
        let request = format!(
            r#"{{"id":"{id}","method":"thread/turns/list","params":{{"threadId":"same","itemsView":"notLoaded","limit":32}}}}"#
        );
        assert_eq!(self.sent(), format!("{request}\n"));
        let refs = r#"{"threadId":"same","data":[{"id":"t","items":[{"text":"hidden"}]},{"id":"other"}],"nextCursor":"refs"}"#;
        self.page(driver, &id, refs)
    }

    pub fn page(&self, driver: &mut Driver, id: &str, body: &str) -> Box<HistoryPage> {
        let mut notices = self.reply(driver, id, body);
        while !self.input.borrow().is_empty() {
            assert!(notices.is_empty());
            notices.extend(driver.poll());
        }
        assert_eq!(notices.len(), 1);
        let debug = format!("{notices:?}");
        for needle in ["private", "hidden", "next", "问题"] {
            assert!(!debug.contains(needle));
        }
        let Some(Notice::HistoryPage { id: actual, page }) = notices.pop() else {
            panic!("expected history page")
        };
        assert_eq!(actual, id);
        assert_eq!(self.sent(), "");
        page
    }
    pub fn request(
        &self,
        driver: &mut Driver,
        grant: &Permit,
        page: &HistoryPage,
        cursor: &str,
    ) -> String {
        let id = driver.read_history_content(grant, page, "t").unwrap();
        let frame = format!(
            r#"{{"id":"{id}","method":"thread/items/list","params":{{"threadId":"same","turnId":"t","limit":32{cursor}}}}}"#
        );
        assert_eq!(self.sent(), format!("{frame}\n"));
        id
    }
}
