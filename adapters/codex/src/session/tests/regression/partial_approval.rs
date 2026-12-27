use super::{
    answer_permit, approval_frame, proto, ready, route_of, session, Message, Notice, Scripted,
    Value,
};

fn incomplete() -> Message {
    Message::Request {
        id: "srv-dup".into(),
        method: proto::ITEM_APPROVAL.into(),
        params: Value::from(vec![
            ("threadId", "th-other".into()),
            ("turnId", "turn-2".into()),
            ("approvalId", "ap-1".into()),
        ]),
    }
}

#[test]
fn incomplete_collision_retires_the_original_approval() {
    let mut s = session();
    ready(&mut s);
    let valid = approval_frame("srv-dup", "ap-1", "th-1");
    s.transport_mut().feed(&valid);
    let route = route_of(&s.poll()[0]).clone();
    let permit = answer_permit(s.gate_mut(), "ap-1");
    s.transport_mut().feed(&incomplete());
    assert!(matches!(s.poll().as_slice(), [Notice::Rejected(_)]));
    assert!(s.answer_approval(&permit, &route, "allow").is_err());
    s.transport_mut().feed(&valid);
    assert!(matches!(s.poll().as_slice(), [Notice::Rejected(_)]));
    let fresh = answer_permit(s.gate_mut(), "ap-1");
    assert!(s.answer_approval(&fresh, &route, "deny").is_err());
    assert_eq!(s.transport().written.len(), 1);
}

#[test]
fn incomplete_first_reserves_only_that_id_for_this_connection() {
    let mut s = session();
    ready(&mut s);
    let valid = approval_frame("srv-dup", "ap-1", "th-1");
    s.transport_mut().feed(&incomplete());
    s.transport_mut().feed(&valid);
    assert!(matches!(
        s.poll().as_slice(),
        [Notice::Rejected(_), Notice::Rejected(_)]
    ));
    assert_eq!(s.transport().written.len(), 1);

    // This route was never registered. A new server request can use it.
    s.transport_mut()
        .feed(&approval_frame("srv-new", "ap-1", "th-1"));
    let route = route_of(&s.poll()[0]).clone();
    let permit = answer_permit(s.gate_mut(), "ap-1");
    s.answer_approval(&permit, &route, "deny").unwrap();
    assert_eq!(s.transport().written.len(), 2);

    s.reconnect(Scripted::new()).unwrap();
    ready(&mut s);
    s.transport_mut().feed(&valid);
    let route = route_of(&s.poll()[0]).clone();
    assert!(s.answer_approval(&permit, &route, "allow").is_err());
    assert_eq!(s.transport().written.len(), 1);
    let fresh = answer_permit(s.gate_mut(), "ap-1");
    s.answer_approval(&fresh, &route, "deny").unwrap();
    assert_eq!(s.transport().written.len(), 2);
}

#[test]
fn exact_replay_and_an_unrelated_bad_id_leave_one_answer() {
    let mut s = session();
    ready(&mut s);
    let valid = approval_frame("srv-other", "ap-1", "th-1");
    s.transport_mut().feed(&valid);
    let route = route_of(&s.poll()[0]).clone();
    let permit = answer_permit(s.gate_mut(), "ap-1");
    s.transport_mut().feed(&incomplete());
    s.transport_mut().feed(&valid);
    assert!(matches!(
        s.poll().as_slice(),
        [Notice::Rejected(_), Notice::Rejected(_)]
    ));
    s.answer_approval(&permit, &route, "deny").unwrap();
    assert!(s.answer_approval(&permit, &route, "allow").is_err());
    assert_eq!(s.transport().written.len(), 2);
}

#[test]
fn explicit_foreign_origin_and_blank_turn_never_become_answerable() {
    let mut s = session();
    ready(&mut s);
    for (index, (key, value)) in [
        ("profileId", "elsewhere"),
        ("accountId", "elsewhere"),
        ("turnId", "  "),
    ]
    .into_iter()
    .enumerate()
    {
        let mut frame = approval_frame(&format!("server-{index}"), "ap-1", "th-1");
        let Message::Request {
            params: Value::Obj(ref mut fields),
            ..
        } = frame
        else {
            unreachable!()
        };
        fields.retain(|(name, _)| name != key);
        fields.push((key.into(), value.into()));
        s.transport_mut().feed(&frame);
        assert!(matches!(s.poll().as_slice(), [Notice::Rejected(_)]));
    }
    assert_eq!(s.transport().written.len(), 1);
}
