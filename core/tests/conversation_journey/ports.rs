use super::fixture::{EXP, NOW};
use records::{dispatch::*, harness::*};

#[derive(Default)]
pub struct Catalog {
    pub reads: Vec<CatalogRequest>,
}
impl HarnessPort for Catalog {
    fn read_catalog(&mut self, req: &CatalogRequest) -> Option<CatalogPage> {
        self.reads.push(req.clone());
        Some(CatalogPage {
            scope_key: req.scope_key.clone(),
            generation: req.generation,
            revision: 1,
            observed_at: NOW.into(),
            expires_at: EXP.into(),
            complete: true,
            missing: None,
            model_ids: vec!["A".into(), "B".into()],
            actions: vec!["new".into(), "send".into()],
            evidence_id: format!("catalog-{}", req.profile_id),
        })
    }
    fn inspect(&mut self, _: &InspectRequest) -> Option<NativeObservation> {
        panic!("unexpected inspection")
    }
    fn subscribe(&mut self, _: &SubscribeRequest) -> Option<String> {
        panic!("unexpected subscription")
    }
    fn unsubscribe(&mut self, _: &str) {
        panic!("unexpected unsubscribe")
    }
}

#[derive(Default)]
pub struct Wire {
    pub acquisitions: Vec<AcquireRequest>,
    pub starts: Vec<StartRequest>,
    pub sends: Vec<SendRequest>,
    pub releases: Vec<String>,
    pub answers: Vec<ApprovalAnswerRequest>,
    pub stops: Vec<StopRequest>,
    pub acknowledge: bool,
    pub refuse_lease: bool,
    pub on_acquire: Option<fn()>,
    pub on_write: Option<fn()>,
    pub on_stop: Option<Box<dyn FnOnce()>>,
}

impl Wire {
    pub fn counts(&self) -> [usize; 4] {
        [
            self.acquisitions.len(),
            self.starts.len(),
            self.sends.len(),
            self.releases.len(),
        ]
    }
    pub fn receipt(&self, index: usize, kind: &str) -> ReceiptObservation {
        let acquire = &self.acquisitions[index];
        let sent = &self.sends[index];
        ReceiptObservation {
            source_id: acquire.source_id.clone(),
            account_id: acquire.account_id.clone(),
            profile_id: acquire.profile_id.clone(),
            route_id: sent.route_ref.clone(),
            run_id: sent.run_id.clone(),
            generation: sent.generation,
            native_object_id: format!("thread-{}", sent.route_ref),
            native_run_id: Some(format!("turn-{}", sent.run_id)),
            event_id: format!("{}-{kind}", sent.run_id),
            target_version: sent.target_version.clone(),
            kind: kind.into(),
            evidence_id: format!("proof-{}-{kind}", sent.run_id),
            observed_at: NOW.into(),
            run_revision: None,
        }
    }
}

impl ExecutionPort for Wire {
    fn acquire(&mut self, req: &AcquireRequest) -> Option<Lease> {
        self.acquisitions.push(req.clone());
        if let Some(cut) = self.on_acquire {
            cut()
        }
        if self.refuse_lease {
            return None;
        }
        Some(Lease {
            id: format!("lease-{}", req.run_id),
            source_id: req.source_id.clone(),
            account_id: req.account_id.clone(),
            profile_id: req.profile_id.clone(),
            route_id: req.route_ref.clone(),
            generation: req.generation,
        })
    }
    fn start(&mut self, _: &Lease, req: &StartRequest) -> StartAck {
        self.starts.push(req.clone());
        StartAck::Started
    }
    fn send(&mut self, _: &Lease, req: &SendRequest) -> SendAck {
        self.sends.push(req.clone());
        if let Some(cut) = self.on_write {
            cut()
        }
        if self.acknowledge {
            return SendAck::Observed(self.receipt(self.sends.len() - 1, "accepted"));
        }
        SendAck::Unknown
    }
    fn release(&mut self, lease: &Lease) {
        self.releases.push(lease.id.clone())
    }
    fn answer_approval(&mut self, req: &ApprovalAnswerRequest) -> AnswerAck {
        self.answers.push(req.clone());
        AnswerAck::Resolved
    }
    fn stop(&mut self, req: &StopRequest) -> StopAck {
        self.stops.push(req.clone());
        if let Some(complete) = self.on_stop.take() {
            complete()
        }
        StopAck::Confirmed { effects_ref: None }
    }
    fn return_result(&mut self, _: &ToolReturnRequest) -> ReturnAck {
        panic!("unexpected tool result")
    }
}

#[derive(Default)]
pub struct Lookup {
    pub calls: Vec<ReconcileRequest>,
    pub reply: Option<ReceiptObservation>,
}
impl ReconcilePort for Lookup {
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
