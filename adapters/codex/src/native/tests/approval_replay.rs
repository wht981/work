use super::{
    answer, config, json, lease, open, pair, pending, permit, ready, sent, Driver, Notice, Route,
    Scope, SessionError, UnixStream, Write, ASK,
};

const RESOLVED: &str =
    r#"{"method":"serverRequest/resolved","params":{"threadId":"A","requestId":7}}"#;

fn receive(s: &mut Driver, mut peer: &UnixStream, frame: &str) -> Vec<Notice> {
    writeln!(peer, "{frame}").unwrap();
    s.poll()
}

fn resolved() -> (Driver, UnixStream, Route) {
    let (mut s, peer) = open();
    let (a, _) = pending(&mut s, &peer);
    resolve_a(&mut s, &peer, &a);
    (s, peer, a)
}

fn resolve_a(s: &mut Driver, peer: &UnixStream, a: &Route) {
    assert!(matches!(
        receive(s, peer, RESOLVED).as_slice(),
        [Notice::ApprovalResolved(route)] if route == a
    ));
}

fn reconnect(s: &mut Driver, thread: &str, turn: &str) -> UnixStream {
    let (channel, peer) = pair();
    let epoch = s.connection_epoch() + 1;
    s.reconnect(channel, &lease(), epoch).unwrap();
    ready(s, &peer);
    s.watch_turn(&lease(), epoch, thread, turn).unwrap();
    peer
}

#[test]
fn resolved_cannot_be_reopened_or_answered_with_a_fresh_permit() {
    let (mut s, old, mut a) = resolved();
    let frame = ASK.lines().next().unwrap();
    assert!(matches!(
        receive(&mut s, &old, frame).as_slice(),
        [Notice::Rejected(_)]
    ));
    for request in [frame.to_owned(), frame.replace(r#""id":7"#, r#""id":8"#)] {
        let peer = reconnect(&mut s, "A", "ta");
        let events = receive(&mut s, &peer, &request);
        a.connection = s.connection_epoch();
        let fresh = answer(&mut s, &format!("fresh-{}", a.connection), "A");
        let result = s.decline(&fresh, &a);
        let frames = sent(&peer);
        assert!(
            matches!(events.as_slice(), [Notice::Rejected(_)])
                && result.is_err()
                && frames.is_empty(),
            "{events:?} {result:?} {frames:?}"
        );
    }
    assert!(sent(&old).is_empty());
}

#[test]
fn local_decline_is_not_sent_twice_after_reconnect() {
    let (mut s, old) = open();
    let (a, _) = pending(&mut s, &old);
    let p = answer(&mut s, "first", "A");
    s.decline(&p, &a).unwrap();
    assert_eq!(sent(&old).len(), 1);
    let peer = reconnect(&mut s, "A", "ta");
    assert!(matches!(
        receive(&mut s, &peer, ASK.lines().next().unwrap()).as_slice(),
        [Notice::Rejected(_)]
    ));
    assert!(s.decline(&p, &a).is_err());
    assert!(sent(&peer).is_empty());
}

#[test]
fn failed_decision_write_does_not_authorize_a_retry() {
    let (mut s, old) = open();
    let (a, _) = pending(&mut s, &old);
    let p = answer(&mut s, "first", "A");
    drop(old);
    assert_eq!(s.decline(&p, &a), Err(SessionError::NotConnected));
    let peer = reconnect(&mut s, "A", "ta");
    assert!(matches!(
        receive(&mut s, &peer, ASK.lines().next().unwrap()).as_slice(),
        [Notice::Rejected(_)]
    ));
    assert!(sent(&peer).is_empty());
}

#[test]
fn eof_preserves_resolved_item_fallback_but_not_unresolved_grants() {
    let (mut s, mut old) = open();
    s.watch_turn(&lease(), 1, "A", "ta").unwrap();
    s.watch_turn(&lease(), 1, "B", "tb").unwrap();
    let requests = ASK.replacen(r#""approvalId":"same","#, "", 1);
    old.write_all(requests.as_bytes()).unwrap();
    let events = s.poll();
    let [Notice::ApprovalRequested(a), Notice::ApprovalRequested(b)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!(a.approval, a.item);
    let stale = answer(&mut s, "before", "B");
    resolve_a(&mut s, &old, a);
    drop(old);
    assert!(matches!(s.poll().as_slice(), [Notice::Disconnected]));
    let mut peer = reconnect(&mut s, "A", "ta");
    s.watch_turn(&lease(), 2, "B", "tb").unwrap();
    peer.write_all(requests.as_bytes()).unwrap();
    let events = s.poll();
    let [Notice::Rejected(_), Notice::ApprovalRequested(new)] = events.as_slice() else {
        panic!("{events:?}");
    };
    let fresh = answer(&mut s, "after", "B");
    assert!(s.decline(&stale, new).is_err());
    assert!(s.decline(&fresh, b).is_err());
    assert!(sent(&peer).is_empty());
    s.decline(&fresh, new).unwrap();
    assert_eq!(
        sent(&peer),
        [json::parse(r#"{"id":"7","result":{"decision":"decline"}}"#).unwrap()]
    );
}

#[test]
fn rejected_replay_still_reserves_its_rpc_id_on_the_new_connection() {
    let (mut s, _, _) = resolved();
    let peer = reconnect(&mut s, "A", "ta");
    let frame = ASK.lines().next().unwrap();
    for request in [frame.to_owned(), frame.replace("entry", "different")] {
        assert!(matches!(
            receive(&mut s, &peer, &request).as_slice(),
            [Notice::Rejected(_)]
        ));
    }
    assert!(sent(&peer).is_empty());
}

#[test]
fn reused_request_number_is_valid_for_each_distinct_business_approval() {
    let original = ASK.lines().next().unwrap();
    for (thread, turn, frame) in [
        ("A", "ta", original.replace("entry", "new-entry")),
        ("A", "ta", original.replace("same", "other")),
        ("B", "ta", original.replace(r#""A""#, r#""B""#)),
        ("A", "tb", original.replace(r#""ta""#, r#""tb""#)),
    ] {
        let (mut s, old, a) = resolved();
        let peer = reconnect(&mut s, thread, turn);
        let events = receive(&mut s, &peer, &frame);
        let [Notice::ApprovalRequested(new)] = events.as_slice() else {
            panic!("{events:?}");
        };
        let fresh = permit(
            &mut s,
            "fresh",
            thread,
            Scope::Answer {
                approval: new.approval.clone(),
            },
        );
        assert!(s.decline(&fresh, &a).is_err());
        assert!(sent(&old).is_empty() && sent(&peer).is_empty());
        s.decline(&fresh, new).unwrap();
        assert_eq!(
            sent(&peer),
            [json::parse(r#"{"id":7,"result":{"decision":"decline"}}"#).unwrap()]
        );
    }
}

#[test]
fn mismatched_resolution_does_not_close_an_unresolved_request() {
    let (mut s, old) = open();
    let (a, _) = pending(&mut s, &old);
    let wrong = RESOLVED.replace(r#""requestId""#, r#""itemId":"wrong","requestId""#);
    assert!(matches!(
        receive(&mut s, &old, &wrong).as_slice(),
        [Notice::Rejected(_)]
    ));
    let peer = reconnect(&mut s, "A", "ta");
    let events = receive(&mut s, &peer, ASK.lines().next().unwrap());
    let [Notice::ApprovalRequested(new)] = events.as_slice() else {
        panic!("{events:?}");
    };
    let fresh = answer(&mut s, "fresh", "A");
    assert!(s.decline(&fresh, &a).is_err());
    s.decline(&fresh, new).unwrap();
    assert_eq!(sent(&peer).len(), 1);
}

#[test]
fn replacement_generation_has_its_own_approvals_and_requires_new_authority() {
    let (mut s, old) = open();
    let (a, _) = pending(&mut s, &old);
    let stale = answer(&mut s, "stale", "A");
    resolve_a(&mut s, &old, &a);
    s.exited(&lease()).unwrap();
    let mut next = lease();
    next.generation += 1;
    let (channel, peer) = pair();
    s.replace_instance(channel, &next, 1, &config()).unwrap();
    ready(&mut s, &peer);
    s.watch_turn(&next, 1, "A", "ta").unwrap();
    let events = receive(&mut s, &peer, ASK.lines().next().unwrap());
    let [Notice::ApprovalRequested(new)] = events.as_slice() else {
        panic!("{events:?}");
    };
    let fresh = answer(&mut s, "fresh", "A");
    assert!(s.decline(&stale, new).is_err());
    assert!(s.decline(&fresh, &a).is_err());
    assert!(sent(&old).is_empty() && sent(&peer).is_empty());
    s.decline(&fresh, new).unwrap();
    assert_eq!(sent(&peer).len(), 1);
}
