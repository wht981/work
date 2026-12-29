//! Public Core, temporary SQLite and the same counting ports as J08.
#[path = "conversation_journey/baseline.rs"]
mod baseline;
#[path = "conversation_journey/fixture.rs"]
mod fixture;
#[path = "conversation_journey/ports.rs"]
mod ports;

use fixture::*;
use ports::Wire;
use records::chat::{AttemptState, SendRequest, SendVerdict};
use records::compose::SessionPrincipal;
use records::Core;

fn new_grant(core: &Core, s: &SessionPrincipal, t: &Turn, name: &str) -> String {
    let mut next = scope(s, t);
    next.id = name.into();
    approve(core, s, t, next).unwrap()
}

fn refused(db: &Scratch, s: &SessionPrincipal) -> Turn {
    let mut core = db.open();
    let mut port = Wire {
        refuse_lease: true,
        ..Default::default()
    };
    let t = ready(&mut core, s, &mut port);
    assert_eq!(
        send(&core, s, &mut port, &t.req).unwrap(),
        SendVerdict::Attempt(AttemptState::NotSent)
    );
    assert_eq!(port.counts(), [1, 0, 0, 0]);
    t
}

#[test]
fn ordinary_send_cannot_bypass_confirmation() {
    let db = Scratch::new();
    let s = user("a");
    let t = refused(&db, &s);
    let core = db.open();
    new_grant(&core, &s, &t, "again");
    let req = SendRequest {
        request_id: "another".into(),
        ..t.req
    };
    let mut wire = Wire::default();
    let result = send(&core, &s, &mut wire, &req);
    assert_eq!(wire.counts(), [0; 4], "{result:?}");
    assert!(result.is_err());
    assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 1);
    assert_eq!(
        db.count("SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL"),
        1
    );
}

fn request(t: &Turn, id: &str) -> SendRequest {
    SendRequest {
        request_id: id.into(),
        ..t.req.clone()
    }
}

fn retry(
    core: &Core,
    s: &SessionPrincipal,
    wire: &mut Wire,
    req: &SendRequest,
    original: &str,
    grant: &str,
    confirmed: bool,
) -> records::chat::ChatResult<SendVerdict> {
    core.with_chat(s, CLOCK, Some(wire), None, |c| {
        c.retry_message(req, original, grant, confirmed)
    })
}

fn read_run(core: &Core, s: &SessionPrincipal, req: &SendRequest) -> handoff::api::execution::Run {
    let mut runs = core
        .execution_read_run(
            &caller(s),
            &handoff::api::execution::ReadRun {
                request_id: Some(format!("{}:submit", req.request_id)),
                run_id: None,
                message_id: None,
            },
        )
        .unwrap()
        .runs;
    assert_eq!(runs.len(), 1);
    runs.pop().unwrap()
}

fn ledger(db: &Scratch) -> [i64; 4] {
    [
        db.count("SELECT count(*) FROM chat_attempts"),
        db.count("SELECT count(*) FROM dispatch_run"),
        db.count("SELECT count(*) FROM compose_attempt_link"),
        db.count("SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL"),
    ]
}

#[test]
fn w7_s09_normal() {
    let db = Scratch::new();
    let s = user("a");
    let t = refused(&db, &s);
    let old = &t.req.request_id;
    let original = run(&db.open(), &s, &t);
    assert_eq!(original.state, "not_sent");
    let saved = checkpoint(&db.open(), &s, &t.req.chat_id, "另一条草稿 🌱");
    new_grant(&db.open(), &s, &t, "also-live");
    let grant = new_grant(&db.open(), &s, &t, "fresh");
    let req = request(&t, "manual");

    let core = db.open();
    assert_eq!(draft(&core, &s, &req.chat_id), saved);
    assert_eq!(ledger(&db), [1; 4]);
    let barrier = std::sync::Barrier::new(2);
    let clicks = std::thread::scope(|scope| {
        let handles = [db.open(), db.open()].map(|peer| {
            let (barrier, s, req, grant) = (&barrier, &s, &req, &grant);
            scope.spawn(move || {
                let mut wire = Wire::default();
                barrier.wait();
                let result = retry(&peer, s, &mut wire, req, old, grant, true);
                (result, wire.counts(), wire.sends)
            })
        });
        handles.map(|h| h.join().unwrap())
    });
    let mut counts = [0; 4];
    let mut sends = Vec::new();
    for (result, calls, sent) in clicks {
        assert_eq!(result.unwrap(), SendVerdict::Attempt(AttemptState::Unknown));
        for (total, n) in counts.iter_mut().zip(calls) {
            *total += n;
        }
        sends.extend(sent);
    }
    assert_eq!(counts, [1; 4]);
    assert_eq!(ledger(&db), [2; 4]);
    let new = read_run(&core, &s, &req);
    assert_eq!(new.retry_of.as_deref(), Some(original.id.as_str()));
    assert_eq!(new.parent_run_id, None);
    assert_eq!(new.grant_id, grant);
    assert_ne!(new.grant_id, original.grant_id);
    assert_eq!(sends[0].run_id, new.id);
    assert_eq!(sends[0].content_ref, scope(&s, &t).content_ref);
    assert_eq!(sends[0].route_ref, t.route.id);
    drop(core);
    let core = db.open();
    let mut replay = Wire::default();
    assert_eq!(read_run(&core, &s, &t.req), original);
    assert_eq!(read_run(&core, &s, &req), new);
    assert_eq!(
        retry(&core, &s, &mut replay, &req, old, &grant, true).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(
        send(&core, &s, &mut replay, &t.req).unwrap(),
        SendVerdict::Attempt(AttemptState::NotSent)
    );
    assert_eq!(replay.counts(), [0; 4]);
    assert_eq!(draft(&core, &s, &req.chat_id), saved);
    assert_eq!(
        page(&core, &s, &req.chat_id, 10, None).messages,
        [t.message]
    );
    assert_eq!(ledger(&db), [2; 4]);
}

#[test]
fn w7_s09_reject() {
    use handoff::api::code;
    let db = Scratch::new();
    let s = user("a");
    let t = refused(&db, &s);
    let old = &t.req.request_id;
    let core = db.open();
    let original = run(&core, &s, &t);
    let req = request(&t, "manual");
    let mut wire = Wire::default();
    assert_eq!(
        retry(&core, &s, &mut wire, &req, old, &original.grant_id, true)
            .unwrap_err()
            .code,
        code::AUTHORIZATION_SPENT
    );
    let grant = new_grant(&core, &s, &t, "fresh");
    assert!(retry(&core, &s, &mut wire, &req, old, &grant, false).is_err());
    assert!(retry(&core, &s, &mut wire, &req, old, &original.grant_id, true).is_err());
    assert!(retry(&core, &s, &mut wire, &req, "missing", &grant, true).is_err());
    assert_eq!(
        retry(&core, &s, &mut wire, &t.req, old, &grant, true)
            .unwrap_err()
            .code,
        code::REQUEST_MISMATCH
    );
    for denied in [
        user("b"),
        s.clone().as_bot_actor(s.actor_id()),
        s.clone().with_manager(true),
        s.clone().without_permission("write"),
        s.clone().without_permission("execute"),
        s.clone().without_permission("disclose"),
        s.clone().with_grant_expiry(2, CLOCK),
    ] {
        assert!(retry(&core, &denied, &mut wire, &req, old, &grant, true).is_err());
    }
    assert_eq!(ledger(&db), [1; 4]);
    assert_eq!(wire.counts(), [0; 4]);
    retry(&core, &s, &mut wire, &req, old, &grant, true).unwrap();
    assert_eq!(wire.counts(), [1; 4]);

    let mut wrong = req.clone();
    wrong.thread.push('x');
    for (r, origin, permit) in [
        (&wrong, old.as_str(), &grant),
        (&req, "another", &grant),
        (&req, old, &original.grant_id),
    ] {
        assert_eq!(
            retry(&core, &s, &mut wire, r, origin, permit, true)
                .unwrap_err()
                .code,
            code::REQUEST_MISMATCH
        );
    }
    assert_eq!(
        send(&core, &s, &mut wire, &req).unwrap_err().code,
        code::REQUEST_MISMATCH
    );
    let next = request(&t, "again");
    let newer = new_grant(&core, &s, &t, "newer");
    let mut lookup = ports::Lookup {
        reply: Some(wire.receipt(0, "accepted")),
        ..Default::default()
    };
    for state in ["unknown", "accepted"] {
        if state == "accepted" {
            core.with_chat(&s, CLOCK, None, Some(&mut lookup), |chat| {
                assert_eq!(
                    chat.reconcile(&s.chat_auth(), &req.request_id, "query")
                        .unwrap()
                        .state,
                    AttemptState::Accepted
                );
            });
        }
        assert_eq!(read_run(&core, &s, &req).state, state);
        for origin in [old, &req.request_id] {
            assert!(retry(&core, &s, &mut wire, &next, origin, &newer, true).is_err());
        }
        assert_eq!(ledger(&db), [2; 4]);
        assert_eq!(wire.counts(), [1; 4]);
    }
    assert_eq!(lookup.calls.len(), 1);
}

#[test]
fn missing_evidence_or_failed_link_rolls_back_the_whole_retry() {
    for fault in [
        "DELETE FROM dispatch_receipt",
        "UPDATE dispatch_receipt SET run_revision=run_revision-1",
        "UPDATE dispatch_receipt SET account_id='other'",
        "UPDATE dispatch_receipt SET evidence_id=''",
        "UPDATE dispatch_run SET state='accepted'",
        "UPDATE dispatch_run SET generation=generation+1",
        "UPDATE chat_attempts SET state='unknown'",
        "UPDATE chat_messages SET text='other'",
        "CREATE TRIGGER cut BEFORE UPDATE OF retry_of ON dispatch_run
         BEGIN SELECT RAISE(ABORT,'retry link fault'); END",
        "CREATE TRIGGER cut BEFORE INSERT ON chat_requests
         BEGIN SELECT RAISE(ABORT,'dedup fault'); END",
    ] {
        let db = Scratch::new();
        let s = user("a");
        let t = refused(&db, &s);
        let req = request(&t, "manual");
        let core = db.open();
        let grant = new_grant(&core, &s, &t, "fresh");
        core.execution_set_scope_limit("fresh", 1).unwrap();
        let before = core.execution_events().unwrap();
        rusqlite::Connection::open(&db.0)
            .unwrap()
            .execute_batch(fault)
            .unwrap();
        let mut wire = Wire::default();
        let result = retry(&core, &s, &mut wire, &req, &t.req.request_id, &grant, true);
        assert!(result.is_err(), "{fault}: {result:?}");
        assert_eq!(wire.counts(), [0; 4]);
        assert_eq!(ledger(&db), [1; 4]);
        assert_eq!(core.execution_events().unwrap(), before);
        assert_eq!(db.count("SELECT remaining FROM dispatch_scope_limit"), 1);
        assert_eq!(
            db.count("SELECT count(*) FROM chat_requests WHERE request_id='manual'"),
            0
        );
        if fault.starts_with("CREATE TRIGGER") {
            rusqlite::Connection::open(&db.0)
                .unwrap()
                .execute_batch("DROP TRIGGER cut")
                .unwrap();
            retry(&core, &s, &mut wire, &req, &t.req.request_id, &grant, true).unwrap();
            assert_eq!(wire.counts(), [1; 4]);
            assert_eq!(ledger(&db), [2; 4]);
            assert_eq!(db.count("SELECT remaining FROM dispatch_scope_limit"), 0);
        }
    }
}

fn interrupt_acquire() {
    std::panic::panic_any("after registration")
}

#[test]
fn interrupted_retry_is_linked_before_acquire_and_never_resumes() {
    let db = Scratch::new();
    let s = user("a");
    let t = refused(&db, &s);
    let old = &t.req.request_id;
    let original = run(&db.open(), &s, &t);
    let req = request(&t, "manual");
    let grant = new_grant(&db.open(), &s, &t, "fresh");
    let mut wire = Wire {
        on_acquire: Some(interrupt_acquire),
        ..Default::default()
    };
    let cut = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        retry(&db.open(), &s, &mut wire, &req, old, &grant, true)
    }));
    assert_eq!(
        cut.unwrap_err().downcast_ref::<&str>(),
        Some(&"after registration")
    );
    assert_eq!(wire.counts(), [1, 0, 0, 0]);
    let core = db.open();
    let pending = read_run(&core, &s, &req);
    assert_eq!(pending.retry_of, Some(original.id));
    assert_eq!(pending.state, "unknown");
    assert_eq!(
        retry(&core, &s, &mut wire, &req, old, &grant, true).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(ledger(&db), [2; 4]);
    assert_eq!(wire.counts(), [1, 0, 0, 0]);
}

#[test]
fn reconciled_zero_send_requires_approval_after_proof() {
    let db = Scratch::new();
    let s = user("a");
    let mut wire = Wire {
        on_acquire: Some(interrupt_acquire),
        ..Default::default()
    };
    let t = ready(&mut db.open(), &s, &mut wire);
    let cut = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        send(&db.open(), &s, &mut wire, &t.req)
    }));
    assert_eq!(
        cut.unwrap_err().downcast_ref::<&str>(),
        Some(&"after registration")
    );
    assert_eq!(wire.counts(), [1, 0, 0, 0]);
    let old = &t.req.request_id;
    let req = request(&t, "manual");
    let core = db.open();
    let early = new_grant(&core, &s, &t, "early");
    let a = &wire.acquisitions[0];
    let mut lookup = ports::Lookup {
        reply: Some(records::dispatch::ReceiptObservation {
            source_id: a.source_id.clone(),
            account_id: a.account_id.clone(),
            profile_id: a.profile_id.clone(),
            route_id: a.route_ref.clone(),
            run_id: a.run_id.clone(),
            generation: a.generation,
            native_object_id: "lookup".into(),
            native_run_id: None,
            event_id: "zero".into(),
            target_version: a.target_version.clone(),
            kind: "not_sent".into(),
            evidence_id: "zero-proof".into(),
            observed_at: NOW.into(),
            run_revision: Some(1),
        }),
        ..Default::default()
    };
    core.with_chat(&s, CLOCK, None, Some(&mut lookup), |chat| {
        assert_eq!(
            chat.reconcile(&s.chat_auth(), old, "check").unwrap().state,
            AttemptState::NotSent
        );
    });
    assert_eq!(lookup.calls.len(), 1);
    let mut next = Wire::default();
    assert!(retry(&core, &s, &mut next, &req, old, &early, true).is_err());
    assert_eq!(next.counts(), [0; 4]);
    assert_eq!(ledger(&db), [1; 4]);
    // The premature approval stays live and cannot block the correct one.
    let fresh = new_grant(&core, &s, &t, "fresh");
    assert!(retry(&core, &s, &mut next, &req, old, &early, true).is_err());
    assert_eq!(next.counts(), [0; 4]);
    assert_eq!(ledger(&db), [1; 4]);
    retry(&core, &s, &mut next, &req, old, &fresh, true).unwrap();
    assert_eq!(next.acquisitions[0].grant_id, fresh);
    assert_eq!(next.counts(), [1; 4]);
    assert_eq!(read_run(&core, &s, &req).retry_of.as_ref(), Some(&a.run_id));
}

#[test]
fn a_second_zero_send_can_only_be_retried_from_the_latest_attempt() {
    let db = Scratch::new();
    let s = user("a");
    let t = refused(&db, &s);
    let core = db.open();
    let first = request(&t, "first");
    let grant = new_grant(&core, &s, &t, "approved-once");
    let mut refused = Wire {
        refuse_lease: true,
        ..Default::default()
    };
    assert_eq!(
        retry(
            &core,
            &s,
            &mut refused,
            &first,
            &t.req.request_id,
            &grant,
            true
        )
        .unwrap(),
        SendVerdict::Attempt(AttemptState::NotSent)
    );
    assert_eq!(refused.counts(), [1, 0, 0, 0]);
    let second = request(&t, "second");
    let newer = new_grant(&core, &s, &t, "approved-twice");
    let mut port = Wire::default();
    assert!(retry(
        &core,
        &s,
        &mut port,
        &second,
        &t.req.request_id,
        &newer,
        true
    )
    .is_err());
    assert_eq!(port.counts(), [0; 4]);
    assert_eq!(ledger(&db), [2; 4]);
    retry(
        &core,
        &s,
        &mut port,
        &second,
        &first.request_id,
        &newer,
        true,
    )
    .unwrap();
    assert_eq!(port.counts(), [1; 4]);
    assert_eq!(
        read_run(&core, &s, &second).retry_of,
        Some(read_run(&core, &s, &first).id)
    );
}

#[test]
fn retry_selects_second_of_two_live_approvals() {
    retry_with_two_grants(true);
}

#[test]
fn retry_selects_first_of_two_live_approvals() {
    retry_with_two_grants(false);
}

fn retry_with_two_grants(pick_second: bool) {
    let db = Scratch::new();
    let s = user("a");
    let t = refused(&db, &s);
    let core = db.open();
    let original = run(&core, &s, &t);
    let first = new_grant(&core, &s, &t, "first-live");
    let second = new_grant(&core, &s, &t, "second-live");
    let (chosen, other) = if pick_second {
        (&second, &first)
    } else {
        (&first, &second)
    };
    let mut wire = Wire::default();
    let req = request(&t, "manual");
    let old = &t.req.request_id;
    assert_ne!(first, second);
    for id in ["missing", original.grant_id.as_str()] {
        assert!(retry(&core, &s, &mut wire, &req, old, id, true).is_err());
    }
    assert!(retry(&core, &s, &mut wire, &req, old, chosen, false).is_err());
    let denied = s.clone().without_permission("execute");
    assert!(retry(&core, &denied, &mut wire, &req, old, chosen, true).is_err());
    assert_eq!(wire.counts(), [0; 4]);
    assert_eq!(ledger(&db), [1; 4]);
    for _ in 0..2 {
        let result = retry(&core, &s, &mut wire, &req, old, chosen, true);
        assert_eq!(
            wire.counts(),
            [1; 4],
            "selected {chosen}, result {result:?}, ledger {:?}",
            ledger(&db)
        );
        assert_eq!(result.unwrap(), SendVerdict::Attempt(AttemptState::Unknown));
    }
    let new = read_run(&core, &s, &req);
    assert_eq!(&new.grant_id, chosen);
    assert_eq!(read_run(&core, &s, &t.req), original);
    assert_eq!(new.retry_of, Some(original.id));
    assert_eq!(
        retry(&core, &s, &mut wire, &req, old, other, true)
            .unwrap_err()
            .code,
        handoff::api::code::REQUEST_MISMATCH
    );
    assert_eq!(wire.counts(), [1; 4]);
    assert_eq!(ledger(&db), [2; 4]);
    assert_eq!(&wire.acquisitions[0].grant_id, chosen);
    let remaining: String =
        rusqlite::Connection::open_with_flags(&db.0, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap()
            .query_row(
                "SELECT g.id FROM dispatch_grant g JOIN compose_grant_binding b
               ON b.grant_id=g.id AND b.scope_id=g.scope_id
             WHERE g.revoked=0 AND g.spent_by IS NULL AND g.revision=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
    assert_eq!(&remaining, other);
}

#[test]
fn ordinary_send_rejects_two_live_approvals_before_first_attempt() {
    let db = Scratch::new();
    let s = user("a");
    let mut core = db.open();
    let mut wire = Wire::default();
    let t = ready(&mut core, &s, &mut wire);
    new_grant(&core, &s, &t, "also-live");
    assert!(send(&core, &s, &mut wire, &t.req).is_err());
    assert_eq!(wire.counts(), [0; 4]);
    assert_eq!(ledger(&db), [0; 4]);
    assert_eq!(
        db.count("SELECT count(*) FROM dispatch_grant WHERE revoked=0"),
        2
    );
}

#[test]
fn retry_never_substitutes_another_approval_for_a_denied_grant() {
    let db = Scratch::new();
    let s = user("a");
    let t = refused(&db, &s);
    let core = db.open();
    let old = &t.req.request_id;
    let req = request(&t, "manual");
    let mut wire = Wire::default();
    let live = new_grant(&core, &s, &t, "live");
    let limited = new_grant(&core, &s, &t, "limited");
    core.execution_set_scope_limit("limited", 0).unwrap();
    let revoked = new_grant(&core, &s, &t, "withdrawn");
    core.execution_revoke_grant(
        &caller(&s),
        NOW,
        &handoff::api::execution::RevokeExecutionGrant {
            request_id: "withdraw".into(),
            expected_revision: 1,
            grant_id: revoked.clone(),
        },
    )
    .unwrap();
    let before = core.execution_events().unwrap();
    for grant in [&limited, &revoked] {
        assert!(retry(&core, &s, &mut wire, &req, old, grant, true).is_err());
        assert_eq!(wire.counts(), [0; 4]);
        assert_eq!(ledger(&db), [1; 4]);
        assert_eq!(core.execution_events().unwrap(), before);
    }
    retry(&core, &s, &mut wire, &req, old, &live, true).unwrap();
    assert_eq!(wire.counts(), [1; 4]);
    assert_eq!(read_run(&core, &s, &req).grant_id, live);
    assert_eq!(ledger(&db), [2; 4]);
}
