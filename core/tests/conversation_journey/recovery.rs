use super::{
    fixture::*,
    ports::{Lookup, Wire},
};
use records::chat::{AttemptState, SendVerdict};
use std::panic::{catch_unwind, AssertUnwindSafe};

#[test]
fn v7_j08_normal() {
    let s = user("a");
    for refused in [true, false] {
        let db = Scratch::new();
        let mut core = db.open();
        let mut wire = Wire {
            refuse_lease: refused,
            ..Default::default()
        };
        let t = ready(&mut core, &s, &mut wire);
        let sent = send(&core, &s, &mut wire, &t.req).unwrap();
        let saved = checkpoint(&core, &s, &t.req.chat_id, "new draft");
        drop(core);
        let core = db.open();
        assert_eq!(draft(&core, &s, &t.req.chat_id), saved);
        let original = run(&core, &s, &t);
        assert_eq!(send(&core, &s, &mut wire, &t.req).unwrap(), sent);
        let mut lookup = Lookup::default();
        if refused {
            assert_eq!(wire.counts(), [1, 0, 0, 0]);
            assert_eq!(sent, SendVerdict::Attempt(AttemptState::NotSent));
            assert_eq!(original.state, "not_sent");
        } else {
            assert_eq!(wire.counts(), [1; 4]);
            assert_eq!(original.state, "unknown");
            lookup.reply = Some(wire.receipt(0, "accepted"));
        }
        core.with_chat(&s, CLOCK, None, Some(&mut lookup), |chat| {
            let q = chat
                .reconcile(&s.chat_auth(), &t.req.request_id, "query")
                .unwrap();
            assert_eq!(q.queried, !refused);
            assert_eq!(
                q.state,
                if refused {
                    AttemptState::NotSent
                } else {
                    AttemptState::Accepted
                }
            );
            assert!(
                !chat
                    .reconcile(&s.chat_auth(), &t.req.request_id, "query")
                    .unwrap()
                    .queried
            );
            assert_eq!(
                chat.attempt(&t.req.request_id).unwrap().unwrap().writer,
                !refused
            );
        });
        if refused {
            assert!(lookup.calls.is_empty())
        } else {
            assert_eq!(lookup.calls.len(), 1);
            let q = &lookup.calls[0];
            assert_eq!(q.run_id, original.id);
            assert_eq!(q.grant_id, original.grant_id);
            assert_eq!(q.route_ref, t.route.id);
            assert_eq!(q.content_ref, wire.sends[0].content_ref);
            assert_eq!(run(&core, &s, &t).state, "accepted");
            assert_eq!(
                db.count("SELECT count(*) FROM dispatch_run WHERE writer_held=1"),
                1
            );
        }
    }
}

fn interrupt() {
    std::panic::panic_any("v7-transport-lost")
}

#[test]
fn v7_j08_reject() {
    for cut in ["before", "registered", "written", "receipt"] {
        let db = Scratch::new();
        let s = user("a");
        let mut wire = Wire::default();
        let t = ready(&mut db.open(), &s, &mut wire);
        let saved = checkpoint(&db.open(), &s, &t.req.chat_id, "preserve");
        match cut {
            "before" | "receipt" => {
                wire.acknowledge = cut == "receipt";
                let table = if cut == "before" {
                    "chat_attempts"
                } else {
                    "dispatch_receipt"
                };
                rusqlite::Connection::open(&db.0).unwrap().execute_batch(&format!(
                    "CREATE TRIGGER v7_cut BEFORE INSERT ON {table} BEGIN SELECT RAISE(ABORT,'V7 cut'); END;"
                )).unwrap();
            }
            "registered" => wire.on_acquire = Some(interrupt),
            "written" => wire.on_write = Some(interrupt),
            _ => unreachable!(),
        }
        let result = catch_unwind(AssertUnwindSafe(|| send(&db.open(), &s, &mut wire, &t.req)));
        match cut {
            "registered" | "written" => assert_eq!(
                result.unwrap_err().downcast_ref::<&str>(),
                Some(&"v7-transport-lost")
            ),
            "before" => assert!(result.unwrap().is_err()),
            "receipt" => assert_eq!(
                result.unwrap().unwrap(),
                SendVerdict::Attempt(AttemptState::Unknown)
            ),
            _ => unreachable!(),
        }
        let core = db.open();
        assert_eq!(draft(&core, &s, &t.req.chat_id), saved);
        let counts = wire.counts();
        if cut == "before" {
            assert_eq!(counts, [0; 4]);
            assert_eq!(db.count("SELECT count(*) FROM chat_attempts"), 0);
            assert_eq!(db.count("SELECT count(*) FROM dispatch_run"), 0);
            assert_eq!(
                db.count("SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL"),
                0
            );
            continue;
        }
        assert_eq!(
            counts,
            if cut == "registered" {
                [1, 0, 0, 0]
            } else {
                [1; 4]
            }
        );
        let r = run(&core, &s, &t);
        assert_eq!(r.state, "unknown", "{cut}");
        assert!(core.execution_receipts(&r.id).unwrap().is_empty());
        assert_eq!(
            db.count("SELECT count(*) FROM dispatch_run WHERE writer_held=1"),
            1
        );
        assert_eq!(
            send(&core, &s, &mut wire, &t.req).unwrap(),
            SendVerdict::Attempt(AttemptState::Unknown)
        );
        let mut rival = t.req.clone();
        rival.request_id = "competing-writer".into();
        assert!(send(&core, &s, &mut wire, &rival).is_err());
        assert_eq!(wire.counts(), counts);
        assert_eq!(run(&core, &s, &t), r);
    }
}
