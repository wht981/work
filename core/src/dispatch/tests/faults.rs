//! Interrupt real transaction boundaries without adding production fault switches.
use super::super::{store, Lease, KIND_ACCEPTED, RUN_ACCEPTED, RUN_NOT_SENT, RUN_UNKNOWN};
use super::{
    caller, granted_scope, obs_for, reconcile_req, submit_req, temp_dispatch_db, MockExec, MockRec,
    EXP, NOW,
};
use crate::Core;
use handoff::api::code;
use std::panic::{catch_unwind, AssertUnwindSafe};

#[test]
fn before_registration_failure_reopens_without_spend_or_send() {
    let path = temp_dispatch_db("before-registration");
    let c = caller();
    let mut port = MockExec::ready();
    let req = submit_req("s", "k");
    let grant = {
        let mut core = Core::open(&path).unwrap();
        let grant = granted_scope(&mut core, &c, "s", "send", "route-1");
        core.execution_set_scope_limit("s", 1).unwrap();
        core.db
            .execute_batch(
                "CREATE TEMP TRIGGER abort_run BEFORE INSERT ON dispatch_run
             BEGIN SELECT RAISE(ABORT,'before-registration'); END;",
            )
            .unwrap();
        let err = core
            .execution_submit_run(&c, NOW, &req, &mut port)
            .unwrap_err();
        assert!(err.reason.contains("before-registration"));
        grant
    };
    {
        let core = Core::open(&path).unwrap();
        assert_eq!(port.external_calls(), 0);
        assert!(store::grant(&core.db, &grant.id)
            .unwrap()
            .unwrap()
            .spent_by
            .is_none());
        assert_eq!(store::scope_limit(&core.db, "s").unwrap(), Some(1));
        assert!(store::request(&core.db, "k").unwrap().is_none());
        assert!(!store::writer_by_route(&core.db, "srcA", "acct", "prof", "route-1").unwrap());
        let view = core.execution_submit_run(&c, NOW, &req, &mut port).unwrap();
        assert!(!view.replayed);
        assert_eq!((port.send_calls, port.release_calls), (1, 1));
    }
    std::fs::remove_file(path).unwrap();
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cut {
    Registered,
    Sent,
    BeforeReceipt,
}

fn interrupt(core: &Core, port: &mut MockExec, cut: Cut) {
    match cut {
        Cut::Registered => port.on_acquire = Some(|_| panic!("after-registration")),
        Cut::Sent => port.on_send = Some(Box::new(|| panic!("after-send"))),
        Cut::BeforeReceipt => {
            port.send_accept = true;
            core.db
                .execute_batch(
                    "CREATE TEMP TRIGGER abort_receipt BEFORE INSERT ON dispatch_receipt
                 BEGIN SELECT RAISE(ABORT,'before-receipt'); END;",
                )
                .unwrap();
        }
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        core.execution_submit_run(&caller(), NOW, &submit_req("s", "k"), port)
    }));
    if cut == Cut::BeforeReceipt {
        assert!(result
            .unwrap()
            .unwrap_err()
            .reason
            .contains("before-receipt"));
    } else {
        let expected = if cut == Cut::Sent {
            "after-send"
        } else {
            "after-registration"
        };
        assert_eq!(result.unwrap_err().downcast_ref::<&str>(), Some(&expected));
    }
}

fn reopen_after(cut: Cut) {
    let path = temp_dispatch_db("reopen");
    let c = caller();
    let mut port = MockExec::ready();
    let grant = {
        let mut core = Core::open(&path).unwrap();
        let grant = granted_scope(&mut core, &c, "s", "send", "route-1");
        granted_scope(&mut core, &c, "other", "edit", "route-1");
        interrupt(&core, &mut port, cut);
        grant
    };
    {
        let core = Core::open(&path).unwrap();
        let replay = core
            .execution_submit_run(&c, NOW, &submit_req("s", "k"), &mut port)
            .unwrap();
        assert!(replay.replayed);
        let run = replay.run;
        assert_eq!((run.state.as_str(), run.revision), (RUN_UNKNOWN, 1));
        assert!(core.execution_receipts(&run.id).unwrap().is_empty());
        assert_eq!(
            store::grant(&core.db, &grant.id)
                .unwrap()
                .unwrap()
                .spent_by
                .as_ref(),
            Some(&run.id)
        );
        assert!(store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
        assert_eq!(
            core.execution_submit_run(&c, NOW, &submit_req("other", "take"), &mut port)
                .unwrap_err()
                .code,
            code::WRITE_LOCK_HELD
        );
        assert!(store::grant_for_scope(&core.db, "other", 1)
            .unwrap()
            .unwrap()
            .spent_by
            .is_none());
        assert_eq!(port.acquire_calls, 1);
        let sent = usize::from(cut != Cut::Registered);
        assert_eq!(
            (port.start_calls, port.send_calls, port.release_calls),
            (sent, sent, sent)
        );
        if sent == 1 {
            let mut rec = MockRec {
                capable: true,
                lookup_result: Some(obs_for(&run, "found", KIND_ACCEPTED)),
                ..Default::default()
            };
            let query = reconcile_req("fresh", 1, &run.id);
            assert!(core
                .execution_reconcile_run(&c, NOW, &query, &mut rec)
                .is_err());
            assert_eq!(rec.lookup_calls, 0);
            core.execution_register_read_grant("rg", "srcA", "acct", "prof", EXP)
                .unwrap();
            let found = core
                .execution_reconcile_run(&c, NOW, &query, &mut rec)
                .unwrap();
            assert_eq!(found.run.state, RUN_ACCEPTED);
            assert!(
                core.execution_reconcile_run(&c, NOW, &query, &mut rec)
                    .unwrap()
                    .replayed
            );
            assert_eq!((rec.lookup_calls, port.send_calls), (1, 1));
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn interrupted_after_registration_keeps_unknown_without_acquiring_again() {
    reopen_after(Cut::Registered);
}

#[test]
fn interrupted_after_send_reopens_without_resend_or_takeover() {
    reopen_after(Cut::Sent);
}

#[test]
fn interrupted_before_receipt_reopens_without_resend_or_takeover() {
    reopen_after(Cut::BeforeReceipt);
}

#[test]
fn wrong_lease_is_released_without_starting_or_sending() {
    let mutations: [fn(&mut Lease); 6] = [
        |l| l.id.clear(),
        |l| l.source_id.push('x'),
        |l| l.account_id.push('x'),
        |l| l.profile_id.push('x'),
        |l| l.route_id.push('x'),
        |l| l.generation += 1,
    ];
    for change in mutations {
        let mut core = Core::memory().unwrap();
        let c = caller();
        granted_scope(&mut core, &c, "s", "send", "route-1");
        let mut port = MockExec::ready();
        port.on_acquire = Some(change);
        let view = core
            .execution_submit_run(&c, NOW, &submit_req("s", "k"), &mut port)
            .unwrap();
        assert_eq!(
            (port.start_calls, port.send_calls, port.release_calls),
            (0, 0, 1)
        );
        assert_eq!(view.run.state, RUN_NOT_SENT);
        let receipts = core.execution_receipts(&view.run.id).unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].evidence_id, "lease-mismatch");
        assert!(
            !store::run(&core.db, &view.run.id)
                .unwrap()
                .unwrap()
                .writer_held
        );
    }
}

#[test]
fn lease_release_observes_committed_receipt() {
    let path = temp_dispatch_db("release");
    let mut core = Core::open(&path).unwrap();
    let c = caller();
    granted_scope(&mut core, &c, "s", "send", "route-1");
    let mut port = MockExec::ready();
    port.send_accept = true;
    let witness = rusqlite::Connection::open(&path).unwrap();
    port.on_release = Some(Box::new(move || {
        let count: i64 = witness
            .query_row(
                "SELECT count(*) FROM dispatch_receipt r JOIN dispatch_run u ON u.id=r.run_id
             WHERE r.kind='accepted' AND u.state='accepted' AND u.writer_held=1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }));
    core.execution_submit_run(&c, NOW, &submit_req("s", "k"), &mut port)
        .unwrap();
    assert_eq!(port.release_calls, 1);
    drop(core);
    std::fs::remove_file(path).unwrap();
}
