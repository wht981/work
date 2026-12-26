use super::*;

fn pending(action: &str) -> Value {
    let mut event = tool();
    event["params"]["update"]["content"] = json!([{"type":"content","content":{"type":"text","text":format!("Requesting approval to {action}")}}]);
    event
}

#[test]
fn pending_action_conflict_retires_only_the_original_ticket() {
    let s = scope();
    let mut k = ready(&s);
    let first = ticket(&mut k, &s);
    let mut separate = tool();
    separate["params"]["update"]["toolCallId"] = json!("tool-2");
    receive(&mut k, &s, separate).unwrap();
    let mut other = approval(8);
    other["params"]["toolCall"]["toolCallId"] = json!("tool-2");
    let Signal::Acp(Event::Permission(second)) = receive(&mut k, &s, other).unwrap() else {
        panic!()
    };
    receive(&mut k, &s, pending("display fixture version")).unwrap();
    assert!(k.reject(&first).is_err());
    receive(&mut k, &s, pending("list fixture files")).unwrap();
    assert!(receive(&mut k, &s, approval(7)).is_err());
    assert!(k.reject(&first).is_err());
    assert_eq!(k.sent().len(), 2);
    k.reject(&second).unwrap();
    assert_eq!(k.sent()[2]["id"], 8);
}

#[test]
fn pending_evidence_is_checked_before_issue_and_cannot_be_erased_by_a_sparse_replay() {
    let s = scope();
    for (action, matches_original) in [
        ("display fixture version", false),
        ("list fixture files", true),
    ] {
        let body = pending(action);
        let mut k = ready(&s);
        receive(&mut k, &s, tool()).unwrap();
        receive(&mut k, &s, body.clone()).unwrap();
        receive(&mut k, &s, tool()).unwrap();
        let issued = receive(&mut k, &s, approval(7));
        if matches_original {
            let Ok(Signal::Acp(Event::Permission(t))) = issued else {
                panic!()
            };
            receive(&mut k, &s, body).unwrap();
            assert!(receive(&mut k, &s, approval(7)).is_err());
            k.reject(&t).unwrap();
            assert!(k.reject(&t).is_err());
            assert_eq!(k.sent().len(), 3);
        } else {
            assert!(issued.is_err());
            assert_eq!(k.sent().len(), 2);
        }
    }
}

#[test]
fn ambiguous_pending_content_or_new_arguments_revoke_the_original_action() {
    let s = scope();
    for (field, value) in [
        ("content", Value::Null),
        ("content", json!([])),
        ("rawInput", json!({"command":"unverified fixture"})),
    ] {
        let mut k = ready(&s);
        let old = ticket(&mut k, &s);
        let mut body = tool();
        body["params"]["update"][field] = value;
        receive(&mut k, &s, body).unwrap();
        assert!(k.reject(&old).is_err());
        assert_eq!(k.sent().len(), 2);
    }
}

fn busy() -> Value {
    json!({"jsonrpc":"2.0","id":42,"error":{"code":-32603,"data":{"code":"turn.agent_busy"},"message":"synthetic"}})
}

#[test]
fn explicit_prompt_session_conflicts_leave_the_watch_and_tickets_untouched() {
    let s = scope();
    let mut k = ready(&s);
    k.watch_prompt(&s, SESSION, json!(42)).unwrap();
    let t = ticket(&mut k, &s);
    for id in [json!("another"), Value::Null, json!(7), json!("")] {
        let mut wrong = busy();
        wrong["error"]["data"]["sessionId"] = id.clone();
        let mut mixed = busy();
        mixed["sessionId"] = json!(SESSION);
        mixed["error"]["data"]["_meta"] = json!({"session_id":id});
        for frame in [
            reply(42, json!({"sessionId":id,"stopReason":"end_turn"})),
            wrong,
            mixed,
        ] {
            assert_eq!(receive(&mut k, &s, frame), Err(Error::Mismatch));
        }
    }
    assert_eq!(k.sent().len(), 2);
    assert!(k.watch_prompt(&s, SESSION, json!(43)).is_err());
    k.reject(&t).unwrap();
    let correct = reply(42, json!({"sessionId":SESSION,"stopReason":"end_turn"}));
    assert_eq!(
        receive(&mut k, &s, correct),
        Ok(Signal::Prompt {
            request: json!(42),
            stop: Stop::Ended
        })
    );
    assert_eq!(k.sent().len(), 3);
}

#[test]
fn busy_with_matching_session_never_sends_and_foreign_end_cannot_claim_it() {
    let s = scope();
    let mut k = ready(&s);
    k.watch_prompt(&s, SESSION, json!(42)).unwrap();
    let mut valid = busy();
    valid["error"]["data"]["sessionId"] = json!(SESSION);
    assert_eq!(
        receive(&mut k, &s, valid),
        Ok(Signal::Prompt {
            request: json!(42),
            stop: Stop::AgentBusy
        })
    );
    assert!(receive(
        &mut k,
        &s,
        reply(42, json!({"stopReason":"end_turn","sessionId":"another"}))
    )
    .is_err());
    assert_eq!(k.sent().len(), 2);
}
