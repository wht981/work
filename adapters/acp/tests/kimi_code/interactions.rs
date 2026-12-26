use super::*;

#[test]
fn only_original_ticket_can_reject_once_even_after_replay() {
    let s = scope();
    let mut k = ready(&s);
    let t = ticket(&mut k, &s);
    assert_eq!(receive(&mut k, &s, approval(7)), Err(Error::Duplicate));
    let mut forged = t.clone();
    forged.reject_once = "affirm".into();
    assert!(k.reject(&forged).is_err());
    assert_eq!(k.sent().len(), 2);
    k.reject(&t).unwrap();
    assert_eq!(
        k.sent()[2],
        reply(
            7,
            json!({"outcome":{"outcome":"selected","optionId":"deny"}})
        )
    );
    assert!(k.reject(&t).is_err());
    assert!(receive(&mut k, &s, approval(7)).is_err());
    assert_eq!(k.sent().len(), 3);
}

#[test]
fn no_answer_for_forms_fallback_questions_or_unobserved_actions() {
    let s = scope();
    let mut k = ready(&s);
    assert!(receive(&mut k, &s, approval(6)).is_err());
    receive(&mut k, &s, tool()).unwrap();
    let form = json!({"jsonrpc":"2.0","id":7,"method":"elicitation/create","params":{"sessionId":SESSION,"message":"Which file?"}});
    assert_eq!(receive(&mut k, &s, form), Err(Error::Unsupported));
    assert!(receive(&mut k, &s, approval(7)).is_err());
    assert_eq!(k.sent().len(), 2);
    for case in 0..8 {
        let mut question = approval(7);
        let p = &mut question["params"];
        match case {
            0 => p["toolCall"]["title"] = json!("AskUserQuestion"),
            1 => p["toolCall"]["content"][0]["content"]["text"] = json!("Which file?"),
            2 => p["toolCall"]["question"] = json!("Which file?"),
            3 => p["options"][1]["name"] = json!("Use folder A"),
            4 => p["toolCall"]["kind"] = json!("other"),
            5 => p["toolCall"]["content"] = json!([]),
            6 => question["_meta"] = json!({"question":"Which file?"}),
            _ => {
                p["toolCall"]["content"][0]["content"]["text"] =
                    json!(format!("Requesting approval to {}", "x".repeat(4097)))
            }
        }
        let mut k = ready(&s);
        receive(&mut k, &s, tool()).unwrap();
        assert!(
            receive(&mut k, &s, question.clone()).is_err(),
            "question first {case}"
        );
        assert!(receive(&mut k, &s, approval(7)).is_err());
        assert_eq!(k.sent().len(), 2);
        let mut k = ready(&s);
        let t = ticket(&mut k, &s);
        assert!(receive(&mut k, &s, question).is_err());
        assert!(k.reject(&t).is_err(), "question second {case}");
        assert_eq!(k.sent().len(), 2);
    }
}

#[test]
fn wrong_session_changed_options_or_new_id_for_same_tool_retire_ticket() {
    let s = scope();
    for case in 0..3 {
        let mut k = ready(&s);
        let t = ticket(&mut k, &s);
        let mut changed = approval(7);
        match case {
            0 => changed["params"]["sessionId"] = json!("other"),
            1 => {
                changed["params"]["options"][0]["kind"] = json!("reject_once");
                changed["params"]["options"][1]["kind"] = json!("allow_once");
            }
            _ => changed["id"] = json!(8),
        }
        assert!(receive(&mut k, &s, changed).is_err());
        assert!(k.reject(&t).is_err());
        assert_eq!(k.sent().len(), 2);
    }
}

#[test]
fn status_is_never_inferred_from_streamed_text_or_command_output() {
    let s = scope();
    let mut k = ready(&s);
    let t = ticket(&mut k, &s);
    for (status, expected) in [
        ("in_progress", ToolStatus::Running),
        ("completed", ToolStatus::Completed),
        ("failed", ToolStatus::Failed),
        ("future", ToolStatus::Unknown),
    ] {
        let frame = update(
            json!({"sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":status,
            "rawOutput":"tool text says success","content":[{"type":"content","content":{"type":"text","text":"not evidence"}}]}),
        );
        assert_eq!(
            receive(&mut k, &s, frame),
            Ok(Signal::Session(Update::Tool {
                call: "tool-1".into(),
                status: expected
            }))
        );
        assert!(k.reject(&t).is_err());
    }
    receive(&mut k, &s, tool()).unwrap();
    assert!(receive(&mut k, &s, approval(8)).is_err());
    assert_eq!(k.sent().len(), 2);
}

#[test]
fn busy_and_ambiguous_prompt_replies_never_retry() {
    let s = scope();
    let mut old = s.clone();
    old.connection += 1;
    for (code, expected) in [
        ("turn.agent_busy", Stop::AgentBusy),
        ("other", Stop::Unknown),
    ] {
        let mut k = ready(&s);
        assert_eq!(k.watch_prompt(&old, SESSION, json!(7)), Err(Error::Origin));
        assert_eq!(
            k.watch_prompt(&s, "different", json!(7)),
            Err(Error::Mismatch)
        );
        assert!(k.watch_prompt(&s, SESSION, json!(1)).is_err());
        k.watch_prompt(&s, SESSION, json!(7)).unwrap();
        let response = json!({"jsonrpc":"2.0","id":7,"error":{"code":-32603,"message":"turn.agent_busy","data":{"code":code}}});
        assert_eq!(receive(&mut k, &old, response.clone()), Err(Error::Origin));
        assert_eq!(
            receive(&mut k, &s, reply(8, json!({"stopReason":"end_turn"}))),
            Err(Error::Mismatch)
        );
        let mut wrong_type = response.clone();
        wrong_type["id"] = json!("7");
        assert_eq!(receive(&mut k, &s, wrong_type), Err(Error::Mismatch));
        let mut mixed = response.clone();
        mixed["result"] = json!({"stopReason":"end_turn"});
        assert_eq!(receive(&mut k, &s, mixed), Err(Error::Malformed));
        assert_eq!(
            receive(&mut k, &s, response.clone()),
            Ok(Signal::Prompt {
                request: json!(7),
                stop: expected
            })
        );
        assert!(receive(&mut k, &s, response).is_err());
        assert!(k.watch_prompt(&s, SESSION, json!(8)).is_err());
        assert_eq!(k.sent().len(), 2);
    }
}

#[test]
fn disconnect_is_terminal_and_does_not_spend_a_same_id_on_another_connection() {
    let s = scope();
    let mut k = ready(&s);
    k.watch_prompt(&s, SESSION, json!(7)).unwrap();
    let t = ticket(&mut k, &s);
    assert_eq!(k.disconnect(), Error::Unknown);
    assert_eq!(k.reject(&t), Err(Error::Unknown));
    assert_eq!(
        receive(&mut k, &s, reply(7, json!({"stopReason":"end_turn"}))),
        Err(Error::Unknown)
    );
    assert_eq!(k.open(), Err(Error::Unknown));
    assert!(k.models().is_none());
    assert_eq!(k.sent().len(), 2);
    let mut next = s.clone();
    next.generation += 1;
    let mut new = ready(&next);
    let current = ticket(&mut new, &next);
    assert!(new.reject(&t).is_err());
    assert_eq!(new.sent().len(), 2);
    new.reject(&current).unwrap();
}

#[test]
fn same_id_but_different_bash_action_invalidates_the_first_ticket() {
    let s = scope();
    let mut k = ready(&s);
    let t = ticket(&mut k, &s);
    let mut other = approval(7);
    other["params"]["toolCall"]["content"][0]["content"]["text"] =
        json!("Requesting approval to display fixture version");
    assert!(receive(&mut k, &s, other).is_err());
    assert!(k.reject(&t).is_err());
    assert!(receive(&mut k, &s, approval(7)).is_err());
    assert_eq!(k.sent().len(), 2);
}

#[test]
fn ambiguity_does_not_consume_a_different_tool_or_revoke_for_a_foreign_origin() {
    let s = scope();
    let mut k = ready(&s);
    let first = ticket(&mut k, &s);
    let mut event = tool();
    event["params"]["update"]["toolCallId"] = json!("tool-2");
    receive(&mut k, &s, event).unwrap();
    let mut second = approval(8);
    second["params"]["toolCall"]["toolCallId"] = json!("tool-2");
    let Signal::Acp(Event::Permission(t)) = receive(&mut k, &s, second).unwrap() else {
        panic!()
    };
    let mut foreign = s.clone();
    foreign.account = "other".into();
    let mixed = br#"{"jsonrpc":"2.0","id":8,"method":"session/request_permission","params":{},"result":{}}"#;
    assert_eq!(k.receive(&foreign, mixed), Err(Error::Origin));
    let mut form = approval(7);
    form["method"] = json!("elicitation/create");
    assert!(receive(&mut k, &s, form).is_err());
    assert!(k.reject(&first).is_err());
    k.reject(&t).unwrap();
    assert_eq!(k.sent().len(), 3);
    assert_eq!(k.sent()[2]["id"], 8);
}
