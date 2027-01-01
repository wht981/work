//! Compiled only as an integration test in an isolated copy of mock-acp.
//! No Core types or local package dependencies cross ADR 0011.
use mock_acp::{
    kimi_code::{Kimi, Signal, Stop},
    opencode::Client,
    transport::Stream,
    Admission, Error, Event, MockPipe, Open, Scope,
};
use serde_json::{json, Value};

fn admission(s: &Scope) -> Admission {
    Admission::Granted {
        scope: s.clone(),
        cwd: "/a8".into(),
        operation: Open::New,
    }
}

fn raw(row: &Value, index: usize) -> Vec<u8> {
    serde_json::to_vec(&row["replies"][index]).unwrap()
}

fn common(s: &Scope, row: &Value, lost: bool) {
    let (mut link, init) = Stream::start(admission(s), || MockPipe::new(s.clone())).unwrap();
    let emitted = init.into_bytes(s).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&emitted).unwrap(),
        row["writes"][0]
    );
    let mut events = Vec::new();
    for index in 0..if lost { 2 } else { 4 } {
        if index == 1 {
            let open = link.open().unwrap().into_bytes(s).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&open).unwrap(),
                row["writes"][1]
            );
        }
        let mut frame = raw(row, index);
        frame.push(b'\n');
        for part in frame.chunks(7) {
            link.feed(s, part, |v| {
                let (delivery, _) = v.unwrap().into_parts();
                assert_eq!(delivery.scope, *s);
                events.push(delivery.event);
            })
            .unwrap();
        }
        if index == 1 {
            assert_eq!(row["writes"][2]["method"], "fixture/observe");
            assert_eq!(row["writes"][2]["run"], row["run"]);
            link.watch_prompt(s, "thread-7", row["writes"][2]["request"].clone())
                .unwrap();
        }
    }
    assert_eq!(
        events[0],
        Event::Initialized {
            load_session: false
        }
    );
    assert_eq!(events[1], Event::Opened);
    if lost {
        assert_eq!(events.len(), 2);
        assert_eq!(link.eof(s), Error::Unknown);
        assert!(link.open().is_err());
    } else {
        assert_eq!(events.len(), 4);
        assert_eq!(
            events[2],
            Event::Live {
                kind: "agent_message_chunk".into()
            }
        );
        assert_eq!(
            events[3],
            Event::Prompt {
                request: json!(3),
                stop_reason: "end_turn".into()
            }
        );
    }
    assert_eq!(link.sent(), &row["writes"].as_array().unwrap()[..2]);
}

fn dialect(s: &Scope, row: &Value, lost: bool) {
    let mut stale = s.clone();
    stale.generation += 1;
    if s.client == "kimi-code" {
        let mut k = Kimi::start(admission(s), "1.0.0", || MockPipe::new(s.clone())).unwrap();
        k.receive(s, &raw(row, 0)).unwrap();
        k.open().unwrap();
        k.receive(s, &raw(row, 1)).unwrap();
        k.watch_prompt(s, "thread-7", json!(3)).unwrap();
        if lost {
            assert_eq!(k.disconnect(), Error::Unknown);
        } else {
            let chunk = raw(row, 2);
            assert_eq!(k.receive(&stale, &chunk), Err(Error::Origin));
            let mut n = 0;
            k.receive_with_text(s, &chunk, |d| {
                n += 1;
                assert_eq!(d.scope, s);
                assert_eq!((d.session, d.text), ("thread-7", "ok"));
            })
            .unwrap();
            assert_eq!(n, 1);
            assert_eq!(
                k.receive(s, &raw(row, 3)).unwrap().signal,
                Signal::Prompt {
                    request: json!(3),
                    stop: Stop::Ended
                }
            );
        }
        assert_eq!(k.sent(), &row["writes"].as_array().unwrap()[..2]);
    } else {
        assert_eq!(s.client, "opencode");
        let mut o = Client::start(admission(s), "/a8", || MockPipe::new(s.clone())).unwrap();
        o.receive(s, &raw(row, 0)).unwrap();
        o.open().unwrap();
        o.receive(s, &raw(row, 1)).unwrap();
        if lost {
            assert_eq!(o.disconnect(), Error::Unknown);
        } else {
            let chunk = raw(row, 2);
            assert_eq!(o.receive(&stale, &chunk), Err(Error::Origin));
            let notice = o.receive(s, &chunk).unwrap();
            assert_eq!(notice.session.as_deref(), Some("thread-7"));
            assert_eq!(
                notice.event,
                Event::Live {
                    kind: "agent_message_chunk".into()
                }
            );
        }
        assert_eq!(o.sent(), &row["writes"].as_array().unwrap()[..2]);
    }
}

fn sample(client: &str, lost: bool) -> (Scope, Value) {
    let rows: Vec<Value> = serde_json::from_str(include_str!("rows.json")).unwrap();
    assert_eq!(rows.len(), 4);
    let row = rows
        .into_iter()
        .find(|r| r["client"] == client && r["lost"] == lost)
        .unwrap();
    let s = Scope {
        client: client.into(),
        account: row["account"].as_str().unwrap().into(),
        profile: row["profile"].as_str().unwrap().into(),
        instance: row["instance"].as_str().unwrap().into(),
        generation: row["poolGeneration"].as_u64().unwrap(),
        connection: 1,
        chat: row["run"].as_str().unwrap().into(),
    };
    (s, row)
}

#[test]
fn pooled_acp_replay() {
    for client in ["opencode", "kimi-code"] {
        for lost in [false, true] {
            let (s, row) = sample(client, lost);
            common(&s, &row, lost);
            dialect(&s, &row, lost);
        }
    }
}
