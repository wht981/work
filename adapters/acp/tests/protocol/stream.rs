use super::*;
use mock_acp::transport::{BoundFrame, Outbound, Stream, MAX_FRAME_BYTES};

fn wire(output: Outbound, owner: &Scope) -> Value {
    let bytes = output.into_bytes(owner).unwrap();
    assert!(bytes.ends_with(b"\n"));
    assert_eq!(bytes.iter().filter(|&&b| b == b'\n').count(), 1);
    serde_json::from_slice(&bytes).unwrap()
}

fn line(n: usize) -> &'static [u8] {
    SHARED.split_inclusive('\n').nth(n - 1).unwrap().as_bytes()
}

fn one(link: &mut Stream, owner: &Scope, bytes: &[u8]) -> Result<BoundFrame, Error> {
    let mut item = None;
    link.feed(owner, bytes, |event| assert!(item.replace(event).is_none()))?;
    item.expect("one complete frame")
}

fn live(s: &Scope) -> Stream {
    let (mut link, init) = Stream::start(grant(s, Open::New), || MockPipe::new(s.clone())).unwrap();
    assert_eq!(wire(init, s)["id"], 1);
    assert_eq!(
        one(&mut link, s, line(1)).unwrap().delivery().event,
        Event::Initialized { load_session: true }
    );
    assert_eq!(wire(link.open().unwrap(), s)["method"], "session/new");
    assert_eq!(
        one(&mut link, s, line(2)).unwrap().delivery().event,
        Event::Opened
    );
    link.watch_prompt(s, "thread-7", json!(3)).unwrap();
    link
}

#[test]
fn every_byte_split_including_utf8_delivers_each_bound_frame_once() {
    let s = scope("fixture");
    let tail = [line(3), line(4), line(5), line(6)].concat();
    for split in 0..=tail.len() {
        let mut link = live(&s);
        let mut frames = vec![];
        for chunk in [&tail[..split], &tail[split..]] {
            link.feed(&s, chunk, |f| frames.push(f.unwrap())).unwrap();
        }
        assert_eq!(frames.len(), 4, "split {split}");
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(f.delivery().scope, s);
            assert_eq!(f.delivery().session.as_deref(), Some("thread-7"));
            assert_eq!(
                f.frame(),
                &serde_json::from_slice::<Value>(line(i + 3)).unwrap()
            );
        }
        assert_eq!(
            frames[0].frame()["params"]["update"]["content"]["text"],
            "甲🌱"
        );
        assert!(matches!(frames[2].delivery().event, Event::Permission(_)));
        assert_eq!(
            frames[3].delivery().event,
            Event::Prompt {
                request: json!(3),
                stop_reason: "end_turn".into()
            }
        );
        assert_eq!(link.sent().len(), 2);
    }
}

fn bytes(frame: Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(&frame).unwrap();
    bytes.push(b'\n');
    bytes
}

fn ticket(link: &mut Stream, owner: &Scope) -> Box<Permission> {
    let (delivery, raw) = one(link, owner, line(5)).unwrap().into_parts();
    assert_eq!(raw["id"], 7);
    let Event::Permission(ticket) = delivery.event else {
        panic!("missing ticket")
    };
    ticket
}

#[test]
fn same_number_replies_only_leave_on_their_own_route_once() {
    let a = scope("kimi-code");
    let b = scope("opencode");
    let mut left = live(&a);
    let mut right = live(&b);
    let ta = ticket(&mut left, &a);
    let tb = ticket(&mut right, &b);
    assert_eq!(left.reject(&tb).err(), Some(Error::Mismatch));
    assert_eq!(right.reject(&ta).err(), Some(Error::Mismatch));
    for (link, owner, ticket) in [(&mut left, &a, ta), (&mut right, &b, tb)] {
        assert_eq!(one(link, owner, line(5)).unwrap_err(), Error::Duplicate);
        assert_eq!(link.sent().len(), 2);
        assert_eq!(
            wire(link.reject(&ticket).unwrap(), owner),
            reply(
                7,
                json!({"outcome":{"outcome":"selected","optionId":"deny"}})
            )
        );
        assert_eq!(link.reject(&ticket).err(), Some(Error::Duplicate));
        assert_eq!(one(link, owner, line(5)).unwrap_err(), Error::Duplicate);
        assert_eq!(link.sent().len(), 3);
    }
    let mut other = live(&a);
    let t = ticket(&mut other, &a);
    assert_eq!(other.reject(&t).unwrap().into_bytes(&b), Err(Error::Origin));
}

#[test]
fn foreign_fragments_and_old_generation_cannot_finish_a_new_request() {
    let old = scope("fixture");
    let mut new = old.clone();
    new.connection += 1;
    let mut previous = live(&old);
    let stale = ticket(&mut previous, &old);
    assert_eq!(previous.eof(&old), Error::Unknown);
    assert_eq!(
        one(&mut previous, &old, line(6)).unwrap_err(),
        Error::Unknown
    );
    assert_eq!(previous.reject(&stale).err(), Some(Error::Unknown));

    let mut link = live(&new);
    let current = ticket(&mut link, &new);
    assert_eq!(link.reject(&stale).err(), Some(Error::Mismatch));
    let (prefix, suffix) = line(6).split_at(5);
    link.feed(&new, prefix, |_| panic!()).unwrap();
    link.feed(&new, &[], |_| panic!()).unwrap();
    for wrong in [
        old.clone(),
        Scope {
            generation: 2,
            ..new.clone()
        },
        scope("other"),
    ] {
        assert_eq!(link.feed(&wrong, suffix, |_| panic!()), Err(Error::Origin));
        assert_eq!(link.feed(&wrong, line(6), |_| panic!()), Err(Error::Origin));
        assert_eq!(link.eof(&wrong), Error::Origin);
    }
    assert_eq!(link.reject(&current).err(), Some(Error::State));
    let end = one(&mut link, &new, suffix).unwrap();
    assert_eq!(end.delivery().scope, new);
    assert!(matches!(end.delivery().event, Event::Prompt { .. }));
    assert_eq!(one(&mut link, &new, line(6)).unwrap_err(), Error::State);
    assert!(link.reject(&current).is_err());
    assert_eq!(previous.sent().len(), 2);
    assert_eq!(link.sent().len(), 2);
}

#[test]
fn exact_byte_bound_then_oversize_closes_without_losing_a_valid_prefix() {
    let s = scope("fixture");
    let mut link = live(&s);
    let t = ticket(&mut link, &s);
    let mut exact = line(3)[..line(3).len() - 1].to_vec();
    exact.resize(MAX_FRAME_BYTES, b' ');
    link.feed(&s, &exact, |_| panic!()).unwrap();
    let mut count = 0;
    let overflow = [b"\n".as_slice(), &exact, b"x\n", line(6)].concat();
    let result = link.feed(&s, &overflow, |f| {
        assert!(matches!(f.unwrap().delivery().event, Event::Live { .. }));
        count += 1;
    });
    assert_eq!(result, Err(Error::Limit));
    assert_eq!(count, 1);
    assert_eq!(link.reject(&t).err(), Some(Error::Unknown));
    assert_eq!(one(&mut link, &s, line(6)).unwrap_err(), Error::Unknown);
    assert_eq!(link.sent().len(), 2);
    let mut split = live(&s);
    split.feed(&s, &exact, |_| panic!()).unwrap();
    assert_eq!(split.feed(&s, b"x", |_| panic!()), Err(Error::Limit));
}

#[test]
fn eof_is_explicit_and_incomplete_or_invalid_lines_never_arm_permissions() {
    let s = scope("fixture");
    for truncated in [&line(5)[..line(5).len() - 1], &line(6)[..9], b"\xf0\x9f"] {
        let mut link = live(&s);
        link.feed(&s, truncated, |_| panic!()).unwrap();
        assert_eq!(link.eof(&s), Error::Truncated);
        assert_eq!(link.feed(&s, b"\n", |_| panic!()), Err(Error::Unknown));
        assert_eq!(link.sent().len(), 2);
    }
    for bad in [
        b"\xff\n".as_slice(),
        b"\n",
        b"{}{}\n",
        b"{\"id\":2,\"id\":7}\n",
    ] {
        let mut link = live(&s);
        let t = ticket(&mut link, &s);
        assert_eq!(
            link.feed(&s, &[bad, line(6)].concat(), |_| panic!()),
            Err(Error::Malformed)
        );
        assert_eq!(link.reject(&t).err(), Some(Error::Unknown));
        assert_eq!(link.sent().len(), 2);
    }
}

#[test]
fn back_to_back_identical_notifications_are_distinct_but_rpc_replays_are_not() {
    let s = scope("fixture");
    let mut link = live(&s);
    let mut chunks = 0;
    let mut ends = 0;
    let mut refused = 0;
    let mut burst = line(3).repeat(512);
    burst.extend(line(6).repeat(2));
    link.feed(&s, &burst, |frame| match frame {
        Ok(f) => match f.delivery().event {
            Event::Live { .. } => chunks += 1,
            Event::Prompt { .. } => ends += 1,
            _ => panic!("unexpected event"),
        },
        Err(Error::State) => refused += 1,
        Err(e) => panic!("unexpected error {e:?}"),
    })
    .unwrap();
    assert_eq!((chunks, ends, refused), (512, 1, 1));
    assert_eq!(link.sent().len(), 2);
}

#[test]
fn cancel_only_the_watched_prompt_and_answer_each_ticket_explicitly() {
    let a = scope("kimi-code");
    let b = scope("opencode");
    let mut left = live(&a);
    let mut right = live(&b);
    let ta = ticket(&mut left, &a);
    let tb = ticket(&mut right, &b);
    assert_eq!(left.cancel_permission(&ta).err(), Some(Error::State));
    assert_eq!(
        left.cancel(&b, "thread-7", &json!(3)).err(),
        Some(Error::Origin)
    );
    assert_eq!(
        left.cancel(&a, "other", &json!(3)).err(),
        Some(Error::Mismatch)
    );
    assert_eq!(
        left.cancel(&a, "thread-7", &json!("3")).err(),
        Some(Error::Mismatch)
    );
    assert_eq!(left.sent().len(), 2);

    let notice = left.cancel(&a, "thread-7", &json!(3)).unwrap();
    assert_eq!(
        wire(notice, &a),
        json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"thread-7"}})
    );
    assert_eq!(
        left.cancel(&a, "thread-7", &json!(3)).err(),
        Some(Error::Duplicate)
    );
    assert_eq!(left.reject(&ta).err(), Some(Error::State));
    assert_eq!(left.cancel_permission(&tb).err(), Some(Error::Mismatch));
    assert_eq!(left.sent().len(), 3);
    let reply_frame = left.cancel_permission(&ta).unwrap();
    assert_eq!(
        wire(reply_frame, &a),
        reply(7, json!({"outcome":{"outcome":"cancelled"}}))
    );
    assert_eq!(left.cancel_permission(&ta).err(), Some(Error::Duplicate));
    assert_eq!(left.sent().len(), 4);

    let end = bytes(reply(3, json!({"stopReason":"cancelled"})));
    assert_eq!(
        one(&mut left, &a, &end).unwrap().delivery().event,
        Event::Prompt {
            request: json!(3),
            stop_reason: "cancelled".into()
        }
    );
    assert_eq!(
        left.cancel(&a, "thread-7", &json!(3)).err(),
        Some(Error::State)
    );
    assert_eq!(one(&mut left, &a, &end).unwrap_err(), Error::State);
    assert_eq!(right.sent().len(), 2);
    assert_eq!(wire(right.reject(&tb).unwrap(), &b)["id"], 7);
    assert!(matches!(
        one(&mut right, &b, line(6)).unwrap().delivery().event,
        Event::Prompt { .. }
    ));
}

#[test]
fn mismatched_reply_never_closes_the_prompt_and_session_updates_are_not_receipts() {
    let s = scope("fixture");
    let mut link = live(&s);
    for wrong in [
        reply(1, json!({"protocolVersion":1})),
        json!({"jsonrpc":"2.0","id":"3","result":{"stopReason":"end_turn"}}),
        reply(3, json!({"sessionId":"other","stopReason":"end_turn"})),
        json!({"jsonrpc":"2.0","id":3,"error":{"code":-32603,"message":"bad","data":{"sessionId":"other"}}}),
    ] {
        assert_eq!(
            one(&mut link, &s, &bytes(wrong)).unwrap_err(),
            Error::Mismatch
        );
    }
    let t = ticket(&mut link, &s);
    let error = json!({"jsonrpc":"2.0","id":3,"error":{"code":-32603,"message":"failure"}});
    let matched = one(&mut link, &s, &bytes(error.clone())).unwrap();
    assert_eq!(matched.delivery().event, Event::RemoteError);
    assert_eq!(matched.frame(), &error);
    assert_eq!(link.reject(&t).err(), Some(Error::Duplicate));
    assert_eq!(
        link.watch_prompt(&s, "thread-7", json!(3)),
        Err(Error::State)
    );
    assert_eq!(one(&mut link, &s, line(6)).unwrap_err(), Error::State);
    assert!(matches!(
        one(&mut link, &s, line(3)).unwrap().delivery().event,
        Event::Live { .. }
    ));
    assert_eq!(link.sent().len(), 2);
}

#[test]
fn complete_frame_handoff_preserves_typed_ids_without_issuing_a_second_ticket() {
    let s = scope("fixture");
    let mut p = ready(&s);
    for id in [json!(1), json!(2), json!(null), json!(3.5), json!(" ")] {
        assert_eq!(p.watch_prompt(&s, "thread-7", id), Err(Error::Malformed));
    }
    p.watch_prompt(&s, "thread-7", json!("3")).unwrap();
    assert_eq!(p.watch_prompt(&s, "thread-7", json!(4)), Err(Error::State));
    let raw = bytes(permission(json!("3")));
    let frame = p.receive_bound(&s, &raw).unwrap();
    let Event::Permission(t) = &frame.delivery().event else {
        panic!()
    };
    assert_eq!(&t.request, &frame.frame()["id"]);
    assert_eq!(p.receive(&s, line(6)), Err(Error::Mismatch));
    p.reject(t).unwrap();
    assert_eq!(p.sent()[2]["id"], "3");
    assert_eq!(p.receive(&s, &raw), Err(Error::Duplicate));
    let end = bytes(json!({"jsonrpc":"2.0","id":"3","result":{"stopReason":"unknown_reason"}}));
    assert_eq!(
        p.receive_bound(&s, &end).unwrap().delivery().event,
        Event::Prompt {
            request: json!("3"),
            stop_reason: "unknown_reason".into()
        }
    );
    assert_eq!(p.sent().len(), 3);
}

#[test]
fn load_replay_and_live_frames_share_a_chunk_without_rearming_permissions() {
    let s = scope("fixture");
    let (mut link, init) = Stream::start(
        grant(
            &s,
            Open::Load {
                session: "thread-7".into(),
            },
        ),
        || MockPipe::new(s.clone()),
    )
    .unwrap();
    assert_eq!(wire(init, &s)["method"], "initialize");
    for byte in line(1) {
        link.feed(&s, &[*byte], |f| {
            assert_eq!(
                f.unwrap().delivery().event,
                Event::Initialized { load_session: true }
            )
        })
        .unwrap();
    }
    assert_eq!(link.sent().len(), 1);
    assert_eq!(wire(link.open().unwrap(), &s)["method"], "session/load");
    let wrong = bytes(
        json!({"jsonrpc":"2.0","id":2,"error":{"code":-32602,"message":"wrong","data":{"sessionId":"other"}}}),
    );
    assert_eq!(one(&mut link, &s, &wrong).unwrap_err(), Error::Mismatch);
    let batch = [line(3), line(5), line(2), line(3), line(5)].concat();
    let mut events = vec![];
    link.feed(&s, &batch, |f| {
        events.push(f.map(|f| f.into_parts().0.event))
    })
    .unwrap();
    assert!(matches!(
        &events[..],
        [
            Ok(Event::Replay { .. }),
            Err(Error::State),
            Ok(Event::Opened),
            Ok(Event::Live { .. }),
            Err(Error::Duplicate)
        ]
    ));
    assert_eq!(link.sent().len(), 2);
}

#[test]
fn manual_paths_and_failed_negotiation_do_not_open_or_implicitly_load() {
    for mode in [Admission::ManualReport, Admission::Denied] {
        assert!(matches!(
            Stream::start(mode, || panic!()),
            Err(Error::Unauthorized)
        ));
    }
    let s = scope("fixture");
    let (mut link, init) = Stream::start(
        grant(
            &s,
            Open::Load {
                session: "thread-7".into(),
            },
        ),
        || MockPipe::new(s.clone()),
    )
    .unwrap();
    assert_eq!(wire(init, &s)["id"], 1);
    let reply = bytes(reply(1, json!({"protocolVersion":1})));
    one(&mut link, &s, &reply).unwrap();
    assert_eq!(link.open().err(), Some(Error::Unsupported));
    assert_eq!(
        link.watch_prompt(&s, "thread-7", json!(3)),
        Err(Error::State)
    );
    assert_eq!(link.sent().len(), 1);
}

#[test]
fn eof_revokes_unreleased_output_and_never_converts_cancel_to_success() {
    let s = scope("fixture");
    let mut link = live(&s);
    let cancel = link.cancel(&s, "thread-7", &json!(3)).unwrap();
    assert_eq!(link.eof(&s), Error::Unknown);
    assert_eq!(cancel.into_bytes(&s), Err(Error::Unknown));
    assert_eq!(
        link.cancel(&s, "thread-7", &json!(3)).err(),
        Some(Error::Unknown)
    );
    assert_eq!(link.sent().len(), 3);
}

#[test]
fn outbound_bound_includes_json_escaping_and_does_not_start_a_load() {
    let s = scope("fixture");
    let open = |cwd| Admission::Granted {
        scope: s.clone(),
        cwd,
        operation: Open::Load {
            session: "thread-7".into(),
        },
    };
    assert!(matches!(
        Stream::start(open("/".repeat(MAX_FRAME_BYTES + 1)), || panic!()),
        Err(Error::Limit)
    ));
    let escaped = format!("/{}", "\n".repeat(MAX_FRAME_BYTES / 2));
    let (mut link, init) = Stream::start(open(escaped), || MockPipe::new(s.clone())).unwrap();
    assert_eq!(wire(init, &s)["id"], 1);
    one(&mut link, &s, line(1)).unwrap();
    assert_eq!(link.open().err(), Some(Error::Limit));
    assert_eq!(one(&mut link, &s, line(3)).unwrap_err(), Error::Mismatch);
    assert_eq!(link.sent().len(), 1);
}

#[test]
fn already_pending_or_late_permissions_do_not_attach_to_a_watched_turn() {
    let s = scope("fixture");
    let mut link = ready(&s);
    let first = take(&mut link, &s, json!(71));
    assert_eq!(
        link.watch_prompt(&s, "thread-7", json!(3)),
        Err(Error::State)
    );
    link.reject(&first).unwrap();
    link.watch_prompt(&s, "thread-7", json!(3)).unwrap();
    link.receive(&s, line(6)).unwrap();
    assert_eq!(
        send(&mut link, &s, permission(json!(72))),
        Err(Error::State)
    );
    assert_eq!(link.sent().len(), 3);
}

#[test]
fn conflicting_session_alias_cannot_consume_a_prompt_or_expose_a_message() {
    let s = scope("kimi-code");
    let mut link = live(&s);
    for wrong in [
        reply(
            3,
            json!({"_meta":{"session_id":"other"},"stopReason":"end_turn"}),
        ),
        json!({"jsonrpc":"2.0","id":3,"error":{"code":-32603,"message":"busy","data":{"_meta":{"session_id":null}}}}),
        update(
            "thread-7",
            json!({"sessionUpdate":"agent_message_chunk","_meta":{"session_id":"other"},"content":{"type":"text","text":"wrong"}}),
        ),
    ] {
        assert_eq!(
            one(&mut link, &s, &bytes(wrong)).unwrap_err(),
            Error::Mismatch
        );
    }
    assert!(matches!(
        one(&mut link, &s, line(6)).unwrap().delivery().event,
        Event::Prompt { .. }
    ));
    assert_eq!(link.sent().len(), 2);
}

#[test]
fn a_session_alias_has_no_authority_and_conflicting_replays_revoke_the_ticket() {
    let s = scope("kimi-code");
    let mut opening = setup(&s, Open::New);
    assert!(send(&mut opening, &s, reply(2, json!({"session_id":"thread-7"}))).is_err());
    opening.receive(&s, line(2)).unwrap();
    let t = take(&mut opening, &s, json!(7));
    let mut changed = permission(json!(7));
    changed["params"]["toolCall"]["_meta"] = json!({"session_id":"other"});
    assert_eq!(send(&mut opening, &s, changed), Err(Error::Mismatch));
    assert!(opening.reject(&t).is_err());
    assert_eq!(opening.sent().len(), 2);
}
