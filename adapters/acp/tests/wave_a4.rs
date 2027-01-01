use mock_acp::opencode::{
    handshake::{Failure, Input, Launch, Status},
    timing::{AttemptRef, Outcome, Stage, Terminal, Unresolved, WriteEvidence},
    Bridge, Diagnostic, Notice, Retry,
};
use mock_acp::{Admission, Error, Event, MockPipe, Open, Scope};
use serde_json::{json, Value};
use std::time::Duration;

const CWD: &str = "/synthetic";
const CONFIG: &str = "fixture-config";
const START: u64 = 1000;

fn key() -> AttemptRef {
    AttemptRef {
        scope: Scope {
            client: "opencode".into(),
            account: "fixture".into(),
            profile: "profile".into(),
            instance: "worker".into(),
            generation: 3,
            connection: 2,
            chat: "chat".into(),
        },
        session: "thread-7".into(),
        config: CONFIG.into(),
        attempt: "attempt".into(),
        request: json!(3),
    }
}

fn launch() -> Launch<'static> {
    Launch {
        cwd: CWD,
        version: "1.19.6",
        args: &["acp"],
    }
}

fn grant(s: &Scope, operation: Open) -> Admission {
    Admission::Granted {
        scope: s.clone(),
        cwd: CWD.into(),
        operation,
    }
}

fn hello() -> &'static [u8] {
    include_bytes!("opencode/initialize.jsonl")
        .split_inclusive(|b| *b == b'\n')
        .next()
        .unwrap()
}

fn shared(line: usize) -> &'static [u8] {
    include_bytes!("protocol/shared.jsonl")
        .split_inclusive(|b| *b == b'\n')
        .nth(line - 1)
        .unwrap()
}

fn line(v: Value) -> Vec<u8> {
    format!("{v}\n").into_bytes()
}

fn decode(bytes: &[u8]) -> Value {
    assert_eq!(bytes.last(), Some(&b'\n'));
    serde_json::from_slice(bytes).unwrap()
}

fn start(s: &Scope, operation: Open) -> Bridge {
    let (bridge, init) =
        Bridge::start(grant(s, operation), launch(), CONFIG, START, 50, 30, || {
            MockPipe::new(s.clone())
        })
        .unwrap();
    let first = decode(&init.into_bytes(s).unwrap());
    assert_eq!(first["method"], "initialize");
    assert_eq!(bridge.sent(), &[first]);
    bridge
}

fn observe(b: &mut Bridge, s: &Scope, ms: u64, input: Input<'_>) -> Diagnostic {
    b.observe(s, START + ms, input, None, |_| {
        panic!("unexpected delivery")
    })
    .unwrap()
}

fn opened(s: &Scope) -> Bridge {
    let mut b = start(s, Open::New);
    assert_eq!(
        observe(&mut b, s, 1, Input::Bytes(&hello()[..7])).status,
        Status::Waiting
    );
    let d = observe(&mut b, s, 2, Input::Bytes(&hello()[7..]));
    assert_eq!(d.status, Status::Ready { load_session: true });
    assert_eq!(d.timing.last_stage(), Stage::Handshake);
    assert_eq!(b.sent().len(), 1);
    let second = decode(&b.open(s).unwrap());
    assert_eq!(second["method"], "session/new");
    assert_eq!(second["params"]["cwd"], CWD);
    assert_eq!(b.sent()[1], second);
    let mut notices = vec![];
    let d = b
        .observe(s, START + 8, Input::Bytes(shared(2)), None, |n| {
            notices.push(n.unwrap())
        })
        .unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].event, Event::Opened);
    assert_eq!(d.timing.last_stage(), Stage::Opened);
    b
}

fn feed(
    b: &mut Bridge,
    k: &AttemptRef,
    ms: u64,
    bytes: &[u8],
    out: &mut Vec<Result<Notice, Error>>,
) -> Diagnostic {
    b.observe(&k.scope, START + ms, Input::Bytes(bytes), Some(k), |n| {
        out.push(n)
    })
    .unwrap()
}

fn assert_setup_only(b: &Bridge) {
    assert_eq!(
        b.sent()
            .iter()
            .map(|v| v["method"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["initialize", "session/new"]
    );
}

#[test]
fn wave_a4_normal() {
    let k = key();
    let mut b = opened(&k.scope);
    b.record_write(START + 11, &k, WriteEvidence::Written)
        .unwrap();
    let mut out = vec![];
    let split = shared(3).len() - 1;
    assert_eq!(
        feed(&mut b, &k, 12, &shared(3)[..split], &mut out)
            .timing
            .first_update,
        None
    );
    let d = feed(
        &mut b,
        &k,
        14,
        &[&shared(3)[split..], shared(4)].concat(),
        &mut out,
    );
    assert_eq!(out.len(), 2);
    assert_eq!(d.timing.last_stage(), Stage::FirstUpdate);
    let done = feed(&mut b, &k, 63, shared(6), &mut out).timing;
    assert_eq!(done.outcome, Outcome::Candidate(Terminal::EndTurn));
    assert_eq!(
        [
            done.handshake,
            done.opened,
            done.submitted,
            done.first_update,
            done.terminal
        ],
        [2, 8, 11, 14, 63].map(|ms| Some(Duration::from_millis(ms)))
    );
    assert!(!done.first_update_timed_out);
    assert_eq!(out.len(), 3);
    assert!(matches!(
        &out[2].as_ref().unwrap().event,
        Event::Prompt { request, .. } if request == 3
    ));
    assert_setup_only(&b);
}

#[test]
fn wave_a4_reject() {
    let k = key();
    let s = &k.scope;
    let mut early = start(s, Open::New);
    observe(&mut early, s, 1, Input::Eof);
    let d = observe(&mut early, s, 2, Input::Exited(Some(1)));
    assert_eq!(d.status, Status::Failed(Failure::Exited(Some(1))));
    assert_eq!(d.timing.last_stage(), Stage::Started);
    assert_eq!(
        observe(&mut early, s, 3, Input::Bytes(hello())).status,
        d.status
    );
    assert!(early.open(s).is_err());
    assert_eq!(early.sent().len(), 1);

    let mut b = opened(s);
    b.record_write(START + 11, &k, WriteEvidence::Written)
        .unwrap();
    let child = line(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":k.session,
        "update":{"sessionUpdate":"agent_message_chunk","_meta":{"opencode/child-session":
            {"id":"child","parentID":k.session,"depth":1}}}}}),
    );
    let mut out = vec![];
    feed(&mut b, &k, 12, &child, &mut out);
    let n = out[0].as_ref().unwrap();
    assert_eq!(n.session.as_deref(), Some("child"));
    assert_eq!(n.parent.as_ref(), Some(&k.session));
    let retry = line(json!({
        "jsonrpc":"2.0","method":"session/update","params":{"sessionId":k.session,
            "update":{"sessionUpdate":"session_info_update","_meta":{
                "opencode/retry":{"attempt":1,"error":{"type":"provider.rate-limit"}}
            }}}
    }));
    feed(&mut b, &k, 20, &retry, &mut out);
    assert_eq!(
        out[1].as_ref().unwrap().retry,
        Some(Retry::Scheduled {
            attempt: 1,
            rate_limited: true
        })
    );
    assert!(
        !observe(&mut b, s, 40, Input::Tick)
            .timing
            .first_update_timed_out
    );
    let d = observe(&mut b, s, 41, Input::Tick);
    assert_eq!(d.status, Status::Ready { load_session: true });
    assert_eq!(d.timing.unresolved(), Some(Unresolved::FirstUpdateTimeout));
    assert_eq!(d.timing.outcome, Outcome::Unknown);
    assert_eq!(d.timing.first_update, None);
    assert_eq!(
        b.record_write(START + 42, &k, WriteEvidence::Written),
        Err(Error::Duplicate)
    );
    assert!(b.open(s).is_err());
    assert_setup_only(&b);
}

#[test]
fn bad_launch_or_unclaimed_initialize_never_opens() {
    let s = key().scope;
    for (admission, observed, expected) in [
        (
            Admission::Denied,
            launch(),
            Failure::Admission(Error::Unauthorized),
        ),
        (
            grant(&s, Open::New),
            Launch {
                args: &["--acp"],
                ..launch()
            },
            Failure::Arguments,
        ),
        (
            grant(&s, Open::New),
            Launch {
                version: "1.19.7",
                ..launch()
            },
            Failure::Version,
        ),
        (
            grant(&s, Open::New),
            Launch {
                cwd: "/elsewhere",
                ..launch()
            },
            Failure::Admission(Error::Mismatch),
        ),
    ] {
        let result = Bridge::start(admission, observed, CONFIG, START, 50, 30, || {
            panic!("injected")
        });
        assert_eq!(result.err(), Some(expected));
    }
    let (mut b, init) = Bridge::start(
        grant(&s, Open::New),
        launch(),
        CONFIG,
        START,
        50,
        30,
        || MockPipe::new(s.clone()),
    )
    .unwrap();
    assert_eq!(
        observe(&mut b, &s, 1, Input::Bytes(&hello()[..3])).status,
        Status::Failed(Failure::Negotiation)
    );
    assert_eq!(init.into_bytes(&s), Err(Error::Unknown));
    assert!(b.open(&s).is_err());
    assert_eq!(b.sent().len(), 1);
}

#[test]
fn changed_attempt_or_generation_cannot_splice_or_finish() {
    let k = key();
    let mut b = opened(&k.scope);
    let mut wrong = k.clone();
    wrong.config = "another".into();
    assert_eq!(
        b.record_write(START + 13, &wrong, WriteEvidence::Written),
        Err(Error::Mismatch)
    );
    b.record_write(START + 11, &k, WriteEvidence::Written)
        .unwrap();
    let mut out = vec![];
    feed(&mut b, &k, 12, &shared(3)[..9], &mut out);
    let mut stale = k.clone();
    stale.scope.generation += 1;
    let mut other = k.clone();
    other.attempt = "other".into();
    for (key, err) in [
        (&wrong, Error::Mismatch),
        (&other, Error::Mismatch),
        (&stale, Error::Origin),
    ] {
        assert_eq!(
            b.observe(
                &key.scope,
                START + 90,
                Input::Bytes(&shared(3)[9..]),
                Some(key),
                |_| panic!()
            ),
            Err(err)
        );
    }
    let late = feed(&mut b, &k, 45, &shared(3)[9..], &mut out);
    assert!(late.timing.first_update_timed_out);
    assert_eq!(late.timing.first_update, Some(Duration::from_millis(45)));
    let impostor = line(json!({"jsonrpc":"2.0","id":"3","result":{"stopReason":"end_turn"}}));
    assert_eq!(
        feed(&mut b, &k, 46, &impostor, &mut out).timing.terminal,
        None
    );
    assert_eq!(out[1], Err(Error::Mismatch));
    let done = feed(&mut b, &k, 47, shared(6), &mut out);
    assert!(done.timing.first_update_timed_out);
    assert_eq!(done.timing.outcome, Outcome::Candidate(Terminal::EndTurn));
    assert_eq!(
        feed(&mut b, &k, 48, shared(6), &mut out).timing.terminal,
        done.timing.terminal
    );
    assert_eq!(out[3], Err(Error::State));
    assert_setup_only(&b);
}

#[test]
fn child_terminal_seals_the_stream_before_a_valid_suffix() {
    let k = key();
    let mut b = opened(&k.scope);
    b.record_write(START + 11, &k, WriteEvidence::Written)
        .unwrap();
    let child = line(
        json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn",
        "_meta":{"opencode/child-session":{"id":"child","parentID":k.session,"depth":1}}}}),
    );
    let mut out = vec![];
    let d = feed(
        &mut b,
        &k,
        12,
        &[child.as_slice(), shared(3), shared(6)].concat(),
        &mut out,
    );
    assert_eq!(out, vec![Err(Error::Mismatch)]);
    assert!(matches!(d.status, Status::Failed(_)));
    assert_eq!(d.timing.last_stage(), Stage::Submitted);
    assert_eq!(
        feed(&mut b, &k, 13, shared(6), &mut out).timing.outcome,
        Outcome::Unknown
    );
    assert_setup_only(&b);
}

#[test]
fn stale_revocation_and_truncated_stream_do_not_revive() {
    let k = key();
    for (signal, reason) in [
        (Input::Revoked, Failure::Revoked),
        (Input::Eof, Failure::Truncated),
    ] {
        let mut b = opened(&k.scope);
        b.record_write(START + 11, &k, WriteEvidence::Uncertain)
            .unwrap();
        let mut out = vec![];
        feed(&mut b, &k, 12, &shared(6)[..6], &mut out);
        let d = observe(&mut b, &k.scope, 1, signal);
        assert_eq!(d.status, Status::Failed(reason));
        assert_eq!(d.timing.unresolved(), Some(Unresolved::UncertainWrite));
        assert_eq!(
            feed(&mut b, &k, 14, &shared(6)[6..], &mut out)
                .timing
                .outcome,
            Outcome::Unknown
        );
        assert!(out.is_empty());
        assert_setup_only(&b);
    }
}

#[test]
fn loading_replay_and_partial_line_do_not_prove_a_write() {
    let k = key();
    let s = &k.scope;
    let mut b = start(
        s,
        Open::Load {
            session: k.session.clone(),
        },
    );
    observe(&mut b, s, 2, Input::Bytes(hello()));
    let open = decode(&b.open(s).unwrap());
    assert_eq!(open["method"], "session/load");
    assert_eq!(open["params"]["sessionId"], k.session);
    let mut out = vec![];
    let frames = [shared(3), shared(2), &shared(3)[..10]].concat();
    let d = b
        .observe(s, START + 9, Input::Bytes(&frames), None, |n| {
            out.push(n.unwrap())
        })
        .unwrap();
    assert!(matches!(out[0].event, Event::Replay { .. }));
    assert_eq!(d.timing.last_stage(), Stage::Opened);
    assert_eq!(
        b.record_write(START + 11, &k, WriteEvidence::Written),
        Err(Error::State)
    );
    let d = b
        .observe(s, START + 12, Input::Bytes(&shared(3)[10..]), None, |n| {
            out.push(n.unwrap())
        })
        .unwrap();
    assert_eq!(d.timing.first_update, None);
    b.record_write(START + 13, &k, WriteEvidence::NoBytesWritten)
        .unwrap();
    let mut errors = vec![];
    let d = feed(&mut b, &k, 99, shared(6), &mut errors);
    assert_eq!(errors, vec![Err(Error::State)]);
    assert_eq!(d.timing.outcome, Outcome::NotSent);
    assert_eq!(d.timing.submitted, None);
    assert_eq!(b.sent().len(), 2);
}

#[test]
fn explicit_terminal_without_a_chunk_never_implies_a_first_update() {
    let k = key();
    for (payload, expected) in [
        (
            json!({"result":{"stopReason":"cancelled","sessionId":k.session}}),
            Terminal::Cancelled,
        ),
        (
            json!({"error":{"code":-32000,"message":"synthetic"}}),
            Terminal::Failed,
        ),
    ] {
        let mut v = payload;
        v["jsonrpc"] = json!("2.0");
        v["id"] = k.request.clone();
        let mut b = opened(&k.scope);
        b.record_write(START + 11, &k, WriteEvidence::Written)
            .unwrap();
        let mut out = vec![];
        let d = feed(&mut b, &k, 12, &line(v), &mut out);
        assert_eq!(d.timing.outcome, Outcome::Candidate(expected));
        assert_eq!(d.timing.first_update, None);
        assert!(!d.timing.first_update_timed_out);
        assert_setup_only(&b);
    }
}

#[test]
fn attempt_tagged_prefix_must_not_seed_the_handshake() {
    let k = key();
    let mut b = start(&k.scope, Open::New);
    assert_eq!(
        b.observe(
            &k.scope,
            START + 45,
            Input::Bytes(&hello()[..7]),
            Some(&k),
            |_| panic!()
        ),
        Err(Error::Mismatch)
    );
    let d = observe(&mut b, &k.scope, 2, Input::Bytes(hello()));
    assert_eq!(d.status, Status::Ready { load_session: true });
}

// A8 observed no first line for 10 seconds. Reproduce only that timing,
// without inferring why the client was silent or launching it again.
#[test]
fn silence_after_initialize_is_not_a_prompt_timeout() {
    let s = key().scope;
    let (mut b, init) = Bridge::start(
        grant(&s, Open::New),
        launch(),
        CONFIG,
        START,
        10_000,
        30,
        || MockPipe::new(s.clone()),
    )
    .unwrap();
    let request = decode(&init.into_bytes(&s).unwrap());
    assert_eq!(request["method"], "initialize");
    assert_eq!(
        observe(&mut b, &s, 9_999, Input::Tick).status,
        Status::Waiting
    );
    let d = observe(&mut b, &s, 10_000, Input::Tick);
    assert_eq!(d.status, Status::Failed(Failure::Timeout));
    assert_eq!(d.timing.elapsed, Duration::from_secs(10));
    assert_eq!(d.timing.last_stage(), Stage::Started);
    assert!(!d.timing.first_update_timed_out);
    assert_eq!(observe(&mut b, &s, 10_001, Input::Bytes(hello())), d);
    assert!(b.open(&s).is_err());
    assert_eq!(b.sent(), &[request]);
}
