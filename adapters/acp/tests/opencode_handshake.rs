use mock_acp::opencode::handshake::{Failure, Handshake, Input, Launch, Status};
use mock_acp::{Admission, MockPipe, Open, Scope};
use serde_json::json;

const CWD: &str = "/synthetic";
const RELEASE: &str = "1.19.6";
fn frame(index: usize) -> &'static [u8] {
    include_str!("opencode/initialize.jsonl")
        .split_inclusive('\n')
        .nth(index)
        .unwrap()
        .as_bytes()
}
fn scope() -> Scope {
    Scope {
        client: "opencode".into(),
        account: "test-account".into(),
        profile: "test-profile".into(),
        instance: "test-instance".into(),
        generation: 1,
        connection: 1,
        chat: "test-chat".into(),
    }
}
fn grant(s: &Scope, operation: Open) -> Admission {
    Admission::Granted {
        scope: s.clone(),
        cwd: CWD.into(),
        operation,
    }
}
fn launch() -> Launch<'static> {
    Launch {
        cwd: CWD,
        version: RELEASE,
        args: &["acp"],
    }
}
fn start(s: &Scope, operation: Open) -> Handshake {
    let (h, wire) = Handshake::start(grant(s, operation), launch(), 10, 50, || {
        MockPipe::new(s.clone())
    })
    .unwrap();
    let bytes = wire.into_bytes(s).unwrap();
    assert_eq!(bytes.last(), Some(&b'\n'));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
        h.sent()[0]
    );
    only_initialize(&h);
    h
}
fn only_initialize(h: &Handshake) {
    assert_eq!(
        h.sent(),
        &[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}})
        ]
    );
}

#[test]
fn no_reply_exit_one_is_not_an_argument_diagnosis() {
    let s = scope();
    let mut h = start(&s, Open::New);
    let failed = Status::Failed(Failure::Exited(Some(1)));
    assert_eq!(h.observe(&s, 11, Input::Exited(Some(1))), Ok(failed));
    assert_eq!(h.observe(&s, 12, Input::Bytes(frame(0))), Ok(failed));
    only_initialize(&h);
}

#[test]
fn partial_timeout_protocol_and_remote_errors_seal_the_attempt() {
    let s = scope();
    for (input, reason) in [
        (Input::Bytes(frame(1)), Failure::Negotiation),
        (Input::Bytes(frame(2)), Failure::InvalidParams),
        (Input::Bytes(frame(3)), Failure::Negotiation),
        (
            Input::Bytes(b"synthetic private details\n"),
            Failure::Format,
        ),
    ] {
        let mut h = start(&s, Open::New);
        assert_eq!(h.observe(&s, 20, input), Ok(Status::Failed(reason)));
        assert_eq!(
            h.observe(&s, 21, Input::Bytes(frame(0))),
            Ok(Status::Failed(reason))
        );
        only_initialize(&h);
    }
    for (at, input, reason) in [
        (20, Input::Eof, Failure::Truncated),
        (20, Input::Exited(Some(1)), Failure::Truncated),
        (60, Input::Bytes(b"\n"), Failure::Timeout),
        (60, Input::Tick, Failure::Timeout),
    ] {
        let mut h = start(&s, Open::New);
        assert_eq!(
            h.observe(&s, 11, Input::Bytes(frame(0).strip_suffix(b"\n").unwrap())),
            Ok(Status::Waiting)
        );
        assert_eq!(h.observe(&s, at, input), Ok(Status::Failed(reason)));
        only_initialize(&h);
    }
}

#[test]
fn a_clean_eof_can_be_refined_by_reaping_the_child_but_never_recovers() {
    let s = scope();
    let mut h = start(&s, Open::New);
    assert_eq!(
        h.observe(&s, 11, Input::Eof),
        Ok(Status::Failed(Failure::Eof))
    );
    let exit = Status::Failed(Failure::Exited(Some(1)));
    assert_eq!(h.observe(&s, 12, Input::Exited(Some(1))), Ok(exit));
    assert_eq!(h.observe(&s, 13, Input::Bytes(frame(0))), Ok(exit));
    only_initialize(&h);
}

#[test]
fn revocation_and_exit_cannot_be_discarded_as_old_clock_readings() {
    let s = scope();
    for (loss, reason) in [
        (Input::Revoked, Failure::Revoked),
        (Input::Exited(None), Failure::Exited(None)),
        (Input::Eof, Failure::Eof),
    ] {
        let mut h = start(&s, Open::New);
        assert_eq!(
            h.observe(&s, 20, Input::Bytes(frame(0))),
            Ok(Status::Ready { load_session: true })
        );
        assert_eq!(h.observe(&s, 19, loss), Ok(Status::Failed(reason)));
        assert_eq!(h.observe(&s, 21, Input::Tick), Ok(Status::Failed(reason)));
        only_initialize(&h);
    }
}

#[test]
fn no_implicit_account_or_launch_before_preflight() {
    use mock_acp::Error;
    let s = scope();
    let granted = || grant(&s, Open::New);
    let mut missing = s.clone();
    missing.account.clear();
    for (admission, config, reason) in [
        (
            Admission::Denied,
            launch(),
            Failure::Admission(Error::Unauthorized),
        ),
        (
            Admission::ManualReport,
            launch(),
            Failure::Admission(Error::Unauthorized),
        ),
        (
            grant(&missing, Open::New),
            launch(),
            Failure::Admission(Error::Origin),
        ),
        (
            granted(),
            Launch {
                cwd: "/other",
                ..launch()
            },
            Failure::Admission(Error::Mismatch),
        ),
        (
            granted(),
            Launch {
                args: &["acp", "--profile", "default"],
                ..launch()
            },
            Failure::Arguments,
        ),
        (
            granted(),
            Launch {
                args: &[],
                ..launch()
            },
            Failure::Arguments,
        ),
        (
            granted(),
            Launch {
                version: "1.19.7",
                ..launch()
            },
            Failure::Version,
        ),
        (
            granted(),
            Launch {
                version: "",
                ..launch()
            },
            Failure::Version,
        ),
    ] {
        let result = Handshake::start(admission, config, 0, 10, || panic!("injected"));
        assert_eq!(result.err(), Some(reason));
    }
    for (now, budget) in [(0, 0), (u64::MAX, 1)] {
        let result = Handshake::start(granted(), launch(), now, budget, || panic!("injected"));
        assert_eq!(result.err(), Some(Failure::Arguments));
    }

    let mut calls = 0;
    let result = Handshake::start(granted(), launch(), 0, 10, || {
        calls += 1;
        MockPipe::new(missing)
    });
    assert_eq!(result.err(), Some(Failure::Admission(Error::Origin)));
    assert_eq!(calls, 1);
}

fn load() -> Open {
    Open::Load {
        session: "test-session".into(),
    }
}

#[test]
fn every_fragment_boundary_waits_for_lf_and_never_opens() {
    for name in ["opencode", "opencode2"] {
        let mut s = scope();
        s.client = name.into();
        let bytes = frame(0);
        for split in 0..bytes.len() {
            let mut h = start(&s, load());
            assert_eq!(
                h.observe(&s, 11, Input::Bytes(&bytes[..split])),
                Ok(Status::Waiting)
            );
            let ready = Status::Ready { load_session: true };
            assert_eq!(h.observe(&s, 59, Input::Bytes(&bytes[split..])), Ok(ready));
            assert_eq!(h.observe(&s, 65, Input::Tick), Ok(ready));
            only_initialize(&h);
        }
    }
}

fn changed(edit: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    let mut response = serde_json::from_slice(frame(0)).unwrap();
    edit(&mut response);
    let mut bytes = serde_json::to_vec(&response).unwrap();
    bytes.push(b'\n');
    bytes
}

#[test]
fn missing_load_never_falls_back_to_new_or_reads_history() {
    let s = scope();
    for caps in [json!({}), json!({"loadSession":false, "readHistory":true})] {
        let bytes = changed(|v| v["result"]["agentCapabilities"] = caps);
        let mut h = start(&s, load());
        assert_eq!(
            h.observe(&s, 12, Input::Bytes(&bytes)),
            Ok(Status::Failed(Failure::Capability))
        );
        only_initialize(&h);
        let mut h = start(&s, Open::New);
        assert_eq!(
            h.observe(&s, 12, Input::Bytes(&bytes)),
            Ok(Status::Ready {
                load_session: false
            })
        );
        only_initialize(&h);
    }
}

#[test]
fn contradictions_cannot_be_repaired_by_a_second_response() {
    use Failure::*;
    let s = scope();
    for (bad, reason) in [
        (changed(|v| v["id"] = json!("1")), Negotiation),
        (
            changed(|v| v["result"]["cwd"] = json!("/other")),
            Negotiation,
        ),
        (
            changed(|v| v["result"]["_meta"] = json!({"opencode/child-session":{}})),
            Negotiation,
        ),
        (
            changed(|v| v["result"]["agentInfo"]["name"] = json!("other")),
            Version,
        ),
        (
            changed(|v| v["result"]["agentInfo"]["version"] = json!("1.19.5")),
            Version,
        ),
        (
            changed(|v| {
                v["result"]
                    .as_object_mut()
                    .unwrap()
                    .remove("agentCapabilities");
            }),
            Capability,
        ),
        (
            changed(|v| v["result"]["agentCapabilities"]["loadSession"] = json!("true")),
            Format,
        ),
        (
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"id\":1,\"result\":{}}\n".to_vec(),
            Format,
        ),
        ([frame(0), b"{"].concat(), Format),
        ([frame(0), frame(0)].concat(), Format),
        (vec![b'a'; mock_acp::transport::MAX_FRAME_BYTES + 1], Format),
    ] {
        let mut h = start(&s, Open::New);
        let failed = Status::Failed(reason);
        assert_eq!(h.observe(&s, 15, Input::Bytes(&bad)), Ok(failed));
        assert_eq!(h.observe(&s, 16, Input::Bytes(frame(0))), Ok(failed));
        only_initialize(&h);
    }
}

#[test]
fn new_generation_needs_its_own_authorization_and_whole_reply() {
    use mock_acp::Error;
    let s = scope();
    let mut old = start(&s, load());
    let (prefix, suffix) = frame(0).split_at(30);
    assert_eq!(
        old.observe(&s, 12, Input::Bytes(prefix)),
        Ok(Status::Waiting)
    );
    let mut switched = s.clone();
    switched.account = "another".into();
    let mut next = s.clone();
    next.generation += 1;
    next.connection += 1;
    for other in [&switched, &next] {
        assert_eq!(
            old.observe(other, 90, Input::Bytes(suffix)),
            Err(Error::Origin)
        );
        assert_eq!(old.observe(other, 90, Input::Eof), Err(Error::Origin));
    }
    assert_eq!(old.observe(&s, 11, Input::Bytes(suffix)), Err(Error::State));
    let failed = Status::Failed(Failure::Revoked);
    assert_eq!(old.observe(&s, 13, Input::Revoked), Ok(failed));
    assert_eq!(old.observe(&s, 14, Input::Bytes(suffix)), Ok(failed));
    let mut fresh = start(&next, load());
    assert_eq!(
        fresh.observe(&s, 15, Input::Bytes(frame(0))),
        Err(Error::Origin)
    );
    assert_eq!(
        fresh.observe(&next, 17, Input::Bytes(frame(0))),
        Ok(Status::Ready { load_session: true })
    );
    only_initialize(&old);
    only_initialize(&fresh);
}

#[test]
fn reply_before_taking_initialize_seals_the_connection() {
    let s = scope();
    let (mut h, wire) = Handshake::start(grant(&s, Open::New), launch(), 0, 10, || {
        MockPipe::new(s.clone())
    })
    .unwrap();
    let failed = Status::Failed(Failure::Negotiation);
    assert_eq!(h.observe(&s, 1, Input::Bytes(frame(0))), Ok(failed));
    assert_eq!(wire.into_bytes(&s), Err(mock_acp::Error::Unknown));
    assert_eq!(h.observe(&s, 2, Input::Bytes(frame(0))), Ok(failed));
    only_initialize(&h);
}

#[test]
fn failed_initialize_for_another_profile_cannot_enable_a_reply() {
    let s = scope();
    let (mut h, wire) = Handshake::start(grant(&s, Open::New), launch(), 0, 10, || {
        MockPipe::new(s.clone())
    })
    .unwrap();
    let mut other = s.clone();
    other.profile = "other".into();
    assert_eq!(wire.into_bytes(&other), Err(mock_acp::Error::Origin));
    let failed = Status::Failed(Failure::Negotiation);
    assert_eq!(h.observe(&s, 1, Input::Bytes(frame(0))), Ok(failed));
    assert_eq!(h.observe(&s, 2, Input::Tick), Ok(failed));
    only_initialize(&h);
}

#[test]
fn taking_initialize_does_not_enable_a_sibling_or_buffer_early_fragments() {
    let s = scope();
    let pending = || {
        Handshake::start(grant(&s, Open::New), launch(), 0, 10, || {
            MockPipe::new(s.clone())
        })
        .unwrap()
    };
    let (mut first, wire) = pending();
    let (mut sibling, other) = pending();
    assert_eq!(first.observe(&s, 1, Input::Bytes(&[])), Ok(Status::Waiting));
    assert_eq!(first.observe(&s, 2, Input::Tick), Ok(Status::Waiting));
    assert!(!wire.into_bytes(&s).unwrap().is_empty());
    let (prefix, suffix) = frame(0).split_at(7);
    let failed = Status::Failed(Failure::Negotiation);
    assert_eq!(sibling.observe(&s, 3, Input::Bytes(prefix)), Ok(failed));
    assert_eq!(other.into_bytes(&s), Err(mock_acp::Error::Unknown));
    assert_eq!(sibling.observe(&s, 4, Input::Bytes(suffix)), Ok(failed));
    assert_eq!(
        first.observe(&s, 3, Input::Bytes(prefix)),
        Ok(Status::Waiting)
    );
    assert_eq!(
        first.observe(&s, 4, Input::Bytes(suffix)),
        Ok(Status::Ready { load_session: true })
    );
    only_initialize(&first);
    only_initialize(&sibling);
}

#[test]
fn unused_initialize_is_invalidated_on_failure() {
    let s = scope();
    let (mut h, wire) = Handshake::start(grant(&s, Open::New), launch(), 0, 9, || {
        MockPipe::new(s.clone())
    })
    .unwrap();
    assert_eq!(
        h.observe(&s, 9, Input::Tick),
        Ok(Status::Failed(Failure::Timeout))
    );
    assert_eq!(wire.into_bytes(&s), Err(mock_acp::Error::Unknown));
    only_initialize(&h);
}

#[cfg(unix)]
#[test]
fn isolated_child_reads_one_initialize_and_exits_one_without_a_reply() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let s = scope();
    let mut starts = 0;
    let (mut h, wire) = Handshake::start(grant(&s, Open::New), launch(), 0, 100, || {
        starts += 1;
        MockPipe::new(s.clone())
    })
    .unwrap();
    let request = wire.into_bytes(&s).unwrap();
    // Shell builtins only. The pipe on stderr carries a test assertion, never a
    // diagnostic input. No client binary, config, inherited environment or files.
    let mut child = Command::new("/bin/sh")
        .env_clear()
        .current_dir("/")
        .args([
            "-c",
            r#"
            IFS= read -r line || exit 2
            printf '%s\n' "$line" >&2
            if IFS= read -r extra || [ -n "$extra" ]; then exit 3; fi
            exit 1
        "#,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&request).unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(starts, 1);
    assert_eq!(output.stderr, request);
    assert!(output.stdout.is_empty());
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        h.observe(&s, 1, Input::Exited(output.status.code())),
        Ok(Status::Failed(Failure::Exited(Some(1))))
    );
    only_initialize(&h);
}
