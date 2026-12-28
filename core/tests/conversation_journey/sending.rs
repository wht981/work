use super::{
    fixture::*,
    ports::{Catalog, Wire},
};
use handoff::api::code;
use records::{
    chat::{AttemptState, SendVerdict},
    compose::SessionPrincipal,
    Core,
};
use std::{sync::Barrier, thread};

fn unapproved(core: &mut Core, s: &SessionPrincipal, wire: &mut Wire) -> Turn {
    let mut chat = create(core, s, wire, "independent");
    let mut catalog = Catalog::default();
    let dir = directory(core, s, &chat, &mut catalog);
    assert_eq!(catalog.reads.len(), 1);
    assert_eq!(dir.caps.model_ids, ["A", "B"]);
    let t = turn(core, s, &mut chat, &dir, "A");
    checkpoint(core, s, &chat.id, "draft after selection");
    t
}

// Both J10 cases start with one unspent approval and no previous writer.
// Revoke only the source read grant, keeping the caller and execute unchanged.
pub fn first_send_with_read_grant(revoke: bool) {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire::default();
    let s = user("a");
    let t = ready(&mut core, &s, &mut wire);
    let unused = "SELECT count(*) FROM dispatch_grant WHERE spent_by IS NULL";
    let spent = "SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL";
    let ledger = || {
        [
            db.count("SELECT count(*) FROM chat_attempts"),
            db.count("SELECT count(*) FROM dispatch_run"),
            db.count(spent),
        ]
    };
    assert_eq!(db.count(unused), 1);
    assert_eq!(ledger(), [0; 3]);
    assert_eq!(wire.counts(), [0; 4]);
    if revoke {
        assert!(core
            .execution_revoke_read_grant(&format!("read-{}", s.profile_id()))
            .unwrap());
    }
    let result = send(&core, &s, &mut wire, &t.req);
    if revoke {
        assert_eq!((wire.counts(), ledger()), ([0; 4], [0; 3]), "{result:?}");
        assert_eq!(db.count(unused), 1);
        assert!(!matches!(result, Ok(SendVerdict::Attempt(_))));
    } else {
        assert_eq!(result.unwrap(), SendVerdict::Attempt(AttemptState::Unknown));
        assert_sent(&core, &s, &t, &wire, 0, "A");
        assert_eq!(ledger(), [1; 3]);
        assert_eq!(db.count(unused), 0);
    }
}

#[test]
fn v7_j01_normal() {
    let db = Scratch::new();
    let mut core = db.open();
    let s = user("a");
    let mut wire = Wire::default();
    let t = unapproved(&mut core, &s, &mut wire);
    assert!(observe(&core, &s, &t.obs));
    drop(core);
    let reopened = db.open();
    assert_eq!(
        draft(&reopened, &s, &t.req.chat_id).text,
        "draft after selection"
    );
    assert_eq!(
        page(&reopened, &s, &t.req.chat_id, 10, None).messages,
        [t.message]
    );
    assert_eq!(wire.counts(), [0; 4]);
    assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 0);
}

#[test]
fn v7_j01_reject() {
    let db = Scratch::new();
    let mut core = db.open();
    let s = user("a");
    let mut wire = Wire::default();
    let t = unapproved(&mut core, &s, &mut wire);
    assert!(observe(&core, &s, &t.obs));
    assert_eq!(
        send(&core, &s, &mut wire, &t.req).unwrap_err().code,
        code::NOT_PERMITTED
    );
    assert_eq!(wire.counts(), [0; 4]);
    assert_eq!(db.count("SELECT count(*) FROM chat_attempts"), 0);
    assert_eq!(
        draft(&core, &s, &t.req.chat_id).text,
        "draft after selection"
    );
    approve(&core, &s, &t, scope(&s, &t)).unwrap();
    send(&core, &s, &mut wire, &t.req).unwrap();
    assert_eq!(wire.counts(), [1; 4]);
}

pub fn assert_sent(
    core: &Core,
    s: &SessionPrincipal,
    t: &Turn,
    wire: &Wire,
    index: usize,
    model: &str,
) {
    assert_eq!(wire.counts(), [index + 1; 4]);
    let a = &wire.acquisitions[index];
    let w = &wire.sends[index];
    let r = run(core, s, t);
    assert_eq!(
        (&a.source_id[..], &a.account_id[..], &a.profile_id[..]),
        (s.source_id(), s.account_id(), s.profile_id())
    );
    assert_eq!(a.capability_revision, t.obs.revision);
    assert_eq!(a.grant_id, r.grant_id);
    assert_eq!(a.run_id, r.id);
    assert_eq!(w.run_id, r.id);
    assert_eq!(w.route_ref, t.route.id);
    assert_eq!(w.generation, t.obs.generation);
    assert_eq!(t.route.model_id.as_deref(), Some(model));
    assert_eq!(w.target_id, t.message.id);
    assert_eq!(w.target_version, t.message.revision.to_string());
    assert_eq!(
        w.content_ref,
        format!("{}@{}", t.message.id, t.message.revision)
    );
}

#[test]
fn v7_j02_normal() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire::default();
    let a = user("one");
    let b = user("two");
    let first = ready(&mut core, &a, &mut wire);
    let second = ready(&mut core, &b, &mut wire);
    for (index, (s, t)) in [(&b, &second), (&a, &first)].into_iter().enumerate() {
        send(&core, s, &mut wire, &t.req).unwrap();
        assert_sent(&core, s, t, &wire, index, "A");
    }
    assert_ne!(first.route.id, second.route.id);
    assert_eq!(wire.counts(), [2; 4]);
}

#[test]
fn v7_j02_reject() {
    let mut leaks = vec![];
    for defect in [
        "partial", "expired", "account", "source", "profile", "route", "content", "revision",
        "target", "version",
    ] {
        let db = Scratch::new();
        let mut core = db.open();
        let s = user("a");
        let mut wire = Wire::default();
        let t = unapproved(&mut core, &s, &mut wire);
        let mut obs = t.obs.clone();
        let mut frozen = scope(&s, &t);
        let mut sender = s.clone();
        match defect {
            "partial" => obs.complete = false,
            "expired" => obs.expires_at = CLOCK,
            "source" => sender = principal("other", s.account_id(), s.profile_id()),
            "account" => sender = principal(s.source_id(), "other", s.profile_id()),
            "profile" => sender = principal(s.source_id(), s.account_id(), "other"),
            "version" => frozen.target_version = "2".into(),
            "route" => frozen.route_ref = "other-route".into(),
            "content" => frozen.content_ref.push_str("-stale"),
            "revision" => frozen.capability_revision += 1,
            "target" => frozen.target_id = "other-message".into(),
            _ => unreachable!(),
        }
        assert_eq!(
            observe(&core, &s, &obs),
            !matches!(defect, "partial" | "expired")
        );
        // Inconsistent scopes may be rejected at binding or submission.
        // A setup failure cannot count as a safe send.
        if let Err(err) = approve(&core, &s, &t, frozen) {
            assert!(
                matches!(
                    defect,
                    "route" | "content" | "revision" | "target" | "version"
                ),
                "{defect}: {err:?}"
            );
            assert!(
                matches!(
                    err.code.as_str(),
                    code::INVALID
                        | code::NOT_PERMITTED
                        | code::TARGET_MISMATCH
                        | code::REVISION_MISMATCH
                ),
                "{defect}: {err:?}"
            );
        }
        let verdict = send(&core, &sender, &mut wire, &t.req);
        if wire.counts() != [0; 4]
            || matches!(verdict, Ok(SendVerdict::Attempt(_)))
            || db.count("SELECT count(*) FROM dispatch_run") != 0
            || db.count("SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL") != 0
        {
            leaks.push((defect, wire.counts(), verdict));
        }
        assert_eq!(
            draft(&core, &s, &t.req.chat_id).text,
            "draft after selection"
        );
    }
    assert!(leaks.is_empty(), "unexpected dispatch {leaks:?}");
}

#[test]
fn v7_j03_normal() {
    let db = Scratch::new();
    let mut core = db.open();
    let mut wire = Wire::default();
    let s = user("a");
    let t = ready(&mut core, &s, &mut wire);
    send(&core, &s, &mut wire, &t.req).unwrap();
    drop(core);
    let core = db.open();
    let original = run(&core, &s, &t);
    assert_eq!(
        send(&core, &s, &mut wire, &t.req).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(run(&core, &s, &t), original);
    assert_eq!(wire.counts(), [1; 4]);
    assert_eq!(db.count("SELECT count(*) FROM chat_attempts"), 1);
    assert_eq!(db.count("SELECT count(*) FROM dispatch_grant g JOIN dispatch_run r ON g.spent_by=r.id AND r.grant_id=g.id JOIN compose_attempt_link l ON l.run_id=r.id"),1);
}

#[test]
fn v7_j03_reject() {
    let db = Scratch::new();
    let s = user("a");
    let t = ready(&mut db.open(), &s, &mut Wire::default());
    let barrier = Barrier::new(2);
    let (one, two) = (db.open(), db.open());
    let click = |core: Core| {
        let mut wire = Wire::default();
        barrier.wait();
        let result = send(&core, &s, &mut wire, &t.req);
        (result, wire.counts())
    };
    let (a, b) = thread::scope(|scope| {
        let other = scope.spawn(|| click(one));
        (click(two), other.join().unwrap())
    });
    assert!(
        matches!(a.0, Ok(SendVerdict::Attempt(AttemptState::Unknown)))
            || matches!(b.0, Ok(SendVerdict::Attempt(AttemptState::Unknown)))
    );
    assert!(
        [([1; 4], [0; 4]), ([0; 4], [1; 4])].contains(&(a.1, b.1)),
        "{a:?} {b:?}"
    );
    let mut altered = t.req.clone();
    altered.thread.push_str("-other");
    let mut wire = Wire::default();
    assert_eq!(
        send(&db.open(), &s, &mut wire, &altered).unwrap_err().code,
        code::REQUEST_MISMATCH
    );
    assert_eq!(wire.counts(), [0; 4]);
    assert_eq!(db.count("SELECT count(*) FROM chat_attempts"), 1);
    assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 1);
    assert_eq!(
        db.count("SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL"),
        1
    );

    // A SQLite abort at registration is a fault, never a substitute for Core writes.
    let db = Scratch::new();
    let t = ready(&mut db.open(), &s, &mut wire);
    rusqlite::Connection::open(&db.0).unwrap().execute_batch(
        "CREATE TRIGGER registration_fault BEFORE INSERT ON dispatch_run BEGIN SELECT RAISE(ABORT,'V7 register'); END;"
    ).unwrap();
    let result = send(&db.open(), &s, &mut wire, &t.req);
    assert_eq!(wire.counts(), [0; 4]);
    assert_eq!(
        db.count("SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL"),
        0
    );
    assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 0);
    assert_eq!(
        db.count("SELECT count(*) FROM chat_attempts"),
        0,
        "{result:?}"
    );
    assert_eq!(db.count("SELECT count(*) FROM compose_key_reservation"), 0);
    assert_eq!(db.count("SELECT count(*) FROM compose_attempt_link"), 0);
    rusqlite::Connection::open(&db.0)
        .unwrap()
        .execute_batch("DROP TRIGGER registration_fault")
        .unwrap();
    send(&db.open(), &s, &mut wire, &t.req).unwrap();
    assert_eq!(wire.counts(), [1; 4]);
}
