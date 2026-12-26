use handoff::api::execution::{
    DecideExecutionGrant, ExecutionScope, ReadRun, RequestExecutionApproval, SubmitRun,
};
use records::compose::SessionPrincipal;
use records::dispatch::{
    AcquireRequest, AnswerAck, ApprovalAnswerRequest, DispatchCaller, ExecutionPort, Lease,
    ReceiptObservation, ReturnAck, RunApprovalObservation, SendAck, SendRequest, StartAck,
    StartRequest, StopAck, StopRequest, ToolReturnRequest,
};
use records::{Core, Outcome};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{Read, Write},
    path::Path,
    process,
};

pub const NOW: &str = "2026-12-25T00:00:00Z";
pub const EXP: &str = "2026-12-26T00:00:00Z";
const CUTS: [&str; 5] = ["before", "registered", "partial", "eof", "exit"];

pub fn session() -> SessionPrincipal {
    let r = handoff::sample().request;
    SessionPrincipal::for_user(
        "d2",
        &r.source,
        &r.account,
        &r.profile,
        "archive",
        "local",
        &[
            "read",
            "write",
            "execute",
            "approve",
            "external_read",
            "disclose",
        ],
    )
}

pub fn approve(core: &Core) -> String {
    let s = session();
    let caller = s.dispatch_caller(s.source_id());
    approve_for(
        core,
        &caller,
        "scope",
        "execute",
        &handoff::sample().request.thread,
    )
}

pub fn approve_for(
    core: &Core,
    caller: &DispatchCaller,
    scope: &str,
    action: &str,
    route: &str,
) -> String {
    let r = handoff::sample().request;
    core.execution_set_target_version(&r.target, &r.version)
        .unwrap();
    core.execution_freeze_scope(
        caller,
        &ExecutionScope {
            id: scope.into(),
            revision: 1,
            actor_id: caller.actor_id.clone(),
            origin_id: "local".into(),
            action: action.into(),
            account_id: caller.account_id.clone(),
            profile_id: r.profile,
            target_id: r.target,
            target_version: r.version,
            content_ref: "message".into(),
            route_ref: route.into(),
            capability_revision: 1,
            limits_ref: "limit".into(),
            expires_at: EXP.into(),
        },
        1,
    )
    .unwrap();
    core.execution_request_approval(
        caller,
        NOW,
        &RequestExecutionApproval {
            request_id: format!("{scope}-approve"),
            expected_revision: 1,
            scope_id: scope.into(),
        },
    )
    .unwrap();
    core.execution_decide_grant(
        caller,
        NOW,
        &DecideExecutionGrant {
            request_id: format!("{scope}-decide"),
            expected_revision: 1,
            scope_id: scope.into(),
            decision: "allow".into(),
        },
    )
    .unwrap()
    .grant
    .unwrap()
    .id
}

pub fn receipt(run: &str, kind: &str) -> ReceiptObservation {
    let r = handoff::sample().request;
    ReceiptObservation {
        run_id: run.into(),
        source_id: r.source,
        account_id: r.account,
        profile_id: r.profile,
        route_id: r.thread,
        generation: 1,
        native_object_id: "object".into(),
        native_run_id: Some("turn-A".into()),
        event_id: kind.into(),
        target_version: r.version,
        kind: kind.into(),
        evidence_id: format!("proof-{kind}"),
        observed_at: NOW.into(),
        run_revision: None,
    }
}

#[derive(Default)]
pub struct Port<'a> {
    cut: &'a str,
    pub calls: Vec<String>,
    pub acquired: usize,
    pub starts: usize,
}

impl ExecutionPort for Port<'_> {
    fn acquire(&mut self, r: &AcquireRequest) -> Option<Lease> {
        self.acquired += 1;
        match self.cut {
            "before" => return None,
            "registered" => process::exit(73),
            _ => (),
        }
        Some(Lease {
            id: "lease".into(),
            source_id: r.source_id.clone(),
            account_id: r.account_id.clone(),
            profile_id: r.profile_id.clone(),
            route_id: r.route_ref.clone(),
            generation: r.generation,
        })
    }
    fn start(&mut self, _: &Lease, _: &StartRequest) -> StartAck {
        self.starts += 1;
        StartAck::Started
    }
    fn send(&mut self, lease: &Lease, request: &SendRequest) -> SendAck {
        self.calls.push(request.run_id.clone());
        if !self.cut.is_empty() {
            let bytes: &[u8] = if self.cut == "partial" {
                b"sen"
            } else {
                b"send\n"
            };
            std::io::stderr().write_all(bytes).unwrap();
            std::io::stderr().flush().unwrap();
            if self.cut == "exit" {
                process::exit(73);
            }
            if self.cut == "eof" {
                // Command::output closes the peer's stdin without any receipt.
                assert_eq!(std::io::stdin().read(&mut [0]).unwrap(), 0);
            }
            return SendAck::Unknown;
        }
        SendAck::Observed(ReceiptObservation {
            account_id: lease.account_id.clone(),
            route_id: lease.route_id.clone(),
            event_id: format!("{}-accepted", request.run_id),
            ..receipt(&request.run_id, "accepted")
        })
    }
    fn release(&mut self, _: &Lease) {}
    fn answer_approval(&mut self, _: &ApprovalAnswerRequest) -> AnswerAck {
        panic!("unexpected approval")
    }
    fn stop(&mut self, _: &StopRequest) -> StopAck {
        panic!("unexpected stop")
    }
    fn return_result(&mut self, _: &ToolReturnRequest) -> ReturnAck {
        panic!("unexpected return")
    }
}

pub fn count(file: &Path, sql: &str) -> usize {
    Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .unwrap()
        .query_row(sql, [], |row| row.get::<_, i64>(0))
        .unwrap()
        .try_into()
        .unwrap()
}

fn submit(core: &Core, port: &mut Port<'_>) -> records::dispatch::SubmitView {
    let s = session();
    core.execution_submit_run(
        &s.dispatch_caller(s.source_id()),
        NOW,
        &SubmitRun {
            request_id: "submit".into(),
            expected_revision: 1,
            scope_id: "scope".into(),
        },
        port,
    )
    .unwrap()
}

pub fn child(cut: &str) -> ! {
    assert!(CUTS.contains(&cut));
    assert_eq!(env::current_dir().unwrap().file_name().unwrap(), cut);
    let file = Path::new("scratch.db");
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file)
        .unwrap();
    let core = Core::open(file).unwrap();
    approve(&core);
    let mut port = Port {
        cut,
        ..Port::default()
    };
    assert!(!submit(&core, &mut port).replayed);
    assert!(matches!(cut, "before" | "partial" | "eof"));
    process::exit(73)
}

pub fn recover(root: &Path) -> Value {
    let mut facts = json!({});
    let (mut runs, mut orphans, mut changed, mut retries) = (0, 0, 0, 0);
    for cut in CUTS {
        let dir = root.join(cut);
        fs::create_dir(&dir).unwrap();
        let output = process::Command::new(env::current_exe().unwrap())
            .args(["--exact", "crash_recovery", "--nocapture"])
            .current_dir(&dir)
            .env("WORK_D2_CHILD_CUT", cut)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(73),
            "{cut}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let bytes = String::from_utf8(output.stderr).unwrap();
        let sends = bytes.matches("sen").count();
        let expected = match cut {
            "partial" => "sen",
            "eof" | "exit" => "send\n",
            _ => "",
        };
        assert_eq!(bytes, expected);
        assert_eq!(sends, usize::from(!expected.is_empty()));
        let file = dir.join("scratch.db");
        let core = Core::open(&file).unwrap();
        let mut replay = Port::default();
        let outcome = submit(&core, &mut replay);
        assert!(outcome.replayed);
        assert_eq!(replay.acquired, 0);
        retries += replay.calls.len();
        let run = outcome.run;
        assert_eq!(
            run.state,
            if cut == "before" {
                "not_sent"
            } else {
                "unknown"
            }
        );
        let mut wrong = receipt(&run.id, "succeeded");
        wrong.generation += 1;
        assert!(
            !core
                .execution_observe_receipt(NOW, &wrong)
                .unwrap()
                .recorded
        );
        let s = session();
        let read = core
            .execution_read_run(
                &s.dispatch_caller(s.source_id()),
                &ReadRun {
                    request_id: None,
                    run_id: Some(run.id.clone()),
                    message_id: None,
                },
            )
            .unwrap();
        assert_eq!(read.runs.len(), 1);
        changed += usize::from(read.runs[0] != run);
        drop(core);
        assert_eq!(
            count(
                &file,
                "SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL"
            ),
            1
        );
        orphans += count(
            &file,
            "SELECT count(*) FROM dispatch_grant g LEFT JOIN dispatch_run r
             ON g.spent_by=r.id AND r.grant_id=g.id WHERE g.spent_by IS NOT NULL AND r.id IS NULL",
        );
        runs += count(&file, "SELECT count(*) FROM dispatch_run");
        facts[format!("wire.{cut}")] = json!(sends);
        facts[format!("reopen.{cut}")] = json!(run.state);
    }
    assert_eq!((runs, orphans, retries, changed), (CUTS.len(), 0, 0, 0));
    facts["ledger.runs"] = json!(runs);
    facts["ledger.orphans"] = json!(orphans);
    facts["ledger.wrong_changes"] = json!(changed);
    facts["wire.replays"] = json!(retries);
    facts
}

// Keep the cross-ledger verdict separate from the crash-window observations.
pub fn pending_writer(file: &Path) -> Value {
    let core = Core::open(file).unwrap();
    approve(&core);
    let run = submit(&core, &mut Port::default()).run;
    assert_eq!(run.state, "accepted");
    let r = handoff::sample().request;
    core.execution_record_run_approval(
        NOW,
        &RunApprovalObservation {
            run_id: run.id.clone(),
            scope_id: "scope".into(),
            route_id: r.thread.clone(),
            generation: 1,
            item_id: "item".into(),
            native_approval_id: "7".into(),
            expires_at: EXP.into(),
        },
    )
    .unwrap();
    let counts = super::Counters::default();
    let mut core = core.with_ports(counts.clone(), counts.clone());
    core.mock_approve(&r, 30).unwrap();
    assert_eq!(core.dispatch(&r, 10).unwrap(), Outcome::Busy);
    let mut foreign = receipt(&run.id, "failed");
    foreign.native_run_id = Some("turn-B".into());
    assert!(
        !core
            .execution_observe_receipt(NOW, &foreign)
            .unwrap()
            .recorded
    );
    let result = core
        .execution_observe_receipt(NOW, &receipt(&run.id, "failed"))
        .unwrap();
    assert_eq!(result.run.unwrap().state, "failed");
    drop(core);
    let held = count(
        file,
        "SELECT count(*) FROM dispatch_run WHERE writer_held=1 AND state='failed'",
    );
    let mut reopened = Core::open(file)
        .unwrap()
        .with_ports(counts.clone(), counts.clone());
    let busy = reopened.dispatch(&r, 11).unwrap() == Outcome::Busy;
    json!({"ledger.held": held, "legacy.busy": usize::from(busy), "wire.sends": counts.sends.get()})
}
