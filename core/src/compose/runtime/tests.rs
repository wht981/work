use super::{
    negotiate, Binding, Capabilities, Channel, Origin, ReadOnly, Refusal, RequestId, LOOKUP,
};
use crate::compose::SessionPrincipal;
use crate::dispatch::{ReceiptObservation, ReconcilePort, ReconcileRequest};
use crate::{Core, Outcome};
use handoff::{decode, FinishArgs, Lease, NoArgs, SaveArgs, Selection};
use serde_json::json;
use std::io;

fn reader() -> SessionPrincipal {
    SessionPrincipal::for_user(
        "user",
        "source",
        "account",
        "profile",
        "archive",
        "scope",
        &["read", "external_read"],
    )
}

fn attempt() -> ReconcileRequest {
    ReconcileRequest {
        run_id: "run-1".into(),
        scope_id: "scope".into(),
        grant_id: "grant".into(),
        source_id: "source".into(),
        account_id: "account".into(),
        profile_id: "profile".into(),
        route_ref: "route".into(),
        generation: 8,
        target_id: "target".into(),
        target_version: "C".into(),
        content_ref: "content".into(),
        origin_id: "origin".into(),
    }
}

fn reply() -> ReceiptObservation {
    ReceiptObservation {
        run_id: "run-1".into(),
        source_id: "source".into(),
        account_id: "account".into(),
        profile_id: "profile".into(),
        route_id: "route".into(),
        generation: 8,
        native_object_id: "object".into(),
        native_run_id: Some("turn-2".into()),
        event_id: "event".into(),
        target_version: "C".into(),
        kind: "accepted".into(),
        evidence_id: "evidence".into(),
        observed_at: "2026-12-25T00:00:00Z".into(),
        run_revision: Some(1),
    }
}

const LEASE: Lease = Lease {
    instance: 2,
    generation: 4,
    id: 11,
};

fn binding(query: &ReconcileRequest) -> Binding<'_> {
    Binding {
        origin: Origin {
            source: "source",
            account: "account",
            profile: "profile",
            lease: &LEASE,
            connection: 9,
            session: "s",
            request: Some(RequestId::Number(7)),
        },
        attempt: query,
        native_object: "object",
        native_run: "turn-2",
    }
}

#[test]
fn v1_manual_selection_and_unauthorized_dispatch_never_start_a_service() {
    let mut core = Core::memory()
        .unwrap()
        .with_ports(mock_pool::PoolStub::default(), mock_codex::Wire::default());
    let mut port = ReadOnly::default();
    assert!(!port.supports_reconcile(&attempt()));
    assert_eq!(port.lookup(&attempt()), None);
    let schema = handoff::descriptor();
    let commands = schema["commands"].as_object().unwrap();
    assert_eq!(commands.len(), 4);
    for name in ["read", "select_report", "save", "finish"] {
        assert!(commands.contains_key(name));
    }
    decode::<NoArgs>(&json!({})).unwrap();
    let reading = core.reading().unwrap();
    assert_eq!(reading.protocol, 1);
    let select =
        decode::<Selection>(&json!({"expected": reading.snapshot.revision, "event":"ime-c"}))
            .unwrap();
    let selected = core.select(select.expected, &select.event).unwrap();
    let change = decode::<SaveArgs>(&json!({"change": {
        "expected": selected.revision, "scene":selected.scene
    }}))
    .unwrap()
    .change;
    let next = core
        .save(change.expected, &change.scene, change.decision.as_ref())
        .unwrap();
    assert_eq!(core.read().unwrap().revision, next);
    assert!(!decode::<FinishArgs>(&json!({"quit": false})).unwrap().quit);
    let req = handoff::sample().request;
    assert_eq!(core.dispatch(&req, 10).unwrap(), Outcome::Denied);
    let counts = |core: &Core<mock_pool::PoolStub, mock_codex::Wire>| {
        (
            core.pool.requests,
            core.pool.starts,
            core.wire.sent.len(),
            core.wire.reads,
        )
    };
    assert_eq!(counts(&core), (0, 0, 0, 0));

    // A positive control on the very same probes makes the zero meaningful.
    core.mock_approve(&req, 20).unwrap();
    let accepted = core.dispatch(&req, 11).unwrap();
    assert!(matches!(accepted, Outcome::Accepted(_)));
    assert_eq!(core.dispatch(&req, 12).unwrap(), accepted);
    assert_eq!(counts(&core), (1, 1, 1, 0));
}

#[test]
fn required_capabilities_fail_closed_and_optional_stop_does_not_grant_execution() {
    let q = attempt();
    for (schema, required) in [(2, LOOKUP), (1, "stop.one"), (1, "unknown")] {
        assert!(matches!(
            negotiate(schema, &[required], &[]),
            Err(Refusal::Unsupported)
        ));
    }
    for caps in [
        Capabilities::default(),
        negotiate(1, &[], &["stop.one"]).unwrap(),
    ] {
        assert!(matches!(
            ReadOnly::bind(caps, &reader(), binding(&q)),
            Err(Refusal::Unsupported)
        ));
    }
    let caps = || negotiate(1, &[LOOKUP], &["stop.one"]).unwrap();
    for permission in ["read", "external_read"] {
        let user = reader().without_permission(permission);
        assert!(matches!(
            ReadOnly::bind(caps(), &user, binding(&q)),
            Err(Refusal::Unsupported)
        ));
    }
    assert!(ReadOnly::bind(caps(), &reader(), binding(&q))
        .unwrap()
        .supports_reconcile(&q));
    let other = ReconcileRequest {
        account_id: "other".into(),
        ..q
    };
    assert!(matches!(
        ReadOnly::bind(caps(), &reader(), binding(&other)),
        Err(Refusal::WrongOrigin)
    ));
}

#[test]
fn wrong_origin_never_consumes_the_directed_reply() {
    let q = attempt();
    let o = binding(&q).origin;
    let mut port = ReadOnly::bind(
        negotiate(1, &[], &[LOOKUP]).unwrap(),
        &reader(),
        binding(&q),
    )
    .unwrap();
    for wrong in [
        Origin {
            source: "other",
            ..o
        },
        Origin {
            account: "other",
            ..o
        },
        Origin {
            profile: "other",
            ..o
        },
        Origin {
            lease: &Lease {
                instance: 3,
                ..LEASE
            },
            ..o
        },
        Origin {
            lease: &Lease {
                generation: 3,
                ..LEASE
            },
            ..o
        },
        Origin {
            lease: &Lease { id: 10, ..LEASE },
            ..o
        },
        Origin { connection: 8, ..o },
        Origin {
            session: "other",
            ..o
        },
        Origin {
            request: Some(RequestId::Number(8)),
            ..o
        },
        Origin {
            request: Some(RequestId::Text("7")),
            ..o
        },
        Origin { request: None, ..o },
    ] {
        assert_eq!(port.observe(wrong, reply()), Err(Refusal::WrongOrigin));
    }
    for wrong in [
        ReceiptObservation {
            run_id: "other".into(),
            ..reply()
        },
        ReceiptObservation {
            account_id: "other".into(),
            ..reply()
        },
        ReceiptObservation {
            route_id: "other".into(),
            ..reply()
        },
        ReceiptObservation {
            generation: 9,
            ..reply()
        },
        ReceiptObservation {
            target_version: "B".into(),
            ..reply()
        },
        ReceiptObservation {
            native_object_id: "other".into(),
            ..reply()
        },
        ReceiptObservation {
            native_run_id: None,
            ..reply()
        },
        ReceiptObservation {
            native_run_id: Some("latest".into()),
            ..reply()
        },
    ] {
        assert_eq!(port.observe(o, wrong), Err(Refusal::WrongOrigin));
    }
    assert_eq!(port.lookup(&q), None);
    port.observe(o, reply()).unwrap();
    assert_eq!(port.observe(o, reply()), Err(Refusal::Unsupported));
    let other = ReconcileRequest {
        grant_id: "other".into(),
        ..attempt()
    };
    assert_eq!(port.lookup(&other), None);
    assert_eq!(port.lookup(&q), Some(reply()));
    assert_eq!(port.observe(o, reply()), Err(Refusal::Unsupported));
    assert_eq!(port.lookup(&q), None);
}

#[test]
fn lease_loss_stops_short_reads_without_consuming_bytes_or_claiming_exit() {
    let mut channel = Channel {
        lease: &LEASE,
        reader: &b"abc"[..],
    };
    let mut buf = [0; 2];
    assert_eq!(channel.read(Some(&LEASE), &mut buf).unwrap(), 2);
    assert_eq!(&buf, b"ab");
    let replaced = Lease {
        generation: 5,
        ..LEASE
    };
    for current in [None, Some(&replaced)] {
        assert_eq!(
            channel.read(current, &mut buf).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }
    assert_eq!(channel.reader, b"c");
    let mut channel = Channel {
        lease: &replaced,
        reader: &b"d"[..],
    };
    assert_eq!(channel.read(Some(&replaced), &mut buf).unwrap(), 1);
    assert_eq!(buf[0], b'd');
    assert_eq!(channel.read(Some(&replaced), &mut buf).unwrap(), 0);
}

#[test]
fn nonblocking_read_is_distinct_from_end_of_stream() {
    struct Pending;
    impl io::Read for Pending {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::WouldBlock.into())
        }
    }
    let mut channel = Channel {
        lease: &LEASE,
        reader: Pending,
    };
    assert_eq!(
        channel.read(Some(&LEASE), &mut [0]).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}
