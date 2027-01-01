//! Each child opens only the parent's scratch DB. exit() skips Rust destructors,
//! including the lease guard and SQLite connection drop, without a crash dialog.
use crate::{
    fixture::{user, Scratch, Turn, CLOCK, NOW},
    ports::Wire,
};
use records::{chat, dispatch::*, Core};
use serde::{Deserialize, Serialize};
use std::{env, fs, process};

const CHILD: &str = "WORK_C2_EXIT_POINT";
const EXIT_CODE: i32 = 73;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Cut {
    DuringAcquire,
    AfterWrite,
    LostReply,
    ReceiptCommitted,
}

#[derive(Serialize, Deserialize)]
struct Trace {
    cut: Cut,
    counts: [usize; 4],
    grant: String,
    proof: ReceiptObservation,
}

struct Probe {
    cut: Cut,
    wire: Wire,
}

impl Probe {
    fn stop_at(&self, point: Cut) {
        if self.cut != point {
            return;
        }
        let w = &self.wire;
        let origin = &w.acquisitions[0];
        // This synthetic peer observation stays outside Core until a directed
        // lookup, except for the explicit immediate-ack control.
        let proof = match point {
            Cut::DuringAcquire => ReceiptObservation {
                run_id: origin.run_id.clone(),
                source_id: origin.source_id.clone(),
                account_id: origin.account_id.clone(),
                profile_id: origin.profile_id.clone(),
                route_id: origin.route_ref.clone(),
                generation: origin.generation,
                target_version: origin.target_version.clone(),
                native_object_id: origin.run_id.clone(),
                native_run_id: None,
                kind: "not_sent".into(),
                event_id: "peer-zero".into(),
                evidence_id: "no-lease-issued".into(),
                observed_at: NOW.into(),
                run_revision: Some(1),
            },
            _ => w.receipt(0, "accepted"),
        };
        let trace = Trace {
            cut: point,
            counts: w.counts(),
            grant: origin.grant_id.clone(),
            proof,
        };
        fs::write("trace.json", serde_json::to_vec(&trace).unwrap()).unwrap();
        process::exit(EXIT_CODE)
    }
}

impl ExecutionPort for Probe {
    fn acquire(&mut self, req: &AcquireRequest) -> Option<Lease> {
        let result = self.wire.acquire(req);
        self.stop_at(Cut::DuringAcquire);
        result
    }
    fn start(&mut self, lease: &Lease, req: &StartRequest) -> StartAck {
        self.wire.start(lease, req)
    }
    fn send(&mut self, lease: &Lease, req: &SendRequest) -> SendAck {
        let result = self.wire.send(lease, req);
        self.stop_at(Cut::AfterWrite);
        result
    }
    fn release(&mut self, lease: &Lease) {
        self.wire.release(lease);
        self.stop_at(Cut::ReceiptCommitted);
    }
    fn answer_approval(&mut self, _: &ApprovalAnswerRequest) -> AnswerAck {
        panic!("unexpected approval")
    }
    fn stop(&mut self, _: &StopRequest) -> StopAck {
        panic!("unexpected stop")
    }
    fn return_result(&mut self, _: &ToolReturnRequest) -> ReturnAck {
        panic!("unexpected tool return")
    }
}

pub fn run_child_if_requested() {
    let Some(input) = env::var_os(CHILD) else {
        return;
    };
    let (cut, req): (Cut, chat::SendRequest) =
        serde_json::from_str(input.to_str().unwrap()).unwrap();
    let mut probe = Probe {
        cut,
        wire: Wire {
            refuse_lease: cut == Cut::DuringAcquire,
            acknowledge: cut == Cut::ReceiptCommitted,
            ..Wire::default()
        },
    };
    let s = user("c2");
    let core = Core::open(std::path::Path::new("journey.db")).unwrap();
    let verdict = core.with_chat(&s, CLOCK, Some(&mut probe), None, |c| {
        c.send_message(&s.chat_auth(), &req)
    });
    assert_eq!(
        verdict.unwrap(),
        chat::SendVerdict::Attempt(chat::AttemptState::Unknown)
    );
    probe.stop_at(Cut::LostReply);
    panic!("missed exit point {cut:?}")
}

pub fn interrupt(
    db: &Scratch,
    turn: &Turn,
    cut: Cut,
    counts: [usize; 4],
) -> (String, ReceiptObservation) {
    let root = db.0.parent().unwrap();
    let output = process::Command::new(env::current_exe().unwrap())
        .args(["--exact", "exit_after_receipt_commit", "--nocapture"])
        .current_dir(root)
        .env(CHILD, serde_json::to_string(&(cut, &turn.req)).unwrap())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(EXIT_CODE), "{cut:?}: {output:?}");
    let trace: Trace = serde_json::from_slice(&fs::read(root.join("trace.json")).unwrap()).unwrap();
    assert_eq!(trace.cut, cut);
    assert_eq!(trace.counts, counts, "{cut:?}");
    (trace.grant, trace.proof)
}
