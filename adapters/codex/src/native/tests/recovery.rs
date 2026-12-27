use super::{config, connect, lease, one, open, pair, permit, ready, reply, sent, Driver};
use crate::{
    Capabilities, ExecutionPayload, Gate, NativeSession, Notice, Permit, Scope, SessionError, Value,
};
use std::io::Write;
use std::os::unix::net::UnixStream;

fn execute(s: &mut Driver) -> Permit {
    permit(
        s,
        "exec",
        "A",
        Scope::Execute {
            turn: "attempt".into(),
        },
    )
}

fn payload() -> ExecutionPayload {
    ExecutionPayload {
        material_ref: "local-only".into(),
        instruction: "fixture".into(),
    }
}

fn query(s: &mut Driver, id: &str, thread: &str) -> Permit {
    permit(
        s,
        id,
        thread,
        Scope::Reconcile {
            attempt: "attempt".into(),
        },
    )
}

fn start(s: &mut Driver, peer: &UnixStream) -> (Permit, String) {
    let p = execute(s);
    let id = s.start_turn(&p, &payload()).unwrap();
    let params = one(peer, "turn/start");
    assert_eq!(
        params,
        crate::json::parse(r#"{"threadId":"A","input":[{"type":"text","text":"fixture"}]}"#)
            .unwrap()
    );
    assert!(s.start_turn(&p, &payload()).is_err());
    assert!(sent(peer).is_empty());
    (p, id)
}

const OLD_TURN: &str = r#"{"turn":{"id":"old","status":"inProgress"}}"#;

fn complete(s: &mut Driver, mut peer: &UnixStream, turn: &str) -> Vec<Notice> {
    writeln!(
        peer,
        r#"{{"method":"turn/completed","params":{{"threadId":"A","turn":{{"id":"{turn}","status":"completed"}}}}}}"#
    )
    .unwrap();
    s.poll()
}

fn after_completed_turn() -> (Driver, UnixStream) {
    let (mut s, peer) = open();
    let p = permit(
        &mut s,
        "first",
        "A",
        Scope::Execute {
            turn: "first".into(),
        },
    );
    let id = s.start_turn(&p, &payload()).unwrap();
    one(&peer, "turn/start");
    assert!(matches!(
        reply(&mut s, &peer, &id, OLD_TURN).as_slice(),
        [Notice::Response { .. }]
    ));
    assert!(matches!(
        complete(&mut s, &peer, "old").as_slice(),
        [Notice::Response { .. }]
    ));
    assert!(s.unknown_attempts().is_empty());
    assert!(sent(&peer).is_empty());
    (s, peer)
}

fn reject_reused_turn(s: &mut Driver, peer: &UnixStream) {
    let (p, id) = start(s, peer);
    // The request id is current. Only the native turn belongs to the old run.
    let response = reply(s, peer, &id, OLD_TURN);
    let late = complete(s, peer, "old");
    assert!(
        s.unknown_attempts().contains("attempt"),
        "{response:?} {late:?}"
    );
    assert!(matches!(response.as_slice(), [Notice::Rejected(_)]));
    assert!(matches!(late.as_slice(), [Notice::Rejected(_)]));
    let q = query(s, "check", "A");
    let read = s.reconcile(&q).unwrap();
    assert_eq!(
        one(peer, "thread/read"),
        Value::from(vec![("threadId", "A".into())])
    );
    let history = r#"{"thread":{"id":"A","turns":[{"id":"old","status":"completed"}]}}"#;
    assert!(matches!(
        reply(s, peer, &read, history).as_slice(),
        [Notice::Response { result, .. }] if result.get("status") == Some(&"unknown".into())
    ));
    assert!(s.unknown_attempts().contains("attempt"));
    assert!(s.start_turn(&p, &payload()).is_err());
    assert!(sent(peer).is_empty());
}

#[test]
fn late_completed_turn_on_same_connection() {
    let (mut s, peer) = after_completed_turn();
    reject_reused_turn(&mut s, &peer);
}

#[test]
fn late_completed_turn_after_reconnect() {
    let (mut s, old) = after_completed_turn();
    drop(old);
    assert_eq!(s.poll(), [Notice::Disconnected]);
    let (channel, peer) = pair();
    s.reconnect(channel, &lease(), 2).unwrap();
    ready(&mut s, &peer);
    reject_reused_turn(&mut s, &peer);
    assert!(s.watch_turn(&lease(), 2, "A", "old").is_err());
    s.watch_turn(&lease(), 2, "B", "old").unwrap();
    assert!(sent(&peer).is_empty());
}

#[test]
fn late_completed_turn_after_instance_replacement() {
    let (mut s, _old) = after_completed_turn();
    assert_eq!(s.exited(&lease()), Ok(Notice::Exited));
    let mut replacement = lease();
    replacement.generation += 1;
    let (channel, peer) = pair();
    s.replace_instance(channel, &replacement, 1, &config())
        .unwrap();
    ready(&mut s, &peer);
    reject_reused_turn(&mut s, &peer);
}

#[test]
fn late_completed_turn_does_not_end_a_fresh_turn() {
    let (mut s, _old) = after_completed_turn();
    let (channel, peer) = pair();
    s.reconnect(channel, &lease(), 2).unwrap();
    ready(&mut s, &peer);
    let (_, id) = start(&mut s, &peer);
    let fresh = r#"{"turn":{"id":"fresh","status":"inProgress"}}"#;
    assert!(matches!(
        reply(&mut s, &peer, &id, fresh).as_slice(),
        [Notice::Response { .. }]
    ));
    assert!(matches!(
        complete(&mut s, &peer, "old").as_slice(),
        [Notice::Rejected(_)]
    ));
    assert!(s.unknown_attempts().contains("attempt"));
    assert!(matches!(
        complete(&mut s, &peer, "fresh").as_slice(),
        [Notice::Response { id, .. }] if id == "fresh"
    ));
    assert!(s.unknown_attempts().is_empty());
    assert!(sent(&peer).is_empty());
}

#[test]
fn lost_start_reply_reads_only_the_original_thread_and_never_retries() {
    let (mut s, old) = open();
    let (p, old_id) = start(&mut s, &old);
    drop(old);
    assert_eq!(s.poll(), [Notice::Disconnected]);
    assert!(s.unknown_attempts().contains("attempt"));
    let (channel, peer) = pair();
    s.reconnect(channel, &lease(), 2).unwrap();
    assert!(sent(&peer).is_empty());
    ready(&mut s, &peer);
    let wrong = query(&mut s, "other", "B");
    assert!(s.reconcile(&wrong).is_err());
    assert!(s.start_turn(&p, &payload()).is_err());
    let fresh = permit(&mut s, "new", "A", p.scope.clone());
    assert!(s.start_turn(&fresh, &payload()).is_err());
    assert!(sent(&peer).is_empty());
    let q = query(&mut s, "lookup", "A");
    let id = s.reconcile(&q).unwrap();
    assert_eq!(
        one(&peer, "thread/read"),
        Value::from(vec![("threadId", "A".into())])
    );
    assert!(matches!(
        reply(
            &mut s,
            &peer,
            &old_id,
            r#"{"turn":{"id":"late","status":"inProgress"}}"#
        )
        .as_slice(),
        [Notice::Rejected(_)]
    ));
    let result = r#"{"thread":{"id":"A","preview":"private","turns":[{"id":"latest","status":"completed"}]},"receipt":"unbound"}"#;
    assert!(
        matches!(reply(&mut s,&peer,&id,result).as_slice(),[Notice::Response {result,..}]
        if result == &Value::from(vec![("attempt","attempt".into()),("status","unknown".into())]))
    );
    assert!(s.unknown_attempts().contains("attempt"));
    assert!(sent(&peer).is_empty());
}

#[test]
fn instance_exit_needs_new_authority_and_exact_original_native_turn() {
    let (mut s, old) = open();
    let (p, id) = start(&mut s, &old);
    let accepted = r#"{"turn":{"id":"native-A","status":"inProgress"}}"#;
    assert!(matches!(
        reply(&mut s, &old, &id, accepted).as_slice(),
        [Notice::Response { .. }]
    ));
    let q = query(&mut s, "old", "A");
    let mut replacement = lease();
    replacement.generation += 1;
    assert!(s.exited(&replacement).is_err());
    assert_eq!(s.exited(&lease()), Ok(Notice::Exited));
    assert!(s.reconnect(pair().0, &lease(), 2).is_err());
    assert!(s
        .replace_instance(pair().0, &lease(), 1, &config())
        .is_err());
    let mut other = config();
    other.profile = "other".into();
    assert!(s
        .replace_instance(pair().0, &replacement, 1, &other)
        .is_err());
    let (channel, peer) = pair();
    s.replace_instance(channel, &replacement, 1, &config())
        .unwrap();
    ready(&mut s, &peer);
    assert!(s.start_turn(&p, &payload()).is_err());
    assert!(s.reconcile(&q).is_err());
    assert!(sent(&peer).is_empty());
    let fresh = query(&mut s, "fresh", "A");
    for result in [
        r#"{"data":[{"id":"latest","status":"completed"}]}"#,
        r#"{"threadId":"B","data":[{"id":"native-A","status":"completed"}]}"#,
    ] {
        let id = s.reconcile(&fresh).unwrap();
        assert_eq!(
            one(&peer, "thread/turns/list"),
            crate::json::parse(r#"{"threadId":"A","itemsView":"notLoaded","limit":1}"#).unwrap()
        );
        assert!(matches!(
            reply(&mut s, &peer, &id, result).as_slice(),
            [Notice::Rejected(_)]
        ));
        assert!(s.unknown_attempts().contains("attempt"));
    }
    let id = s.reconcile(&fresh).unwrap();
    one(&peer, "thread/turns/list");
    let done = r#"{"data":[{"id":"native-A","status":"interrupted"}]}"#;
    assert!(
        matches!(reply(&mut s,&peer,&id,done).as_slice(),[Notice::Response {result,..}]
        if result.get("status")==Some(&"interrupted".into()))
    );
    assert!(s.unknown_attempts().is_empty());
    assert!(sent(&old).is_empty() && sent(&peer).is_empty());
}

#[test]
fn incompatible_hello_unsupported_reads_and_revocation_do_not_disclose_data() {
    let mut caps = Capabilities::simulated("fixture");
    caps.read = false;
    let (mut s, peer) = connect(caps);
    let id = s.handshake().unwrap();
    one(&peer, "initialize");
    let n = reply(
        &mut s,
        &peer,
        &id,
        r#"{"userAgent":"fixture","codexHome":"/other"}"#,
    );
    assert!(matches!(n.as_slice(), [Notice::Rejected(_)]));
    let read = permit(&mut s, "read", "A", Scope::ReadHistory);
    assert_eq!(s.read_history(&read), Err(SessionError::NotHandshaken));
    assert!(sent(&peer).is_empty());
    let (channel, peer) = pair();
    s.reconnect(channel, &lease(), 2).unwrap();
    ready(&mut s, &peer);
    assert_eq!(
        s.read_history(&read),
        Err(SessionError::Capability("thread/read"))
    );
    assert!(sent(&peer).is_empty());
    let (mut s, peer) = open();
    let read = permit(&mut s, "read", "A", Scope::ReadHistory);
    let id = s.read_history(&read).unwrap();
    one(&peer, "thread/read");
    s.gate_mut().revoke(&read.id);
    let n = reply(
        &mut s,
        &peer,
        &id,
        r#"{"thread":{"id":"A","preview":"private"}}"#,
    );
    assert!(matches!(n.as_slice(), [Notice::Rejected(_)]));
    assert!(s.read_history(&read).is_err());
    assert!(sent(&peer).is_empty());
}

#[test]
fn ambiguous_json_fences_the_channel_and_cannot_create_a_route() {
    let (mut s, mut peer) = open();
    peer.write_all(b"{\"id\":7,\"id\":8}\n").unwrap();
    assert!(matches!(
        s.poll().as_slice(),
        [Notice::Rejected(_), Notice::Disconnected]
    ));
    assert_eq!(s.handshake(), Err(SessionError::NotConnected));
    assert!(sent(&peer).is_empty());
}

#[test]
fn a_partial_write_fences_the_attempt_without_spending_or_retrying() {
    struct Partial(UnixStream, Option<usize>);
    impl std::io::Read for Partial {
        fn read(&mut self, dst: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(dst)
        }
    }
    impl Write for Partial {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let cutoff = if bytes.windows(10).any(|v| v == b"turn/start") {
                5
            } else {
                bytes.len()
            };
            let left = self.1.get_or_insert(cutoff);
            if *left == 0 {
                return Err(std::io::ErrorKind::WouldBlock.into());
            }
            let n = self.0.write(&bytes[..bytes.len().min(*left)])?;
            *left -= n;
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.1 = None;
            Ok(())
        }
    }
    let (channel, peer) = pair();
    let mut s = NativeSession::new(
        Partial(channel, None),
        Gate::at(8),
        &lease(),
        1,
        &config(),
        "/fixture",
        Capabilities::simulated("fixture"),
    )
    .unwrap();
    let id = s.handshake().unwrap();
    one(&peer, "initialize");
    let mut peer = peer;
    writeln!(
        peer,
        r#"{{"id":"{id}","result":{{"userAgent":"fixture","codexHome":"/fixture"}}}}"#
    )
    .unwrap();
    assert!(matches!(s.poll().as_slice(), [Notice::Ready(_)]));
    one(&peer, "initialized");
    let p = Permit {
        id: "exec".into(),
        account: "acct".into(),
        profile: "prof".into(),
        thread: "A".into(),
        scope: Scope::Execute {
            turn: "attempt".into(),
        },
        expires: 10,
        revision: 1,
    };
    s.gate_mut().issue(&p);
    assert!(s.start_turn(&p, &payload()).is_err());
    assert!(s.unknown_attempts().contains("attempt"));
    assert!(s.start_turn(&p, &payload()).is_err());
    let mut written = Vec::new();
    std::io::Read::read_to_end(&mut peer, &mut written).unwrap();
    assert_eq!(written.len(), 5);
}

#[test]
fn lookup_cannot_switch_from_thread_read_to_turn_list_when_ack_arrives() {
    let (mut s, peer) = open();
    let (_, start_id) = start(&mut s, &peer);
    let q = query(&mut s, "check", "A");
    let read_id = s.reconcile(&q).unwrap();
    one(&peer, "thread/read");
    let accepted = r#"{"turn":{"id":"ta","status":"inProgress"}}"#;
    assert!(matches!(
        reply(&mut s, &peer, &start_id, accepted).as_slice(),
        [Notice::Response { .. }]
    ));
    let unrelated = r#"{"data":[{"id":"ta","status":"completed"}]}"#;
    assert!(matches!(
        reply(&mut s, &peer, &read_id, unrelated).as_slice(),
        [Notice::Rejected(_)]
    ));
    assert!(s.unknown_attempts().contains("attempt"));
    let mut peer = peer;
    writeln!(peer,r#"{{"method":"turn/completed","params":{{"threadId":"A","turn":{{"id":"ta","status":"completed"}}}}}}"#).unwrap();
    assert!(matches!(s.poll().as_slice(), [Notice::Response { .. }]));
    assert!(s.unknown_attempts().is_empty());
    assert!(sent(&peer).is_empty());
}
