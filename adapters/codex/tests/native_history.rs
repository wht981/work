//! A counted, in-memory byte channel. The peer sees the actual native frames.
use handoff::{Config, Lease};
use mock_codex::{
    Capabilities, Gate, GateError, NativeSession, Notice, Permit, Scope, SessionError,
};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::rc::Rc;

#[derive(Default, Clone)]
struct Peer {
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

type Driver = NativeSession<Peer>;

impl Peer {
    fn sent(&self) -> String {
        String::from_utf8(std::mem::take(&mut *self.output.borrow_mut())).unwrap()
    }

    fn frame(&self, driver: &mut Driver, line: &str) -> Vec<Notice> {
        writeln!(self.input.borrow_mut(), "{line}").unwrap();
        driver.poll()
    }

    fn reply(&self, driver: &mut Driver, id: &str, body: &str) -> Vec<Notice> {
        self.frame(driver, &format!(r#"{{"id":"{id}","result":{body}}}"#))
    }
}

fn lease() -> Lease {
    Lease {
        instance: 4,
        generation: 2,
        id: 9,
    }
}

fn ready(driver: &mut Driver, peer: &Peer) {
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

fn setup(account: &str, read: bool) -> (Driver, Peer, Permit) {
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

#[test]
fn summary_refuses_a_conflicting_thread_before_disclosing_a_preview() {
    let (mut driver, peer, permit) = setup("a", true);
    let id = driver.read_history(&permit).unwrap();
    let body = r#"{"thread":{"id":"same","threadId":"other","preview":"private"}}"#;
    assert!(matches!(
        peer.reply(&mut driver, &id, body).as_slice(),
        [Notice::Rejected(_)]
    ));
    let next = driver.read_history(&permit).unwrap();
    let wrong = r#"{"thread":{"id":"same","requestId":"other","preview":"private"}}"#;
    assert!(matches!(
        peer.reply(&mut driver, &next, wrong).as_slice(),
        [Notice::Rejected(_)]
    ));
}

fn request(peer: &Peer, id: &str, cursor: &str) {
    assert_eq!(
        peer.sent(),
        format!(
            concat!(
                r#"{{"id":"{}","method":"thread/turns/list","params":{{"threadId":"same","itemsView":"notLoaded","limit":32{}}}}}"#,
                "\n"
            ),
            id, cursor
        )
    );
}

const PAGE: &str = r#"{"threadId":"same","accountId":"a","profileId":"p","data":[{"id":"t1","threadId":"same","items":[{"text":"private"}]},{"id":"t2"}],"nextCursor":"next"}"#;

#[test]
fn w3_s03_normal() {
    let (mut driver, peer, grant) = setup("a", true);
    let id = driver.read_history_page(&grant, None).unwrap();
    request(&peer, &id, "");
    let first = peer.reply(&mut driver, &id, PAGE);
    let [Notice::HistoryPage { id: returned, page }] = first.as_slice() else {
        panic!()
    };
    assert_eq!(returned, &id);
    assert_eq!(driver.history_refs(&grant, page).unwrap(), ["t1", "t2"]);
    assert!(driver.history_has_more(&grant, page).unwrap());
    assert!(!format!("{first:?}").contains("private"));
    assert_eq!(peer.sent(), "");

    let next = driver.read_history_page(&grant, Some(page)).unwrap();
    request(&peer, &next, r#","cursor":"next""#);
    let last = r#"{"threadId":"same","cursor":"next","data":[{"id":"t3"}],"nextCursor":null}"#;
    let end = peer.reply(&mut driver, &next, last);
    let [Notice::HistoryPage { page, .. }] = end.as_slice() else {
        panic!()
    };
    assert_eq!(driver.history_refs(&grant, page).unwrap(), ["t3"]);
    assert!(!driver.history_has_more(&grant, page).unwrap());
    assert!(driver.read_history_page(&grant, Some(page)).is_err());
    assert!(matches!(
        peer.reply(&mut driver, &next, last).as_slice(),
        [Notice::Rejected(_)]
    ));

    // An observed turn is not a live subscription or an approval route.
    for event in [
        r#"{"method":"turn/completed","params":{"threadId":"same","turn":{"id":"t1","status":"completed"}}}"#,
        r#"{"id":7,"method":"item/commandExecution/requestApproval","params":{"threadId":"same","turnId":"t1","itemId":"i","approvalId":"a"}}"#,
    ] {
        assert!(matches!(
            peer.frame(&mut driver, event).as_slice(),
            [Notice::Rejected(_)]
        ));
    }
    assert!(driver.unknown_attempts().is_empty());
    assert_eq!(peer.sent(), "");
}

#[test]
fn w3_s03_reject() {
    let (mut disabled, silent, grant) = setup("a", false);
    assert_eq!(
        disabled.read_history_page(&grant, None),
        Err(SessionError::Capability("thread/turns/list"))
    );
    assert_eq!(silent.sent(), "");

    let (mut driver, peer, grant) = setup("a", true);
    let foreign = Permit {
        id: "other".into(),
        account: "b".into(),
        ..grant.clone()
    };
    driver.gate_mut().issue(&foreign);
    assert_eq!(
        driver.read_history_page(&foreign, None),
        Err(SessionError::Gate(GateError::TargetMismatch))
    );
    let missing = Permit {
        id: "missing".into(),
        ..grant.clone()
    };
    assert_eq!(
        driver.read_history_page(&missing, None),
        Err(SessionError::Gate(GateError::NotPermitted))
    );
    let execute = Permit {
        id: "start".into(),
        scope: Scope::Execute { turn: "t".into() },
        ..grant.clone()
    };
    driver.gate_mut().issue(&execute);
    assert_eq!(
        driver.read_history_page(&execute, None),
        Err(SessionError::WrongScope)
    );
    assert_eq!(peer.sent(), "");

    for body in [
        r#"{"threadId":"other","data":[]}"#,
        r#"{"data":[{"id":"t"}]}"#,
        r#"{"threadId":"same","profileId":"else","data":[]}"#,
        r#"{"threadId":"same","accountId":"b","data":[]}"#,
        r#"{"threadId":"same","requestId":"other","data":[]}"#,
        r#"{"threadId":"same","cursor":"unsolicited","data":[]}"#,
        r#"{"threadId":"same","data":[{"id":"ok"},{"id":"other","accountId":"b"}]}"#,
        r#"{"threadId":"same","data":[{"id":"t","threadId":"other"}]}"#,
        r#"{"threadId":"same","data":[{"id":"t"},{"id":"t"}]}"#,
        r#"{"threadId":"same","data":[{"id":" "}]}"#,
        r#"{"threadId":"same","data":[],"nextCursor":1}"#,
    ] {
        let id = driver.read_history_page(&grant, None).unwrap();
        request(&peer, &id, "");
        assert!(
            matches!(
                peer.reply(&mut driver, &id, body).as_slice(),
                [Notice::Rejected(_)]
            ),
            "{body}"
        );
    }
    let id = driver.read_history_page(&grant, None).unwrap();
    request(&peer, &id, "");
    driver.gate_mut().advance(grant.expires);
    assert!(matches!(
        peer.reply(&mut driver, &id, PAGE).as_slice(),
        [Notice::Rejected(_)]
    ));
    assert_eq!(
        driver.read_history_page(&grant, None),
        Err(SessionError::Gate(GateError::Expired))
    );
    assert_eq!(peer.sent(), "");
}

#[test]
fn references_and_cursor_do_not_follow_account_grant_or_connection_changes() {
    let (mut driver, peer, grant) = setup("a", true);
    let id = driver.read_history_page(&grant, None).unwrap();
    request(&peer, &id, "");
    let first = peer.reply(&mut driver, &id, PAGE);
    let [Notice::HistoryPage { page, .. }] = first.as_slice() else {
        panic!()
    };
    for account in ["b", "a"] {
        let (mut other, silent, permission) = setup(account, true);
        assert!(other.history_refs(&permission, page).is_err());
        assert!(other.history_has_more(&permission, page).is_err());
        assert!(other.read_history_page(&permission, Some(page)).is_err());
        assert_eq!(silent.sent(), "");
    }
    let different = Permit {
        id: "h".into(),
        thread: "other".into(),
        ..grant.clone()
    };
    driver.gate_mut().issue(&different);
    assert!(driver.history_refs(&different, page).is_err());
    assert!(driver.read_history_page(&different, Some(page)).is_err());
    assert_eq!(peer.sent(), "");

    let late = driver.read_history_page(&grant, Some(page)).unwrap();
    request(&peer, &late, r#","cursor":"next""#);
    let fresh = Peer::default();
    driver.reconnect(fresh.clone(), &lease(), 4).unwrap();
    ready(&mut driver, &fresh);
    assert!(matches!(
        fresh.reply(&mut driver, &late, PAGE).as_slice(),
        [Notice::Rejected(_)]
    ));
    assert!(driver.history_refs(&grant, page).is_err());
    assert!(driver.read_history_page(&grant, Some(page)).is_err());
    let id = driver.read_history_page(&grant, None).unwrap();
    request(&fresh, &id, "");
    let second = fresh.reply(&mut driver, &id, PAGE);
    let [Notice::HistoryPage { page, .. }] = second.as_slice() else {
        panic!()
    };
    let pending = driver.read_history_page(&grant, None).unwrap();
    request(&fresh, &pending, "");
    driver.gate_mut().revoke(&grant.id);
    assert!(matches!(
        fresh.reply(&mut driver, &pending, PAGE).as_slice(),
        [Notice::Rejected(_)]
    ));
    assert!(driver.history_refs(&grant, page).is_err());
    assert!(driver.read_history_page(&grant, Some(page)).is_err());
    assert_eq!(fresh.sent(), "");
}

#[test]
fn nested_owner_conflicts_cannot_hide_behind_a_matching_page_thread() {
    let (mut driver, peer, permit) = setup("a", true);
    for body in [
        r#"{"threadId":"same","thread":{"id":"other"},"data":[]}"#,
        r#"{"threadId":"same","thread":{"id":"same","accountId":"other"},"data":[]}"#,
        r#"{"threadId":"same","data":[{"id":"turn","thread":{"id":"same","profileId":"other"}}]}"#,
    ] {
        let id = driver.read_history_page(&permit, None).unwrap();
        request(&peer, &id, "");
        assert!(
            matches!(
                peer.reply(&mut driver, &id, body).as_slice(),
                [Notice::Rejected(_)]
            ),
            "{body}"
        );
    }
    let id = driver.read_history(&permit).unwrap();
    let line = format!(
        r#"{{"id":"{id}","threadId":"other","result":{{"thread":{{"id":"same","preview":"private"}}}}}}"#
    );
    assert!(matches!(
        peer.frame(&mut driver, &line).as_slice(),
        [Notice::Rejected(_)]
    ));
}

#[test]
fn invalid_continuations_and_changed_grants_cannot_advance_a_page() {
    let (mut driver, peer, grant) = setup("a", true);
    let id = driver.read_history_page(&grant, None).unwrap();
    request(&peer, &id, "");
    let first = peer.reply(&mut driver, &id, PAGE);
    let [Notice::HistoryPage { page, .. }] = first.as_slice() else {
        panic!()
    };
    let oversized = (0..33)
        .map(|key| format!(r#"{{"id":"{key}"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    for body in [
        r#"{"threadId":"same","cursor":"other","data":[]}"#,
        r#"{"threadId":"same","cursor":"next","data":[],"nextCursor":"next"}"#,
        &format!(r#"{{"threadId":"same","data":[{oversized}]}}"#),
    ] {
        let next = driver.read_history_page(&grant, Some(page)).unwrap();
        request(&peer, &next, r#","cursor":"next""#);
        assert!(matches!(
            peer.reply(&mut driver, &next, body).as_slice(),
            [Notice::Rejected(_)]
        ));
    }
    let next = driver.read_history_page(&grant, Some(page)).unwrap();
    request(&peer, &next, r#","cursor":"next""#);
    let revised = Permit {
        revision: grant.revision + 1,
        ..grant.clone()
    };
    driver.gate_mut().issue(&revised);
    let valid = r#"{"threadId":"same","cursor":"next","data":[]}"#;
    assert!(matches!(
        peer.reply(&mut driver, &next, valid).as_slice(),
        [Notice::Rejected(_)]
    ));
    for current in [&grant, &revised] {
        assert!(driver.history_refs(current, page).is_err());
        assert!(driver.history_has_more(current, page).is_err());
        assert!(driver.read_history_page(current, Some(page)).is_err());
    }
    assert_eq!(peer.sent(), "");
}
