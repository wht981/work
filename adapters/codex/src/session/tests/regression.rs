use super::{answer_permit, approval_frame, payload, permit, ready, route_of, session};
use crate::{proto, Message, Notice, Permit, Scope, Scripted, Session, Value};

fn pending() -> (Session<Scripted>, String, Permit) {
    let mut s = session();
    ready(&mut s);
    let p = permit(
        s.gate_mut(),
        Scope::Execute {
            turn: "turn-1".into(),
        },
    );
    let attempt = s.start_turn(&p, &payload()).unwrap();
    s.transport_mut().disconnect();
    assert_eq!(s.poll(), vec![Notice::Disconnected]);
    s.reconnect(Scripted::new()).unwrap();
    ready(&mut s);
    assert!(s.unknown_attempts().contains(&attempt));
    (s, attempt, p)
}

#[test]
fn unchanged_revision_cannot_retarget_read() {
    let mut s = session();
    ready(&mut s);
    let mut p = permit(s.gate_mut(), Scope::ReadHistory);
    p.thread = "th-other".into();
    let result = s.read_history(&p, None);
    assert!(
        result.is_err() && s.transport().written.len() == 1,
        "{:?}",
        s.transport().written_messages()
    );
}

#[test]
fn read_permission_cannot_be_substituted_for_execution() {
    let mut s = session();
    ready(&mut s);
    let mut p = permit(s.gate_mut(), Scope::ReadHistory);
    p.scope = Scope::Execute {
        turn: "turn-1".into(),
    };
    let result = s.start_turn(&p, &payload());
    assert!(
        result.is_err() && s.transport().written.len() == 1,
        "{:?}",
        s.transport().written_methods()
    );
}

#[test]
fn unchanged_revision_cannot_extend_expiry() {
    let mut s = session();
    ready(&mut s);
    let mut p = permit(s.gate_mut(), Scope::ReadHistory);
    s.gate_mut().advance(p.expires);
    p.expires += 1;
    let result = s.read_history(&p, None);
    assert!(
        result.is_err() && s.transport().written.len() == 1,
        "{result:?}"
    );
}

#[test]
fn read_rejects_an_explicitly_different_thread() {
    let mut s = session();
    ready(&mut s);
    let p = permit(s.gate_mut(), Scope::ReadHistory);
    let id = s.read_history(&p, None).unwrap();
    s.transport_mut().feed(&Message::Result {
        id,
        result: Value::from(vec![
            ("threadId", "th-other".into()),
            ("turns", Value::Arr(vec![])),
        ]),
    });
    let n = s.poll();
    assert!(matches!(n.as_slice(), [Notice::Rejected(_)]), "{n:?}");
}

#[test]
fn wrong_receipt_cannot_settle_an_unknown_attempt() {
    let (mut s, attempt, _) = pending();
    let q = permit(
        s.gate_mut(),
        Scope::Reconcile {
            attempt: attempt.clone(),
        },
    );
    let id = s.reconcile(&q).unwrap();
    s.transport_mut().feed(&Message::Result {
        id,
        result: Value::from(vec![
            ("requestId", "different-attempt".into()),
            ("receipt", "unrelated".into()),
        ]),
    });
    let n = s.poll();
    assert!(
        s.unknown_attempts().contains(&attempt) && s.receipt(&attempt).is_none(),
        "{n:?}"
    );
    assert!(matches!(n.as_slice(), [Notice::Rejected(_)]));
    let id = s.reconcile(&q).unwrap();
    s.transport_mut().feed(&Message::Result {
        id,
        result: Value::from(vec![
            ("requestId", attempt.clone().into()),
            ("receipt", "original".into()),
        ]),
    });
    assert!(matches!(s.poll().as_slice(), [Notice::Receipt { .. }]));
    assert_eq!(s.receipt(&attempt).map(String::as_str), Some("original"));
    assert_eq!(
        s.transport().written_methods(),
        vec![
            proto::INITIALIZE,
            proto::REQUEST_STATUS,
            proto::REQUEST_STATUS
        ]
    );
}

#[test]
fn conflicting_late_receipt_cannot_replace_the_first() {
    let (mut s, attempt, _) = pending();
    let q = permit(
        s.gate_mut(),
        Scope::Reconcile {
            attempt: attempt.clone(),
        },
    );
    let early = s.reconcile(&q).unwrap();
    let later = s.reconcile(&q).unwrap();
    for (id, receipt) in [(later, "confirmed"), (early, "late-conflict")] {
        s.transport_mut().feed(&Message::Result {
            id,
            result: Value::from(vec![
                ("requestId", attempt.clone().into()),
                ("receipt", receipt.into()),
            ]),
        });
    }
    let n = s.poll();
    assert!(s.unknown_attempts().contains(&attempt));
    assert_eq!(
        s.receipt(&attempt).map(String::as_str),
        Some("confirmed"),
        "{n:?}"
    );
    assert!(matches!(
        n.as_slice(),
        [Notice::Receipt { .. }, Notice::Rejected(_)]
    ));
}

#[test]
fn unknown_attempt_cannot_be_retried_with_the_original_execute_permit() {
    let (mut s, _, p) = pending();
    let result = s.start_turn(&p, &payload());
    assert!(
        result.is_err() && s.transport().written.len() == 1,
        "{:?}",
        s.transport().written_methods()
    );
}

#[test]
fn old_permit_cannot_answer_a_reused_approval_after_reconnect() {
    let mut s = session();
    ready(&mut s);
    s.transport_mut()
        .feed(&approval_frame("srv-old", "ap-1", "th-1"));
    let first = route_of(&s.poll()[0]).clone();
    let old = answer_permit(s.gate_mut(), "ap-1");
    s.reconnect(Scripted::new()).unwrap();
    ready(&mut s);
    s.transport_mut()
        .feed(&approval_frame("srv-new", "ap-1", "th-1"));
    let second = route_of(&s.poll()[0]).clone();
    assert_ne!(first.connection, second.connection);
    assert!(s.answer_approval(&old, &first, "allow").is_err());
    let result = s.answer_approval(&old, &second, "allow");
    assert!(
        result.is_err() && s.transport().written.len() == 1,
        "{:?}",
        s.transport().written_messages()
    );
    let fresh = answer_permit(s.gate_mut(), "ap-1");
    s.answer_approval(&fresh, &second, "deny").unwrap();
}

#[test]
fn approval_bytes_after_disconnect_do_not_create_a_pending_route() {
    let mut s = session();
    ready(&mut s);
    s.transport_mut().disconnect();
    s.transport_mut()
        .feed(&approval_frame("srv-late", "ap-1", "th-1"));
    let notices = s.poll();
    assert!(
        !notices
            .iter()
            .any(|n| matches!(n, Notice::ApprovalRequested(_))),
        "{notices:?}"
    );
}

#[test]
fn same_server_request_must_not_represent_two_independent_decisions() {
    let mut s = session();
    ready(&mut s);
    s.transport_mut()
        .feed(&approval_frame("srv-shared", "ap-1", "th-1"));
    s.transport_mut()
        .feed(&approval_frame("srv-shared", "ap-2", "th-other"));
    let notices = s.poll();
    assert!(
        matches!(
            notices.as_slice(),
            [Notice::ApprovalRequested(_), Notice::Rejected(_)]
        ),
        "{notices:?}"
    );
}

#[test]
fn same_execute_permit_cannot_send_twice() {
    let mut s = session();
    ready(&mut s);
    let p = permit(
        s.gate_mut(),
        Scope::Execute {
            turn: "turn-1".into(),
        },
    );
    s.start_turn(&p, &payload()).unwrap();
    let result = s.start_turn(&p, &payload());
    assert!(
        result.is_err() && s.transport().written.len() == 2,
        "{:?}",
        s.transport().written_methods()
    );
}

#[test]
fn no_approvals_before_hello() {
    let mut s = session();
    s.transport_mut()
        .feed(&approval_frame("srv-1", "ap-1", "th-1"));
    let n = s.poll();
    assert!(matches!(n.as_slice(), [Notice::Rejected(_)]), "{n:?}");
    ready(&mut s);
    s.transport_mut()
        .feed(&approval_frame("srv-1", "ap-1", "th-1"));
    assert!(matches!(
        s.poll().as_slice(),
        [Notice::ApprovalRequested(_)]
    ));
}

#[test]
fn whitespace_receipt_is_not_evidence() {
    let (mut s, attempt, _) = pending();
    let q = permit(
        s.gate_mut(),
        Scope::Reconcile {
            attempt: attempt.clone(),
        },
    );
    let id = s.reconcile(&q).unwrap();
    s.transport_mut().feed(&Message::Result {
        id,
        result: Value::from(vec![
            ("requestId", attempt.clone().into()),
            ("receipt", "   ".into()),
        ]),
    });
    let n = s.poll();
    assert!(
        s.unknown_attempts().contains(&attempt) && s.receipt(&attempt).is_none(),
        "{n:?}"
    );
}

#[test]
fn approval_cannot_be_authorized_before_its_request_arrives() {
    let mut s = session();
    ready(&mut s);
    let stale = answer_permit(s.gate_mut(), "ap-1");
    s.transport_mut()
        .feed(&approval_frame("srv-1", "ap-1", "th-1"));
    let route = route_of(&s.poll()[0]).clone();
    assert!(s.answer_approval(&stale, &route, "allow").is_err());
    assert_eq!(s.transport().written.len(), 1);
    let answer = answer_permit(s.gate_mut(), "ap-1");
    s.answer_approval(&answer, &route, "deny").unwrap();
}

#[test]
fn unique_approval_permission_cannot_follow_the_id_to_another_item() {
    let mut s = session();
    ready(&mut s);
    s.transport_mut()
        .feed(&approval_frame("first", "ap-1", "th-1"));
    let first = route_of(&s.poll()[0]).clone();
    let answer = answer_permit(s.gate_mut(), "ap-1");
    s.transport_mut().feed(&Message::Request {
        id: "second".into(),
        method: proto::ITEM_APPROVAL.into(),
        params: Value::from(vec![
            ("threadId", "th-1".into()),
            ("turnId", "turn-1".into()),
            ("itemId", "item-2".into()),
            ("approvalId", "ap-1".into()),
        ]),
    });
    let second = route_of(&s.poll()[0]).clone();
    assert!(s.answer_approval(&answer, &second, "allow").is_err());
    assert_eq!(s.transport().written.len(), 1);
    s.answer_approval(&answer, &first, "deny").unwrap();
    let next = answer_permit(s.gate_mut(), "ap-1");
    s.answer_approval(&next, &second, "allow").unwrap();
}

#[test]
fn status_cannot_query_a_known_attempt_for_a_different_thread() {
    let (mut s, attempt, _) = pending();
    let mut p = permit(
        s.gate_mut(),
        Scope::Reconcile {
            attempt: attempt.clone(),
        },
    );
    p.thread = "th-other".into();
    p.revision += 1;
    s.gate_mut().issue(&p);
    assert!(s.reconcile(&p).is_err());
    assert!(s.unknown_attempts().contains(&attempt));
    assert_eq!(s.transport().written_methods(), vec![proto::INITIALIZE]);
}

#[test]
fn wrong_turn_result_leaves_the_original_attempt_unknown() {
    let mut s = session();
    ready(&mut s);
    let p = permit(
        s.gate_mut(),
        Scope::Execute {
            turn: "turn-1".into(),
        },
    );
    let id = s.start_turn(&p, &payload()).unwrap();
    s.transport_mut().feed(&Message::Result {
        id: id.clone(),
        result: Value::from(vec![
            ("threadId", "th-1".into()),
            ("turnId", "turn-2".into()),
            ("accepted", true.into()),
        ]),
    });
    assert!(matches!(s.poll().as_slice(), [Notice::Rejected(_)]));
    assert!(s.unknown_attempts().contains(&id));
    assert_eq!(
        s.transport().written_methods(),
        vec![proto::INITIALIZE, proto::TURN_START]
    );
}

#[test]
fn revoked_reads_cannot_deliver_late_content_or_settle_an_attempt() {
    let (mut s, attempt, _) = pending();
    let reader = permit(s.gate_mut(), Scope::ReadHistory);
    let status = permit(
        s.gate_mut(),
        Scope::Reconcile {
            attempt: attempt.clone(),
        },
    );
    let read_id = s.read_history(&reader, None).unwrap();
    let status_id = s.reconcile(&status).unwrap();
    s.gate_mut().revoke(&reader.id);
    s.gate_mut().revoke(&status.id);
    for id in [read_id, status_id] {
        s.transport_mut().feed(&Message::Result {
            id,
            result: Value::from(vec![
                ("threadId", "th-1".into()),
                ("receipt", "late".into()),
            ]),
        });
    }
    assert!(matches!(
        s.poll().as_slice(),
        [Notice::Rejected(_), Notice::Rejected(_)]
    ));
    assert!(s.unknown_attempts().contains(&attempt));
    assert!(s.receipt(&attempt).is_none());
}

#[test]
fn ambiguous_server_id_retires_the_first_route_too() {
    let mut s = session();
    ready(&mut s);
    let frame = approval_frame("srv-dup", "ap-1", "th-1");
    s.transport_mut().feed(&frame);
    let route = route_of(&s.poll()[0]).clone();
    let p = answer_permit(s.gate_mut(), "ap-1");
    s.transport_mut().feed(&frame);
    assert!(matches!(s.poll().as_slice(), [Notice::Rejected(_)]));
    s.transport_mut()
        .feed(&approval_frame("srv-dup", "ap-2", "th-2"));
    assert!(matches!(s.poll().as_slice(), [Notice::Rejected(_)]));
    assert!(s.answer_approval(&p, &route, "allow").is_err());
    assert_eq!(s.transport().written.len(), 1);
}

#[test]
fn receipt_conflict_requires_a_fresh_query() {
    let (mut s, attempt, _) = pending();
    let q = permit(
        s.gate_mut(),
        Scope::Reconcile {
            attempt: attempt.clone(),
        },
    );
    let stale = s.reconcile(&q).unwrap();
    let first = s.reconcile(&q).unwrap();
    let conflict = s.reconcile(&q).unwrap();
    let reply = |id: String, receipt: &str| Message::Result {
        id,
        result: Value::from(vec![
            ("requestId", attempt.clone().into()),
            ("receipt", receipt.into()),
        ]),
    };
    s.transport_mut().feed(&reply(first, "first"));
    s.transport_mut().feed(&reply(conflict, "other"));
    s.transport_mut().feed(&reply(stale, "first"));
    assert!(matches!(
        s.poll().as_slice(),
        [
            Notice::Receipt { .. },
            Notice::Rejected(_),
            Notice::Rejected(_)
        ]
    ));
    assert!(s.unknown_attempts().contains(&attempt));
    assert_eq!(s.receipt(&attempt).map(String::as_str), Some("first"));
    let fresh = s.reconcile(&q).unwrap();
    s.transport_mut().feed(&reply(fresh, "first"));
    assert!(matches!(s.poll().as_slice(), [Notice::Receipt { .. }]));
    assert!(!s.unknown_attempts().contains(&attempt));
    assert!(s
        .transport()
        .written_methods()
        .iter()
        .all(|m| m == proto::INITIALIZE || m == proto::REQUEST_STATUS));
}

#[test]
fn moving_a_gate_to_another_lease_cannot_transfer_write_authority() {
    let mut previous = session();
    ready(&mut previous);
    let frame = approval_frame("srv-equal", "ap-1", "th-1");
    previous.transport_mut().feed(&frame);
    let first = route_of(&previous.poll()[0]).clone();
    let approval = answer_permit(previous.gate_mut(), "ap-1");
    let execute = permit(
        previous.gate_mut(),
        Scope::Execute {
            turn: "turn-1".into(),
        },
    );
    let gate = std::mem::take(previous.gate_mut());
    let mut lease = first.lease.clone();
    lease.generation += 1;
    let mut current = Session::new(Scripted::new(), gate, &lease, "acc", "prof");
    ready(&mut current);
    current.transport_mut().feed(&frame);
    let next = route_of(&current.poll()[0]).clone();
    assert_ne!(first.lease, next.lease);
    assert!(current.answer_approval(&approval, &next, "allow").is_err());
    assert!(current.start_turn(&execute, &payload()).is_err());
    assert_eq!(current.transport().written.len(), 1);
    let fresh = answer_permit(current.gate_mut(), "ap-1");
    current.answer_approval(&fresh, &next, "deny").unwrap();
}

mod partial_approval;
