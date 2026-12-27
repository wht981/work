//! Independent peer of the injected byte stream. No scripted Message encoder.
mod approval_replay;
mod recovery;
use super::NativeSession;
use crate::{json, Capabilities, Evidence, Gate, Notice, Permit, Scope, SessionError, Value};
use handoff::{Config, Lease, Route};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;

const ASK: &str = include_str!("tests/pending.ndjson");
const STOP: &str = include_str!("tests/stop-b.ndjson");
type Driver = NativeSession<UnixStream>;

fn lease() -> Lease {
    Lease {
        instance: 13,
        generation: 2,
        id: 5,
    }
}

fn pair() -> (UnixStream, UnixStream) {
    let (channel, peer) = UnixStream::pair().unwrap();
    channel.set_nonblocking(true).unwrap();
    peer.set_nonblocking(true).unwrap();
    (channel, peer)
}

fn config() -> Config {
    Config {
        account: "acct".into(),
        profile: "prof".into(),
        launch: "fixture-stdio".into(),
    }
}

fn connect(caps: Capabilities) -> (Driver, UnixStream) {
    let (channel, peer) = pair();
    let s = Driver::new(
        channel,
        Gate::at(8),
        &lease(),
        1,
        &config(),
        "/fixture",
        caps,
    )
    .unwrap();
    (s, peer)
}

fn sent(mut peer: &UnixStream) -> Vec<Value> {
    let mut bytes = Vec::new();
    if let Err(e) = peer.read_to_end(&mut bytes) {
        assert_eq!(e.kind(), ErrorKind::WouldBlock);
    }
    assert!(bytes.is_empty() || bytes.ends_with(b"\n"));
    std::str::from_utf8(&bytes)
        .unwrap()
        .lines()
        .map(|s| json::parse(s).unwrap())
        .collect()
}

fn one(peer: &UnixStream, method: &str) -> Value {
    let frames = sent(peer);
    assert_eq!(frames.len(), 1, "{frames:?}");
    let frame = &frames[0];
    assert_eq!(frame.get("method"), Some(&method.into()));
    frame.get("params").cloned().unwrap_or(Value::Null)
}

fn reply(s: &mut Driver, mut peer: &UnixStream, id: &str, result: &str) -> Vec<Notice> {
    writeln!(peer, r#"{{"id":"{id}","result":{result}}}"#).unwrap();
    s.poll()
}

fn ready(s: &mut Driver, peer: &UnixStream) {
    let id = s.handshake().unwrap();
    assert!(s.handshake().is_err());
    assert_eq!(one(peer, "initialize").keys(), ["clientInfo"]);
    let n = reply(
        s,
        peer,
        &id,
        r#"{"userAgent":"fixture","codexHome":"/fixture"}"#,
    );
    assert!(
        matches!(n.as_slice(), [Notice::Ready(c)] if c.evidence == Evidence::Simulated),
        "{n:?}"
    );
    assert_eq!(
        sent(peer),
        [Value::from(vec![("method", "initialized".into())])]
    );
}

fn open() -> (Driver, UnixStream) {
    let (mut s, peer) = connect(Capabilities::simulated("fixture"));
    ready(&mut s, &peer);
    (s, peer)
}

fn permit(s: &mut Driver, id: &str, thread: &str, scope: Scope) -> Permit {
    let p = Permit {
        id: id.into(),
        account: "acct".into(),
        profile: "prof".into(),
        thread: thread.into(),
        scope,
        revision: 1,
        expires: 10,
    };
    s.gate_mut().issue(&p);
    p
}

fn pending(s: &mut Driver, mut peer: &UnixStream) -> (Route, Route) {
    for (thread, turn) in [("A", "ta"), ("B", "tb")] {
        s.watch_turn(&lease(), s.connection_epoch(), thread, turn)
            .unwrap();
    }
    peer.write_all(ASK.as_bytes()).unwrap();
    let notices = s.poll();
    let [Notice::ApprovalRequested(a), Notice::ApprovalRequested(b)] = notices.as_slice() else {
        panic!("{notices:?}");
    };
    assert_eq!(a.approval, b.approval);
    assert_eq!(a.item, b.item);
    (a.clone(), b.clone())
}

fn answer(s: &mut Driver, id: &str, thread: &str) -> Permit {
    permit(
        s,
        id,
        thread,
        Scope::Answer {
            approval: "same".into(),
        },
    )
}

#[test]
fn one_split_history_read_never_subscribes_resumes_or_starts() {
    let (mut s, mut peer) = connect(Capabilities::simulated("fixture"));
    let p = permit(&mut s, "read", "A", Scope::ReadHistory);
    assert_eq!(s.read_history(&p), Err(SessionError::NotHandshaken));
    assert!(sent(&peer).is_empty());
    ready(&mut s, &peer);
    let id = s.read_history(&p).unwrap();
    assert_eq!(
        one(&peer, "thread/read"),
        Value::from(vec![("threadId", "A".into())])
    );
    let frame = format!(
        r#"{{"id":"{id}","result":{{"thread":{{"id":"A","preview":"片段","path":"private","turns":[]}}}}}}"#
    );
    let (head, tail) = frame.as_bytes().split_at(frame.find('片').unwrap() + 1);
    peer.write_all(head).unwrap();
    assert!(s.poll().is_empty());
    peer.write_all(tail).unwrap();
    peer.write_all(b"\n").unwrap();
    let notices = s.poll();
    assert!(
        matches!(notices.as_slice(), [Notice::Response { result, .. }]
        if result == &Value::from(vec![("threadId","A".into()), ("preview","片段".into())]))
    );
    peer.write_all(ASK.as_bytes()).unwrap();
    assert!(matches!(
        s.poll().as_slice(),
        [Notice::Rejected(_), Notice::Rejected(_)]
    ));
    assert!(sent(&peer).is_empty());
}

#[test]
fn same_approval_stop_b_retains_original_a_and_typed_request_id() {
    let (mut s, mut peer) = open();
    let (a, b) = pending(&mut s, &peer);
    let pa = answer(&mut s, "approve-a", "A");
    let pb = answer(&mut s, "approve-b", "B");
    assert!(s.decline(&pa, &b).is_err());
    let mut wrong = a.clone();
    wrong.turn = b.turn.clone();
    assert!(s.decline(&pa, &wrong).is_err());
    for (i, (thread, turn)) in [("A", "tb"), ("B", "ta"), ("B", " ")]
        .into_iter()
        .enumerate()
    {
        let p = permit(
            &mut s,
            &format!("bad-{i}"),
            thread,
            Scope::Interrupt { turn: turn.into() },
        );
        assert!(s.interrupt(&p).is_err());
    }
    assert!(sent(&peer).is_empty());
    let stop = permit(&mut s, "stop", "B", Scope::Interrupt { turn: "tb".into() });
    assert_eq!(s.interrupt(&stop).unwrap(), "1-2");
    assert!(s.interrupt(&stop).is_err());
    assert_eq!(
        one(&peer, "turn/interrupt"),
        Value::from(vec![("threadId", "B".into()), ("turnId", "tb".into())])
    );
    peer.write_all(STOP.as_bytes()).unwrap();
    assert!(
        matches!(s.poll().as_slice(), [Notice::Response {result: Value::Obj(ack),..},
        Notice::ApprovalResolved(r), Notice::Response {result,..}]
        if ack.is_empty() && r == &b && result.get("status") == Some(&"interrupted".into()))
    );
    assert!(s.decline(&pb, &b).is_err());
    s.decline(&pa, &a).unwrap();
    assert!(s.decline(&pa, &a).is_err());
    assert_eq!(
        sent(&peer),
        [json::parse(r#"{"id":7,"result":{"decision":"decline"}}"#).unwrap()]
    );
}

#[test]
fn fresh_stream_reusing_ids_refuses_old_route_permit_and_partial_bytes() {
    let (mut s, mut old) = open();
    let (_, b) = pending(&mut s, &old);
    let old_permit = answer(&mut s, "old", "B");
    old.write_all(b"{\"method\":").unwrap();
    assert!(s.poll().is_empty());
    let (channel, peer) = pair();
    s.reconnect(channel, &lease(), 2).unwrap();
    assert!(sent(&old).is_empty() && sent(&peer).is_empty());
    assert!(s.reconnect(pair().0, &lease(), 1).is_err());
    ready(&mut s, &peer);
    let (_, new_b) = pending(&mut s, &peer);
    let fresh = answer(&mut s, "fresh", "B");
    assert!(s.decline(&old_permit, &new_b).is_err());
    assert!(s.decline(&fresh, &b).is_err());
    assert!(sent(&old).is_empty() && sent(&peer).is_empty());
    s.decline(&fresh, &new_b).unwrap();
    assert_eq!(
        sent(&peer),
        [json::parse(r#"{"id":"7","result":{"decision":"decline"}}"#).unwrap()]
    );
}

#[test]
fn earlier_resolution_reserves_only_the_original_server_request() {
    let (mut s, mut peer) = open();
    for (thread, turn) in [("A", "ta"), ("B", "tb")] {
        s.watch_turn(&lease(), 1, thread, turn).unwrap();
    }
    writeln!(
        peer,
        r#"{{"method":"serverRequest/resolved","params":{{"threadId":"A","requestId":7}}}}"#
    )
    .unwrap();
    assert!(matches!(s.poll().as_slice(), [Notice::Rejected(_)]));
    peer.write_all(ASK.as_bytes()).unwrap();
    assert!(
        matches!(s.poll().as_slice(),[Notice::Rejected(_), Notice::ApprovalRequested(r)] if r.thread=="B")
    );
    assert!(sent(&peer).is_empty());
}

#[test]
fn terminal_turn_is_fenced_even_if_the_resolution_frame_is_lost() {
    let (mut s, mut peer) = open();
    let (a, b) = pending(&mut s, &peer);
    let pa = answer(&mut s, "a", "A");
    let pb = answer(&mut s, "b", "B");
    writeln!(peer, "{}", STOP.lines().last().unwrap()).unwrap();
    assert!(matches!(s.poll().as_slice(), [Notice::Response { .. }]));
    assert!(s.watch_turn(&lease(), 1, "B", "tb").is_err());
    assert!(s.decline(&pb, &b).is_err());
    s.decline(&pa, &a).unwrap();
    assert_eq!(
        sent(&peer),
        [json::parse(r#"{"id":7,"result":{"decision":"decline"}}"#).unwrap()]
    );
}

#[test]
fn colliding_server_id_retires_both_routes_even_with_incomplete_second_frame() {
    let (mut s, mut peer) = open();
    let (a, b) = pending(&mut s, &peer);
    let p = answer(&mut s, "a", "A");
    let other = answer(&mut s, "b", "B");
    writeln!(peer, "{}", ASK.lines().next().unwrap()).unwrap();
    assert!(matches!(s.poll().as_slice(), [Notice::Rejected(_)]));
    writeln!(
        peer,
        r#"{{"id":7,"method":"item/commandExecution/requestApproval","params":{{"threadId":"B"}}}}"#
    )
    .unwrap();
    assert!(matches!(s.poll().as_slice(), [Notice::Rejected(_)]));
    assert!(s.decline(&p, &a).is_err());
    assert!(sent(&peer).is_empty());
    s.decline(&other, &b).unwrap();
    assert_eq!(
        sent(&peer),
        [json::parse(r#"{"id":"7","result":{"decision":"decline"}}"#).unwrap()]
    );
}

#[test]
fn two_live_channels_with_identical_numbers_reject_each_others_routes() {
    let (mut left, peer_a) = open();
    let (a, _) = pending(&mut left, &peer_a);
    let (channel, mut peer_b) = pair();
    let mut other = lease();
    other.instance += 1;
    let mut right = Driver::new(
        channel,
        Gate::at(8),
        &other,
        1,
        &config(),
        "/fixture",
        Capabilities::simulated("fixture"),
    )
    .unwrap();
    ready(&mut right, &peer_b);
    right.watch_turn(&other, 1, "A", "ta").unwrap();
    writeln!(peer_b, "{}", ASK.lines().next().unwrap()).unwrap();
    let notices = right.poll();
    let [Notice::ApprovalRequested(other_a)] = notices.as_slice() else {
        panic!("{notices:?}")
    };
    let p = answer(&mut left, "left", "A");
    let q = answer(&mut right, "right", "A");
    assert!(left.decline(&p, other_a).is_err());
    assert!(right.decline(&q, &a).is_err());
    assert!(left.decline(&q, &a).is_err());
    assert!(right.decline(&p, other_a).is_err());
    assert!(sent(&peer_a).is_empty() && sent(&peer_b).is_empty());
    right.decline(&q, other_a).unwrap();
    assert_eq!(
        sent(&peer_b),
        [json::parse(r#"{"id":7,"result":{"decision":"decline"}}"#).unwrap()]
    );
    assert!(sent(&peer_a).is_empty());
}

#[test]
fn unsolicited_resume_blocks_effects_but_keeps_the_exact_read_available() {
    let (mut s, mut peer) = open();
    let (a, _) = pending(&mut s, &peer);
    let p = answer(&mut s, "a", "A");
    writeln!(
        peer,
        r#"{{"method":"thread/resume","params":{{"threadId":"A"}}}}"#
    )
    .unwrap();
    assert!(matches!(s.poll().as_slice(), [Notice::Rejected(_)]));
    assert_eq!(s.decline(&p, &a), Err(SessionError::IsolationUnavailable));
    let read = permit(&mut s, "read", "A", Scope::ReadHistory);
    let id = s.read_history(&read).unwrap();
    one(&peer, "thread/read");
    let wrong = r#"{"thread":{"id":"B","preview":"foreign"}}"#;
    assert!(matches!(
        reply(&mut s, &peer, &id, wrong).as_slice(),
        [Notice::Rejected(_)]
    ));
    assert!(sent(&peer).is_empty());
}
