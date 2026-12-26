//! Observe the real Chat registration boundary independently of the legacy entry point.
use super::chat::{prepare, CLOCK};
use super::dispatch::{approve_for, count, receipt, session, Port, EXP, NOW};
use handoff::api::{code, execution::SubmitRun};
use records::chat::{AttemptState, SendRequest, SendVerdict};
use records::dispatch::{ReceiptObservation, RunApprovalObservation};
use records::Core;
use serde_json::{json, Value};
use std::{fs, path::Path};

const ATTEMPTS: &str = "SELECT count(*) FROM chat_attempts";
const RESERVATIONS: &str = "SELECT count(*) FROM compose_key_reservation";
const NEW_RUNS: &str = "SELECT count(*) FROM dispatch_run WHERE scope_id!='prior'";
const HELD: &str = "SELECT count(*) FROM dispatch_run r JOIN dispatch_approval a ON a.run_id=r.id
    WHERE r.scope_id='prior' AND r.writer_held=1 AND a.state='pending'";

fn setup(file: &Path, alias: bool, terminal: &str, other: bool) -> (SendRequest, String) {
    let mut core = Core::open(file).unwrap();
    let (req, route_id, _) = prepare(&mut core);
    assert_ne!(req.thread, route_id);
    let route = if alias { &route_id } else { &req.thread };
    let s = session();
    let mut caller = s.dispatch_caller(s.source_id());
    if other {
        caller.account_id = "other".into();
        assert_ne!(caller.account_id, s.account_id());
    }
    approve_for(&core, &caller, "prior", "prior-action", route);
    let run = core
        .execution_submit_run(
            &caller,
            NOW,
            &SubmitRun {
                request_id: "prior-request".into(),
                scope_id: "prior".into(),
                expected_revision: 1,
            },
            &mut Port::default(),
        )
        .unwrap()
        .run;
    assert_eq!(run.state, "accepted");
    let approval = core
        .execution_record_run_approval(
            NOW,
            &RunApprovalObservation {
                run_id: run.id.clone(),
                scope_id: "prior".into(),
                route_id: route.clone(),
                generation: 1,
                item_id: "item".into(),
                native_approval_id: "7".into(),
                expires_at: EXP.into(),
            },
        )
        .unwrap();
    let observation = ReceiptObservation {
        account_id: caller.account_id,
        route_id: route.clone(),
        ..receipt(&run.id, terminal)
    };
    let result = core.execution_observe_receipt(NOW, &observation).unwrap();
    assert_eq!(result.run.unwrap().state, terminal);
    drop(core);
    assert_eq!(count(file, HELD), 1);
    assert_eq!(
        (
            count(file, ATTEMPTS),
            count(file, RESERVATIONS),
            count(file, NEW_RUNS)
        ),
        (0, 0, 0)
    );
    (req, approval.id)
}

fn send(file: &Path, req: &SendRequest) -> Value {
    let s = session();
    let core = Core::open(file).unwrap();
    let mut port = Port::default();
    let result = core.with_chat(&s, CLOCK, Some(&mut port), None, |chat| {
        chat.send_message(&s.chat_auth(), req)
    });
    drop(core);
    let locked = matches!(&result, Err(error) if error.code == code::WRITE_LOCK_HELD);
    let attempts = count(file, ATTEMPTS);
    let reservations = count(file, RESERVATIONS);
    let runs = count(file, NEW_RUNS);
    let sent_once = result == Ok(SendVerdict::Attempt(AttemptState::Unknown))
        && (attempts, reservations, runs) == (1, 1, 1)
        && (port.acquired, port.starts, port.calls.len()) == (1, 1, 1);
    json!({"locked": usize::from(locked), "attempts": attempts, "reservations": reservations,
        "runs": runs, "acquires": port.acquired, "starts": port.starts, "sends": port.calls.len(),
        "sent_once": usize::from(sent_once)})
}

pub fn observe(root: &Path) -> Value {
    let mut facts = json!({});
    for (key, alias) in [("thread", false), ("route_id", true)] {
        for terminal in ["succeeded", "failed", "interrupted"] {
            let case = format!("{key}.{terminal}");
            let file = root.join(format!("{case}.db"));
            let released = root.join(format!("{case}-released.db"));
            let other = root.join(format!("{case}-other.db"));
            let (mut req, approval) = setup(&file, alias, terminal, false);
            // A bad implementation may consume the grant. Keep the release control independent.
            fs::copy(&file, &released).unwrap();
            let pending = send(&file, &req);
            assert_eq!(count(&file, HELD), 1);
            for field in [
                "locked",
                "attempts",
                "reservations",
                "runs",
                "acquires",
                "starts",
                "sends",
            ] {
                facts[format!("{case}.{field}")] = pending[field].clone();
            }
            let core = Core::open(&released).unwrap();
            let resolved = core
                .execution_resolve_approval_externally(NOW, &approval, "deny")
                .unwrap();
            assert_eq!(resolved.state, "resolved");
            drop(core);
            assert_eq!(
                count(
                    &released,
                    "SELECT count(*) FROM dispatch_run WHERE writer_held=1"
                ),
                0
            );
            req.request_id = "fresh".into();
            facts[format!("{case}.released")] = send(&released, &req)["sent_once"].clone();

            let (req, _) = setup(&other, alias, terminal, true);
            facts[format!("{case}.other_account")] = send(&other, &req)["sent_once"].clone();
            assert_eq!(count(&other, HELD), 1);
        }
    }
    facts
}
