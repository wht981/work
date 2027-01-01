//! Offline Codex protocol over the same non-blocking Read + Write boundary as the pool.
#[path = "wave_a3/peer.rs"]
mod peer;
use mock_codex::{Notice, Scope, Value};
use peer::{execute, issue, lease, open, payload, Peer};

const ACK: &str = r#"{"turn":{"id":"n","status":"inProgress"}}"#;
const STARTED: &str = r#"{"method":"turn/started","params":{"threadId":"A","turn":{"id":"n","status":"inProgress"}}}"#;
const DELTA: &str = r#"{"method":"item/agentMessage/delta","params":{"threadId":"A","turnId":"n","itemId":"i","delta":" 好 ","extra":"private"}}"#;
const DONE: &str = r#"{"method":"turn/completed","params":{"threadId":"A","turn":{"id":"n","status":"completed"}}}"#;
const ASK: &str = r#"{"method":"item/commandExecution/requestApproval","id":7,"params":{"threadId":"A","turnId":"n","itemId":"cmd"}}"#;

fn event(notice: Notice, thread: &str) -> Value {
    let Notice::Response { id, result } = notice else {
        panic!("missing routed event")
    };
    assert_eq!(id, "n");
    assert_eq!(result.get("threadId"), Some(&thread.into()));
    assert_eq!(result.get("turnId"), Some(&"n".into()));
    result
}

#[test]
fn wave_a3_normal() {
    let (mut s, peer) = open();
    let read = issue(&mut s, "A", "read", Scope::ReadHistory);
    let id = s.read_history_page(&read, None).unwrap();
    peer.sent(&format!(r#"{{"id":"{id}","method":"thread/turns/list","params":{{"threadId":"A","itemsView":"notLoaded","limit":32}}}}"#));
    let Notice::HistoryPage { page, .. } = peer.reply(
        &mut s,
        &id,
        r#"{"threadId":"A","data":[{"id":"previous"}],"nextCursor":"more"}"#,
    ) else {
        panic!()
    };
    assert_eq!(s.history_refs(&read, &page).unwrap(), ["previous"]);
    peer.silent();
    let next = s.read_history_page(&read, Some(&page)).unwrap();
    peer.sent(&format!(r#"{{"id":"{next}","method":"thread/turns/list","params":{{"threadId":"A","itemsView":"notLoaded","limit":32,"cursor":"more"}}}}"#));
    let Notice::HistoryPage { page, .. } = peer.reply(
        &mut s,
        &next,
        r#"{"threadId":"A","data":[],"cursor":"more","nextCursor":null}"#,
    ) else {
        panic!()
    };
    assert!(!s.history_has_more(&read, &page).unwrap());
    peer.silent();

    // Reverse acknowledgements, then reuse the same native turn id on two threads.
    let a = execute(&mut s, "A");
    let b = execute(&mut s, "B");
    let first = peer.start(&mut s, &a);
    let second = peer.start(&mut s, &b);
    for (request, thread) in [(&second, "B"), (&first, "A")] {
        let Notice::Response { id, result } = peer.reply(&mut s, request, ACK) else {
            panic!()
        };
        assert_eq!(&id, request);
        assert_eq!(result.get("threadId"), Some(&thread.into()));
        assert_eq!(result.get("turnId"), Some(&"n".into()));
    }
    let started = event(peer.frame(&mut s, STARTED), "A");
    assert_eq!(started.get("status"), Some(&"inProgress".into()));
    let split = DELTA.find('好').unwrap() + 1;
    peer.push(&DELTA.as_bytes()[..split]);
    assert!(s.poll().is_empty());
    peer.push(&DELTA.as_bytes()[split..]);
    peer.push(format!("\n{DONE}\n").as_bytes());
    let mut batch = s.poll().into_iter();
    let delta = event(batch.next().unwrap(), "A");
    assert_eq!(delta.keys(), ["threadId", "turnId", "itemId", "delta"]);
    assert_eq!(delta.get("itemId"), Some(&"i".into()));
    assert_eq!(delta.get("delta"), Some(&" 好 ".into()));
    let done = event(batch.next().unwrap(), "A");
    assert_eq!(done.get("status"), Some(&"completed".into()));
    assert!(batch.next().is_none());
    assert_eq!(s.unknown_attempts().len(), 1);
    assert!(s.unknown_attempts().contains("attempt-B"));
    event(peer.frame(&mut s, &DONE.replace('A', "B")), "B");
    assert!(s.unknown_attempts().is_empty());
    peer.silent();
}

#[test]
fn wave_a3_reject() {
    let (mut s, peer) = open();
    let read = issue(&mut s, "A", "read", Scope::ReadHistory);
    let id = s.read_history_page(&read, None).unwrap();
    peer.sent(&format!(r#"{{"id":"{id}","method":"thread/turns/list","params":{{"threadId":"A","itemsView":"notLoaded","limit":32}}}}"#));
    let Notice::HistoryPage { page, .. } = peer.reply(
        &mut s,
        &id,
        r#"{"threadId":"A","data":[{"id":"n"}],"nextCursor":"more"}"#,
    ) else {
        panic!()
    };
    for frame in [STARTED, DELTA, DONE, ASK] {
        assert!(matches!(peer.frame(&mut s, frame), Notice::Rejected(_)));
    }
    assert!(s.start_turn(&read, &payload()).is_err());
    let mut forged = read.clone();
    forged.scope = Scope::Execute {
        turn: "forged".into(),
    };
    assert!(s.start_turn(&forged, &payload()).is_err());
    assert!(s.unknown_attempts().is_empty());
    s.gate_mut().revoke("read");
    assert!(s.history_refs(&read, &page).is_err());
    assert!(s.read_history_page(&read, Some(&page)).is_err());
    peer.silent();

    let p = execute(&mut s, "A");
    let start = peer.start(&mut s, &p);
    assert!(matches!(peer.frame(&mut s, STARTED), Notice::Rejected(_)));
    assert!(matches!(
        peer.reply(&mut s, &start, ACK),
        Notice::Response { .. }
    ));
    let wrong = DONE.replace(r#""method""#, r#""threadId":"B","method""#);
    assert!(matches!(peer.frame(&mut s, &wrong), Notice::Rejected(_)));
    assert!(s.unknown_attempts().contains("attempt-A"));
    let ask = ASK.replace(":7,", ":8,");
    let Notice::ApprovalRequested(route) = peer.frame(&mut s, &ask) else {
        panic!()
    };
    assert_eq!(route.lease, lease());
    let decline = issue(
        &mut s,
        "A",
        "decline",
        Scope::Answer {
            approval: "cmd".into(),
        },
    );
    s.decline(&decline, &route).unwrap();
    peer.sent(r#"{"id":8,"result":{"decision":"decline"}}"#);
    for frame in [
        ask.as_str(),
        r#"{"method":"future/unknown","id":9,"params":{}}"#,
        r#"{"method":"future/unknown"}"#,
    ] {
        assert!(matches!(peer.frame(&mut s, frame), Notice::Rejected(_)));
    }
    assert!(s.decline(&decline, &route).is_err());
    peer.eof();
    assert_eq!(s.poll(), [Notice::Disconnected]);
    assert!(s.poll().is_empty());
    assert!(s.start_turn(&p, &payload()).is_err());
    peer.silent();

    let next = Peer::default();
    s.reconnect(next.clone(), &lease(), 2).unwrap();
    next.silent();
    next.ready(&mut s);
    assert!(matches!(next.frame(&mut s, DELTA), Notice::Rejected(_)));
    s.watch_turn(&lease(), 2, "A", "n").unwrap();
    assert!(matches!(next.frame(&mut s, ASK), Notice::Rejected(_)));
    assert!(s.decline(&decline, &route).is_err());
    assert!(s.start_turn(&p, &payload()).is_err());
    assert!(s.unknown_attempts().contains("attempt-A"));
    next.silent();
}

#[test]
fn conflicting_envelope_cannot_claim_or_finish_a_turn() {
    let (mut s, peer) = open();
    let p = execute(&mut s, "A");
    let id = peer.start(&mut s, &p);
    let wrong = format!(r#"{{"id":"{id}","threadId":"B","result":{ACK}}}"#);
    assert!(matches!(peer.frame(&mut s, &wrong), Notice::Rejected(_)));
    assert!(matches!(peer.frame(&mut s, DONE), Notice::Rejected(_)));
    assert!(s.unknown_attempts().contains("attempt-A"));
    peer.silent();
}

#[test]
fn mismatched_or_late_activity_is_never_projected() {
    let (mut s, peer) = open();
    let p = execute(&mut s, "A");
    let id = peer.start(&mut s, &p);
    assert!(matches!(
        peer.reply(&mut s, &id, ACK),
        Notice::Response { .. }
    ));
    for wrong in [
        DELTA.replace(r#""A""#, r#""B""#),
        DELTA.replace(r#""n""#, r#""old""#),
        DELTA.replace(r#""i""#, r#""""#),
        DELTA.replace(r#""extra""#, r#""accountId""#),
        DELTA.replace(r#""extra""#, r#""turn":{"id":"other"},"extra""#),
        DONE.replace(r#""method""#, r#""threadId":"B","method""#),
        DONE.replace(r#""status""#, r#""turnId":"old","status""#),
    ] {
        assert!(matches!(peer.frame(&mut s, &wrong), Notice::Rejected(_)));
    }
    assert!(s.unknown_attempts().contains("attempt-A"));
    event(peer.frame(&mut s, DONE), "A");
    for frame in [STARTED, DELTA, DONE] {
        assert!(matches!(peer.frame(&mut s, frame), Notice::Rejected(_)));
    }
    peer.silent();
}

#[test]
fn nested_contradictions_do_not_expose_text_or_settle_the_attempt() {
    let (mut s, peer) = open();
    let p = execute(&mut s, "A");
    let id = peer.start(&mut s, &p);
    assert!(matches!(
        peer.reply(&mut s, &id, ACK),
        Notice::Response { .. }
    ));
    let query = issue(
        &mut s,
        "A",
        "check",
        Scope::Reconcile {
            attempt: "attempt-A".into(),
        },
    );
    let check = s.reconcile(&query).unwrap();
    peer.sent(&format!(r#"{{"id":"{check}","method":"thread/turns/list","params":{{"threadId":"A","itemsView":"notLoaded","limit":1}}}}"#));
    let conflict = r#"{"data":[{"id":"n","turnId":"stale","status":"completed"}]}"#;
    assert!(matches!(
        peer.reply(&mut s, &check, conflict),
        Notice::Rejected(_)
    ));
    assert!(s.unknown_attempts().contains("attempt-A"));
    for hint in [
        r#""thread":{"id":"A","turn":{"id":"old"}}"#,
        r#""turn":{"id":"n","itemId":"elsewhere"}"#,
        r#""turn":{"id":"n","thread":{"id":"B"}}"#,
    ] {
        let wrong = DELTA.replace(r#""extra":"private""#, hint);
        assert!(matches!(peer.frame(&mut s, &wrong), Notice::Rejected(_)));
    }
    event(peer.frame(&mut s, DELTA), "A");
    peer.silent();
}

#[test]
fn ambiguous_hello_does_not_write_initialized() {
    let (mut s, first) = open();
    let next = Peer::default();
    s.reconnect(next.clone(), &lease(), 2).unwrap();
    first.silent();
    let id = s.handshake().unwrap();
    next.expect_initialize(&id);
    let mixed = format!(
        r#"{{"id":"{id}","params":{{}},"result":{{"userAgent":"fixture","codexHome":"/fixture"}}}}"#
    );
    assert!(matches!(next.frame(&mut s, &mixed), Notice::Rejected(_)));
    let read = issue(&mut s, "A", "read", Scope::ReadHistory);
    assert!(s.read_history_page(&read, None).is_err());
    next.silent();
}

#[test]
fn conflicting_approval_envelope_never_creates_an_answerable_request() {
    let (mut s, peer) = open();
    s.watch_turn(&lease(), 1, "A", "n").unwrap();
    let wrong = ASK.replace(r#""method""#, r#""threadId":"B","method""#);
    for request in [&wrong, ASK] {
        assert!(matches!(peer.frame(&mut s, request), Notice::Rejected(_)));
    }
    let Notice::ApprovalRequested(route) = peer.frame(&mut s, &ASK.replace(":7,", ":8,")) else {
        panic!()
    };
    let wrong_resolution = r#"{"turnId":"old","method":"serverRequest/resolved","params":{"requestId":8,"threadId":"A"}}"#;
    assert!(matches!(
        peer.frame(&mut s, wrong_resolution),
        Notice::Rejected(_)
    ));
    peer.silent();
    let p = issue(
        &mut s,
        "A",
        "answer",
        Scope::Answer {
            approval: "cmd".into(),
        },
    );
    s.decline(&p, &route).unwrap();
    peer.sent(r#"{"id":8,"result":{"decision":"decline"}}"#);
}

fn resolution(outer: &str, inner: &str) -> String {
    format!(
        r#"{{"requestId":{outer},"method":"serverRequest/resolved","params":{{"threadId":"A","requestId":{inner}}}}}"#
    )
}

#[test]
fn conflicting_resolution_keeps_both_requests_answerable() {
    for other in ["8", r#""7""#] {
        let (mut s, peer) = open();
        s.watch_turn(&lease(), 1, "A", "n").unwrap();
        let second = ASK
            .replace(":7,", &format!(":{other},"))
            .replace("cmd", "other");
        let mut pending = Vec::new();
        for request in [ASK, &second] {
            let Notice::ApprovalRequested(route) = peer.frame(&mut s, request) else {
                panic!()
            };
            let scope = Scope::Answer {
                approval: route.approval.clone(),
            };
            let permit = issue(&mut s, "A", &route.item, scope);
            pending.push((permit, route));
        }
        for mixed in [
            resolution(other, "7"),
            resolution("7", other),
            resolution("null", "7"),
        ] {
            assert!(matches!(peer.frame(&mut s, &mixed), Notice::Rejected(_)));
        }
        peer.silent();
        for ((permit, route), id) in pending.iter().zip(["7", other]) {
            s.decline(permit, route).unwrap();
            peer.sent(&format!(
                r#"{{"id":{id},"result":{{"decision":"decline"}}}}"#
            ));
            assert!(s.decline(permit, route).is_err());
        }
        peer.silent();
    }
}

#[test]
fn conflicting_early_resolution_does_not_reserve_either_typed_id() {
    let (mut s, peer) = open();
    s.watch_turn(&lease(), 1, "A", "n").unwrap();
    let text = r#""7""#;
    assert!(matches!(
        peer.frame(&mut s, &resolution(text, "7")),
        Notice::Rejected(_)
    ));
    for (id, item) in [("7", "numeric"), (text, "string")] {
        let ask = ASK.replace(":7,", &format!(":{id},")).replace("cmd", item);
        let Notice::ApprovalRequested(route) = peer.frame(&mut s, &ask) else {
            panic!()
        };
        let valid = resolution(id, id);
        assert_eq!(peer.frame(&mut s, &valid), Notice::ApprovalResolved(route));
        assert!(matches!(peer.frame(&mut s, &valid), Notice::Rejected(_)));
    }
    peer.silent();
}
