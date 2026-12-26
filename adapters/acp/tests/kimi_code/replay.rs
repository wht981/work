use super::*;

fn message(text: &str) -> Value {
    update(json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}))
}

const OLD: &str = "0.0.0-fixture.1";
const NEW: &str = "0.0.0-fixture.2";

fn watching(s: &Scope, version: &str) -> Kimi {
    let mut k = Kimi::start(grant(s, Open::New), version, || MockPipe::new(s.clone())).unwrap();
    let mut init = hello();
    init["result"]["agentInfo"]["version"] = json!(version);
    if version == OLD {
        init["result"]["agentCapabilities"] = json!({});
    }
    receive(&mut k, s, init).unwrap();
    k.open().unwrap();
    assert!(k.compatibility().is_none());
    receive(&mut k, s, reply(2, json!({"sessionId": SESSION}))).unwrap();
    k.watch_prompt(s, SESSION, json!(3)).unwrap();
    k
}

fn end() -> Value {
    reply(3, json!({"stopReason":"end_turn"}))
}

#[derive(Default)]
struct Trace {
    text: String,
    ends: usize,
}

impl Trace {
    fn read(&mut self, k: &mut Kimi, s: &Scope, frame: Value) -> Result<Signal, Error> {
        let bytes = serde_json::to_vec(&frame).unwrap();
        let observation = k.receive_with_text(s, &bytes, |delta| {
            assert_eq!(delta.scope, s);
            assert_eq!(delta.session, SESSION);
            assert_eq!(
                delta.message_id,
                frame["params"]["update"]["messageId"].as_str()
            );
            self.text.push_str(delta.text);
        })?;
        assert_eq!(&observation.scope, s);
        assert_eq!(observation.session.as_deref(), Some(SESSION));
        if let Signal::Prompt { request, stop } = &observation.signal {
            assert_eq!(request, &json!(3));
            assert_eq!(stop, &Stop::Ended);
            self.ends += 1;
        }
        Ok(observation.signal)
    }
}

#[test]
fn conflicting_session_in_message_cannot_expose_foreign_text() {
    let s = scope();
    let mut k = ready(&s);
    let mut mixed = message("other session");
    mixed["params"]["update"]["_meta"] = json!({"session_id":"another"});
    assert_eq!(receive(&mut k, &s, mixed.clone()), Err(Error::Mismatch));
    let mut trace = Trace::default();
    assert_eq!(trace.read(&mut k, &s, mixed), Err(Error::Mismatch));
    assert!(trace.text.is_empty());
}

#[test]
fn interleaved_versions_isolate_text_end_and_one_denial_with_identical_ids() {
    // A3 shared.jsonl semantics on the new connection, plus a replay of request 7.
    let a = scope();
    let mut b = a.clone();
    b.connection += 1;
    let (mut new, mut old) = (watching(&a, NEW), watching(&b, OLD));
    let (mut left, mut right) = (Trace::default(), Trace::default());
    left.read(&mut new, &a, message("甲🌱")).unwrap();
    right.read(&mut old, &b, message("乙")).unwrap();
    assert_eq!(
        left.read(&mut new, &b, message("wrong")),
        Err(Error::Origin)
    );
    left.read(&mut new, &a, tool()).unwrap();
    let Signal::Acp(Event::Permission(ticket)) = left.read(&mut new, &a, approval(7)).unwrap()
    else {
        panic!("missing reject option");
    };
    assert_eq!(left.read(&mut new, &a, approval(7)), Err(Error::Duplicate));
    assert!(old.reject(&ticket).is_err());
    new.reject(&ticket).unwrap();
    assert!(new.reject(&ticket).is_err());
    assert_eq!(left.read(&mut new, &a, approval(7)), Err(Error::Duplicate));

    right.read(&mut old, &b, message(" 二")).unwrap();
    assert_eq!(right.read(&mut old, &a, end()), Err(Error::Origin));
    left.read(&mut new, &a, end()).unwrap();
    assert_eq!((left.ends, right.ends), (1, 0));
    right
        .read(
            &mut old,
            &b,
            reply(3, json!({"sessionId":SESSION,"stopReason":"end_turn"})),
        )
        .unwrap();
    assert!(left.read(&mut new, &a, end()).is_err());
    assert!(right.read(&mut old, &b, end()).is_err());
    assert_eq!((left.ends, right.ends), (1, 1));
    assert_eq!((left.text.as_str(), right.text.as_str()), ("甲🌱", "乙 二"));
    assert_eq!(
        &new.sent()[2..],
        &[reply(
            7,
            json!({"outcome":{"outcome":"selected","optionId":"deny"}})
        )]
    );
    assert_eq!(old.sent().len(), 2);
}

#[test]
fn missing_end_then_foreign_same_id_keeps_unknown_and_never_resends() {
    let s = scope();
    let mut k = watching(&s, NEW);
    let mut trace = Trace::default();
    let before = k.sent().to_vec();
    trace.read(&mut k, &s, message("end_turn")).unwrap();
    trace
        .read(
            &mut k,
            &s,
            update(
                json!({"sessionUpdate":"config_option_update","configOptions":options("selected")}),
            ),
        )
        .unwrap();
    assert_eq!(k.models().unwrap().selected, "selected");
    let completed = update(json!({
        "sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"completed",
        "rawOutput":"end_turn"
    }));
    trace.read(&mut k, &s, completed).unwrap();
    assert_eq!(trace.text, "end_turn");
    for coordinate in 0..4 {
        let mut other = s.clone();
        match coordinate {
            0 => other.client = "opencode".into(),
            1 => other.connection += 1,
            2 => other.generation += 1,
            _ => other.profile = "other".into(),
        }
        assert_eq!(trace.read(&mut k, &other, end()), Err(Error::Origin));
    }
    assert_eq!(k.disconnect(), Error::Unknown);
    assert!(k.compatibility().is_none());
    assert_eq!(trace.read(&mut k, &s, end()), Err(Error::Unknown));
    assert_eq!(trace.ends, 0);
    assert_eq!(k.sent(), before);
}

#[test]
fn negotiated_options_are_local_and_unknown_stop_is_not_success() {
    let s = scope();
    let mut other = s.clone();
    other.profile = "isolated-home-b".into();
    let mut old = watching(&other, OLD);
    let mut new = watching(&s, NEW);
    let legacy = old.compatibility().unwrap();
    assert_eq!((legacy.version, legacy.load_session), (OLD, false));
    assert!(legacy.models.is_none());

    let mut grouped = options("blue");
    grouped[0]["options"] =
        json!([{"group":"local","options":[{"value":"blue"},{"value":"green"}]}]);
    let config =
        |opts: Value| update(json!({"sessionUpdate":"config_option_update","configOptions":opts}));
    assert_eq!(
        receive(&mut new, &s, config(grouped)),
        Ok(Signal::Session(Update::Config))
    );
    let now = new.compatibility().unwrap();
    assert_eq!((now.scope, now.session), (&s, SESSION));
    assert_eq!((now.version, now.load_session), (NEW, true));
    let models = now.models.unwrap();
    assert_eq!(models.selected, "blue");
    assert_eq!(models.values, ["blue", "green"]);
    assert!(old.models().is_none());

    let mut future = options("green");
    future[0]["type"] = json!("future_select");
    assert_eq!(
        receive(&mut new, &s, config(future)),
        Ok(Signal::Session(Update::Config))
    );
    assert!(new.compatibility().unwrap().models.is_none());
    assert_eq!(
        receive(&mut new, &s, reply(3, json!({"stopReason":"future_end"}))),
        Ok(Signal::Prompt {
            request: json!(3),
            stop: Stop::Unknown
        })
    );
    assert!(receive(&mut new, &s, end()).is_err());
    assert_eq!(
        receive(&mut old, &other, end()),
        Ok(Signal::Prompt {
            request: json!(3),
            stop: Stop::Ended
        })
    );
    assert_eq!((new.sent().len(), old.sent().len()), (2, 2));
}

#[test]
fn replay_thoughts_and_unknown_content_never_emit_text() {
    let s = scope();
    let mut k = start(
        &s,
        Open::Load {
            session: SESSION.into(),
        },
    );
    receive(&mut k, &s, hello()).unwrap();
    k.open().unwrap();
    let mut trace = Trace::default();
    assert!(matches!(
        trace.read(&mut k, &s, message("history")),
        Ok(Signal::Acp(Event::Replay { .. }))
    ));
    receive(&mut k, &s, reply(2, json!({}))).unwrap();
    k.watch_prompt(&s, SESSION, json!(3)).unwrap();
    let mut wrong = message("other session");
    wrong["params"]["sessionId"] = json!("other");
    assert_eq!(trace.read(&mut k, &s, wrong), Err(Error::Mismatch));
    let mut broken = message("invalid message");
    broken["params"]["update"]["messageId"] = json!(4);
    assert_eq!(trace.read(&mut k, &s, broken), Err(Error::Malformed));
    for kind in ["agent_thought_chunk", "user_message_chunk", "future_update"] {
        let mut frame = message("hidden");
        frame["params"]["update"]["sessionUpdate"] = json!(kind);
        assert_eq!(
            trace.read(&mut k, &s, frame),
            Ok(Signal::Session(Update::Other(kind.into())))
        );
    }
    for content in [
        json!({"type":"image","text":"image"}),
        json!({"type":"text","text":"restricted","annotations":{"audience":["assistant"]}}),
        json!({"type":"text","text":5}),
        Value::Null,
    ] {
        let mut frame = message("");
        frame["params"]["update"]["content"] = content;
        trace.read(&mut k, &s, frame).unwrap();
    }
    assert!(trace.text.is_empty());
    trace.read(&mut k, &s, end()).unwrap();
    let mut late = message(" 后台\n");
    late["params"]["update"]["messageId"] = json!("m-1");
    assert_eq!(
        trace.read(&mut k, &s, late),
        Ok(Signal::Session(Update::AgentMessage {
            message_id: Some("m-1".into())
        }))
    );
    assert_eq!(trace.text, " 后台\n");
    assert_eq!(trace.ends, 1);
    assert_eq!(k.sent().len(), 2);
}
