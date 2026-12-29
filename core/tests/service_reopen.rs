//! S08. Real Core, SQLite and ProcessPool. Only the child and protocol are synthetic.
//! Physical leases, short-lived dispatch leases and the frozen route are distinct.
use handoff::api::{code, execution::*};
use mock_pool::{
    Health, LaunchError, LeaseKey, ManualClock, Policy, PoolError, ProcessFactory, ProcessHandle,
    ProcessPool,
};
use records::{dispatch::*, Core};
use std::{
    fs, io,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

const NOW: &str = "2026-12-25T00:00:00Z";
const EXP: &str = "2026-12-26T00:00:00Z";
const ROUTE: &str = "thread";
const GENERATION: i64 = 8;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("w6-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn open(&self) -> Core {
        Core::open(&self.0.join("ledger.db")).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn owner() -> DispatchCaller {
    DispatchCaller::new(
        "source",
        "user",
        "account",
        "profile",
        &[
            "read",
            "write",
            "approve",
            "execute",
            "external_read",
            "disclose",
        ],
    )
}

fn approve(core: &Core, id: &str, generation: i64) -> SubmitRun {
    let caller = owner();
    let scope = ExecutionScope {
        id: id.into(),
        revision: 1,
        actor_id: caller.actor_id.clone(),
        origin_id: "origin".into(),
        action: "send".into(),
        account_id: caller.account_id.clone(),
        profile_id: caller.profile_id.clone(),
        target_id: "target".into(),
        target_version: "C".into(),
        content_ref: "draft".into(),
        route_ref: ROUTE.into(),
        capability_revision: 1,
        limits_ref: "limit".into(),
        expires_at: EXP.into(),
    };
    core.execution_set_target_version(&scope.target_id, &scope.target_version)
        .unwrap();
    core.execution_freeze_scope(&caller, &scope, generation)
        .unwrap();
    let ask = RequestExecutionApproval {
        request_id: format!("ask-{id}"),
        expected_revision: 1,
        scope_id: id.into(),
    };
    core.execution_request_approval(&caller, NOW, &ask).unwrap();
    let decision = DecideExecutionGrant {
        request_id: format!("approve-{id}"),
        expected_revision: 1,
        scope_id: id.into(),
        decision: DECISION_ALLOW.into(),
    };
    core.execution_decide_grant(&caller, NOW, &decision)
        .unwrap();
    SubmitRun {
        request_id: format!("send-{id}"),
        expected_revision: 1,
        scope_id: id.into(),
    }
}

fn grant(core: &Core, request: &SubmitRun) -> ExecutionGrant {
    let query = ReadExecutionScope {
        scope_id: request.scope_id.clone(),
    };
    let view = core.execution_read_scope(&owner(), NOW, &query).unwrap();
    let [grant] = view.grants.try_into().unwrap();
    grant
}

fn read(core: &Core, run: &Run) -> Run {
    let query = ReadRun {
        run_id: Some(run.id.clone()),
        message_id: None,
        request_id: None,
    };
    let view = core.execution_read_run(&owner(), &query).unwrap();
    let [stored] = view.runs.try_into().unwrap();
    stored
}

fn receipt(id: &str, generation: i64) -> ReceiptObservation {
    ReceiptObservation {
        run_id: id.into(),
        source_id: "source".into(),
        account_id: "account".into(),
        profile_id: "profile".into(),
        route_id: ROUTE.into(),
        generation,
        native_object_id: "object".into(),
        native_run_id: Some("turn".into()),
        event_id: "event".into(),
        target_version: "C".into(),
        kind: KIND_ACCEPTED.into(),
        evidence_id: "proof".into(),
        observed_at: NOW.into(),
        run_revision: Some(1),
    }
}

#[derive(Clone, Default)]
struct Child(Arc<AtomicBool>);

impl ProcessHandle for Child {
    fn id(&self) -> u32 {
        42
    }
    fn poll_exit(&mut self) -> io::Result<Option<String>> {
        Ok(self.0.load(Ordering::SeqCst).then(|| "exit".into()))
    }
    fn kill(&mut self) -> io::Result<()> {
        self.0.store(true, Ordering::SeqCst);
        Ok(())
    }
    fn reap(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Factory(Option<Child>);
impl ProcessFactory for Factory {
    fn spawn(&mut self, _: &LeaseKey) -> Result<Box<dyn ProcessHandle>, LaunchError> {
        Ok(Box::new(self.0.take().expect("unrequested restart")))
    }
}

struct Service {
    child: Child,
    pool: ProcessPool<Factory, ManualClock>,
    connection: handoff::Lease,
    calls: Vec<&'static str>,
    acknowledge: bool,
}

impl Service {
    fn connect() -> Self {
        let child = Child::default();
        let pool = ProcessPool::new(
            Factory(Some(child.clone())),
            ManualClock::new(),
            Policy::default(),
        );
        let connection = pool
            .acquire(&LeaseKey::shareable("account", "profile", "fixture"))
            .unwrap();
        assert_eq!(pool.instance_pid(&connection), Some(42));
        Self {
            child,
            pool,
            connection,
            calls: Vec::new(),
            acknowledge: false,
        }
    }

    fn confirm_exit(&self) {
        assert_eq!(self.pool.health(&self.connection), Health::Invalid);
        let exit = self.pool.take_exit().unwrap();
        assert_eq!(
            (exit.instance, exit.generation),
            (self.connection.instance, self.connection.generation)
        );
        assert_eq!(exit.affected, std::slice::from_ref(&self.connection));
        self.pool.release(&self.connection).unwrap();
        assert!(self.pool.take_exit().is_none());
        assert_eq!(
            (self.pool.stats().starts, self.pool.stats().instances),
            (1, 0)
        );
    }
}

impl ExecutionPort for Service {
    fn acquire(&mut self, req: &AcquireRequest) -> Option<Lease> {
        self.calls.push("acquire");
        assert_eq!(self.pool.health(&self.connection), Health::Ready);
        Some(Lease {
            id: req.run_id.clone(),
            source_id: req.source_id.clone(),
            account_id: req.account_id.clone(),
            profile_id: req.profile_id.clone(),
            route_id: req.route_ref.clone(),
            generation: req.generation,
        })
    }
    fn start(&mut self, _: &Lease, _: &StartRequest) -> StartAck {
        self.calls.push("start");
        StartAck::Started
    }
    fn send(&mut self, lease: &Lease, req: &SendRequest) -> SendAck {
        self.calls.push("send");
        assert_eq!(lease.id, req.run_id);
        assert_eq!(self.pool.health(&self.connection), Health::Ready);
        if self.acknowledge {
            SendAck::Observed(receipt(&req.run_id, req.generation))
        } else {
            self.child.0.store(true, Ordering::SeqCst);
            SendAck::Unknown
        }
    }
    fn release(&mut self, _: &Lease) {
        self.calls.push("release");
    }
    fn answer_approval(&mut self, _: &ApprovalAnswerRequest) -> AnswerAck {
        self.calls.push("answer");
        AnswerAck::Resolved
    }
    fn stop(&mut self, _: &StopRequest) -> StopAck {
        self.calls.push("stop");
        StopAck::Confirmed { effects_ref: None }
    }
    fn return_result(&mut self, _: &ToolReturnRequest) -> ReturnAck {
        panic!("unexpected tool return")
    }
}

#[derive(Default)]
struct Archive {
    calls: Vec<ReconcileRequest>,
    reply: Option<ReceiptObservation>,
}
impl ReconcilePort for Archive {
    fn supports_reconcile(&self, _: &ReconcileRequest) -> bool {
        true
    }
    fn lookup(&mut self, req: &ReconcileRequest) -> Option<ReceiptObservation> {
        self.calls.push(req.clone());
        self.reply.take()
    }
    fn supports_return(&self, _: &ReturnReconcileRequest) -> bool {
        false
    }
    fn lookup_return(&mut self, _: &ReturnReconcileRequest) -> Option<ReturnProof> {
        panic!("unexpected tool lookup")
    }
}

fn interrupted(db: &Scratch) -> (SubmitRun, Run, Service) {
    let core = db.open();
    let request = approve(&core, "original", GENERATION);
    let mut service = Service::connect();
    let run = core
        .execution_submit_run(&owner(), NOW, &request, &mut service)
        .unwrap()
        .run;
    assert_eq!(run.state, RUN_UNKNOWN);
    service.confirm_exit();
    assert_eq!(service.calls, ["acquire", "start", "send", "release"]);
    (request, run, service)
}

fn query(run: &Run, id: &str) -> ReconcileRun {
    ReconcileRun {
        request_id: id.into(),
        expected_revision: run.revision,
        run_id: run.id.clone(),
    }
}

fn permit_read(core: &Core) {
    core.execution_register_read_grant("read", "source", "account", "profile", EXP)
        .unwrap();
}

#[test]
fn w6_s08_normal() {
    let db = Scratch::new("found");
    let (request, run, mut service) = interrupted(&db);
    let core = db.open();
    assert_eq!(read(&core, &run), run);
    let original = grant(&core, &request);
    assert_eq!(original.spent_by.as_ref(), Some(&run.id));

    // The independent archive can still prove the original frozen route.
    let q = query(&run, "check");
    let mut archive = Archive {
        reply: Some(receipt(&run.id, GENERATION)),
        ..Default::default()
    };
    assert_eq!(
        core.execution_reconcile_run(&owner(), NOW, &q, &mut archive)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    assert!(archive.calls.is_empty());
    permit_read(&core);
    let found = core
        .execution_reconcile_run(&owner(), NOW, &q, &mut archive)
        .unwrap();
    assert!(found.queried && !found.replayed);
    assert_eq!(found.run.state, RUN_ACCEPTED);
    assert_eq!(found.run.id, run.id);
    assert_eq!(
        archive.calls,
        [ReconcileRequest {
            run_id: run.id.clone(),
            scope_id: request.scope_id.clone(),
            grant_id: original.id,
            source_id: "source".into(),
            account_id: "account".into(),
            profile_id: "profile".into(),
            route_ref: ROUTE.into(),
            generation: GENERATION,
            target_id: "target".into(),
            target_version: "C".into(),
            content_ref: "draft".into(),
            origin_id: "origin".into(),
        }]
    );
    drop(core);
    let core = db.open();
    let replay = core
        .execution_reconcile_run(&owner(), NOW, &q, &mut archive)
        .unwrap();
    assert!(replay.replayed && !replay.queried);
    assert_eq!(replay.run, found.run);
    assert_eq!(archive.calls.len(), 1);
    assert_eq!(core.execution_receipts(&run.id).unwrap().len(), 1);
    let repeat = core
        .execution_submit_run(&owner(), NOW, &request, &mut service)
        .unwrap();
    assert!(repeat.replayed);
    assert_eq!(repeat.run, found.run);
    assert_eq!(service.calls, ["acquire", "start", "send", "release"]);
    assert_eq!(service.pool.stats().starts, 1);
    check_controls(false);
}

#[test]
fn w6_s08_reject() {
    let db = Scratch::new("unknown");
    let (request, run, service) = interrupted(&db);
    let old = service.connection.clone();
    drop(service);
    let core = db.open();
    permit_read(&core);
    let mut archive = Archive {
        reply: Some(receipt(&run.id, GENERATION + 1)),
        ..Default::default()
    };
    let q = query(&run, "mismatched");
    let result = core
        .execution_reconcile_run(&owner(), NOW, &q, &mut archive)
        .unwrap();
    assert!(result.queried);
    assert_eq!(result.run, run);
    assert_eq!(archive.calls.len(), 1);
    assert_eq!(archive.calls[0].generation, GENERATION);
    assert_eq!(archive.calls[0].run_id, run.id);
    assert!(core.execution_receipts(&run.id).unwrap().is_empty());
    let next = core.execution_advance_route_generation(ROUTE).unwrap();
    assert_eq!(next, GENERATION + 1);
    drop(core);

    let core = db.open();
    let mut replacement = Service::connect();
    let new = &replacement.connection;
    assert_eq!((old.instance, old.id), (new.instance, new.id));
    assert_ne!(old.generation, new.generation);
    assert_eq!(replacement.pool.retire(&old), Err(PoolError::InvalidLease));
    assert_eq!(replacement.pool.release(&old), Err(PoolError::InvalidLease));
    assert_eq!(replacement.pool.health(new), Health::Ready);

    // No lookup of the new connection on behalf of an old attempt.
    let stale = core.execution_reconcile_run(&owner(), NOW, &query(&run, "stale"), &mut archive);
    assert_eq!(stale.unwrap_err().code, code::REVISION_MISMATCH);
    assert_eq!(archive.calls.len(), 1);
    let replay = core
        .execution_submit_run(&owner(), NOW, &request, &mut replacement)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.run, run);
    let other = approve(&core, "other", next);
    let conflict = core.execution_submit_run(&owner(), NOW, &other, &mut replacement);
    assert_eq!(conflict.unwrap_err().code, code::WRITE_LOCK_HELD);
    assert_eq!(grant(&core, &other).spent_by, None);
    assert_eq!(grant(&core, &request).spent_by.as_ref(), Some(&run.id));
    assert_eq!(read(&core, &run), run);
    assert!(replacement.calls.is_empty());
    check_controls(true);
}

fn check_controls(replace: bool) {
    let db = Scratch::new(if replace { "stale" } else { "live" });
    let core = db.open();
    let request = approve(&core, "control", GENERATION);
    let mut service = Service::connect();
    service.acknowledge = true;
    let run = core
        .execution_submit_run(&owner(), NOW, &request, &mut service)
        .unwrap()
        .run;
    assert_eq!(run.state, RUN_ACCEPTED);
    let observed = RunApprovalObservation {
        run_id: run.id.clone(),
        route_id: ROUTE.into(),
        generation: GENERATION,
        item_id: "item".into(),
        native_approval_id: "7".into(),
        scope_id: request.scope_id,
        expires_at: EXP.into(),
    };
    let pending = core.execution_record_run_approval(NOW, &observed).unwrap();
    if replace {
        service.child.0.store(true, Ordering::SeqCst);
        service.confirm_exit();
        core.execution_advance_route_generation(ROUTE).unwrap();
        service = Service::connect();
    }
    drop(core);
    let core = db.open();
    let answer = AnswerRunApproval {
        request_id: "answer".into(),
        expected_revision: pending.revision,
        approval_id: pending.id,
        decision: DECISION_ALLOW.into(),
    };
    let stop = StopRun {
        request_id: "stop".into(),
        expected_revision: run.revision,
        run_id: run.id,
    };
    let answer = core.execution_answer_approval(&owner(), NOW, &answer, &mut service);
    let stop = core.execution_stop_run(&owner(), NOW, &stop, &mut service);
    if replace {
        assert_eq!(answer.unwrap_err().code, code::TARGET_MISMATCH);
        assert_eq!(stop.unwrap_err().code, code::TARGET_MISMATCH);
        assert_eq!(
            core.execution_record_run_approval(NOW, &observed)
                .unwrap_err()
                .code,
            code::REVISION_MISMATCH
        );
        assert!(service.calls.is_empty());
    } else {
        assert_eq!(answer.unwrap().approval.state, APPROVAL_RESOLVED);
        assert!(!stop.unwrap().replayed);
        assert_eq!(
            service.calls,
            ["acquire", "start", "send", "release", "answer", "stop"]
        );
    }
}
