use super::*;

pub(super) fn permission() -> Value {
    json!({"jsonrpc":"2.0","id":17,"method":"session/request_permission","params":{"sessionId":ROOT,"toolCall":{"toolCallId":"call"},"options":[{"optionId":"no","kind":"reject_once"},{"optionId":"yes","kind":"allow_once"}]}})
}

fn child_permission() -> Value {
    let mut frame = permission();
    frame["params"]["toolCall"] = json!({"toolCallId":"ses_child:call","_meta":child()});
    frame
}

#[test]
fn child_permission_requires_child_target_and_original_ticket_once() {
    let s = scope("opencode");
    let mut c = live(&s);
    let frame = raw(child_permission());
    let n = c.receive(&s, &frame).unwrap();
    assert_eq!(n.parent.as_deref(), Some(ROOT));
    assert_eq!(n.session.as_deref(), Some("ses_child"));
    let Event::Permission(ticket) = n.event else {
        panic!()
    };
    assert_eq!(c.receive(&s, &frame), Err(Error::Duplicate));
    assert_eq!(c.reject(&s, ROOT, &ticket), Err(Error::Mismatch));
    assert_eq!(c.sent().len(), 2);
    c.reject(&s, "ses_child", &ticket).unwrap();
    assert_eq!(
        c.sent()[2],
        json!({"jsonrpc":"2.0","id":17,"result":{"outcome":{"outcome":"selected","optionId":"no"}}})
    );
    assert_eq!(c.reject(&s, "ses_child", &ticket), Err(Error::Duplicate));
    assert_eq!(c.sent().len(), 3);
}

#[test]
fn same_number_with_untrusted_child_identity_fences_both_arrival_orders() {
    let s = scope("opencode");
    let valid = raw(child_permission());
    for bad in [
        json!({"toolCallId":"ses_child:call"}),
        json!({"toolCallId":"ses_child:call","_meta":{"opencode/child-session":{"id":"ses_child","parentID":"bad","depth":1}}}),
        json!({"toolCallId":"ses_child:call","_meta":{"opencode/child-session":{"id":"other","parentID":ROOT,"depth":1}}}),
        json!({"toolCallId":"call","_meta":child()}),
    ] {
        let mut invalid = permission();
        invalid["params"]["toolCall"] = bad;
        let invalid = raw(invalid);
        let mut c = live(&s);
        assert!(c.receive(&s, &invalid).is_err());
        assert!(c.receive(&s, &valid).is_err());
        assert_eq!(c.sent().len(), 2);
        let mut c = live(&s);
        let Event::Permission(ticket) = c.receive(&s, &valid).unwrap().event else {
            panic!()
        };
        assert!(c.receive(&s, &invalid).is_err());
        assert!(c.reject(&s, "ses_child", &ticket).is_err());
        assert_eq!(c.sent().len(), 2);
    }
}

#[test]
fn child_notifications_never_fall_into_the_parent() {
    let s = scope("opencode");
    let mut c = live(&s);
    let mut v =
        update(json!({"sessionUpdate":"tool_call","toolCallId":"ses_child:one","_meta":child()}));
    let good = c.receive(&s, &raw(v.clone())).unwrap();
    assert_eq!(good.session.as_deref(), Some("ses_child"));
    assert_eq!(good.parent.as_deref(), Some(ROOT));
    for bad in ["call", "another:call", "ses_child:", "ses_child:sub:call"] {
        v["params"]["update"]["toolCallId"] = json!(bad);
        assert!(c.receive(&s, &raw(v.clone())).is_err());
    }
    for body in [
        json!({"sessionUpdate":"tool_call_update","toolCallId":"ses_child:call"}),
        json!({"sessionUpdate":"agent_message_chunk","_meta":{"opencode/child-session":{"id":"child","parentID":ROOT,"depth":2}}}),
        json!({"sessionUpdate":"agent_message_chunk","_meta":{"opencode/child-session":null}}),
    ] {
        assert!(c.receive(&s, &raw(update(body))).is_err());
    }
    let mut other = update(json!({"sessionUpdate":"agent_message_chunk","_meta":child()}));
    other["params"]["sessionId"] = json!("other");
    assert!(c.receive(&s, &raw(other)).is_err());
    assert_eq!(c.sent().len(), 2);
}

#[test]
fn cancellation_has_no_wire_authority_and_late_decisions_do_not_cross_connections() {
    let s = scope("opencode");
    let mut next = s.clone();
    next.connection += 1;
    let mut c = live(&s);
    let frame = raw(permission());
    let Event::Permission(old) = c.receive(&s, &frame).unwrap().event else {
        panic!()
    };
    assert_eq!(c.cancel(&next, ROOT), Err(Error::Origin));
    assert_eq!(c.cancel(&s, "other"), Err(Error::Mismatch));
    assert_eq!(c.cancel(&s, ROOT), Err(Error::Unsupported));
    assert_eq!(c.sent().len(), 2);
    assert_eq!(c.disconnect(), Error::Unknown);
    assert_eq!(c.receive(&s, &frame), Err(Error::Unknown));
    assert_eq!(c.reject(&s, ROOT, &old), Err(Error::Unknown));
    assert!(c.models(&s, CWD).is_none());
    assert_eq!(c.sent().len(), 2);
    let mut restarted = live(&next);
    let Event::Permission(fresh) = restarted.receive(&next, &frame).unwrap().event else {
        panic!()
    };
    assert_eq!(restarted.receive(&s, &frame), Err(Error::Origin));
    assert!(restarted.reject(&s, ROOT, &old).is_err());
    assert_eq!(restarted.sent().len(), 2);
    restarted.reject(&next, ROOT, &fresh).unwrap();
}

#[test]
fn markers_in_a_sibling_or_on_the_envelope_cannot_change_parent_ownership() {
    let s = scope("opencode");
    let mut c = live(&s);
    let mut v = update(
        json!({"sessionUpdate":"config_option_update","configOptions":config("mock/child")}),
    );
    v["params"]["toolCall"] = json!({"_meta":child()});
    assert_eq!(c.receive(&s, &raw(v)), Err(Error::Mismatch));
    assert_eq!(c.models(&s, CWD).unwrap().selected, "mock/one");
    for slot in ["_meta", "update"] {
        let mut v = permission();
        v["params"][slot] = if slot == "_meta" {
            child()
        } else {
            json!({"_meta":child()})
        };
        assert_eq!(c.receive(&s, &raw(v)), Err(Error::Mismatch));
    }
    assert!(c.receive(&s, &raw(permission())).is_err());
    assert_eq!(c.sent().len(), 2);
}

#[test]
fn stale_instances_and_wrong_sessions_cannot_deliver_retry_or_request() {
    let s = scope("opencode");
    let mut c = live(&s);
    let mut old = s.clone();
    old.generation += 1;
    let mut foreign = permission();
    foreign["params"]["sessionId"] = json!("foreign");
    assert_eq!(c.receive(&s, &raw(foreign)), Err(Error::Mismatch));
    let mut current = permission();
    current["id"] = json!("17");
    let Event::Permission(ticket) = c.receive(&s, &raw(current.clone())).unwrap().event else {
        panic!()
    };
    current["params"]["toolCall"]["toolCallId"] = json!("other:call");
    assert_eq!(c.receive(&old, &raw(current)), Err(Error::Origin));
    let signal =
        update(json!({"sessionUpdate":"session_info_update","_meta":{"opencode/retry":null}}));
    assert_eq!(c.receive(&old, &raw(signal)), Err(Error::Origin));
    c.reject(&s, ROOT, &ticket).unwrap();
    assert_eq!(c.sent()[2]["id"], "17");
}
