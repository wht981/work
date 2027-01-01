use super::*;

// Reopen through Core at the first port call to prove the underlying
// transaction has committed. Mutations also use the real public APIs.
struct Interleaving<'a> {
    case: &'a Case,
    wire: Wire,
    after_start: bool,
}

impl ExecutionPort for Interleaving<'_> {
    fn acquire(&mut self, req: &AcquireRequest) -> Option<Lease> {
        let observed = Core::open(&self.case.tmp.0).unwrap();
        let (run, scope) = self.case.proof(&observed, &self.case.task.id, 1).unwrap();
        assert_eq!(run.state, RUN_UNKNOWN);
        assert_eq!(run.id, req.run_id);
        assert_eq!(run.grant_id, req.grant_id);
        assert_eq!(scope.id, req.scope_id);
        if !self.after_start {
            assert!(self.case.change("pause").paused);
        }
        self.wire.acquire(req)
    }

    fn start(&mut self, lease: &Lease, req: &StartRequest) -> StartAck {
        assert!(self.after_start);
        let result = self.wire.start(lease, req);
        self.case.change("pause");
        self.case.change("resume");
        result
    }

    fn send(&mut self, _: &Lease, _: &SendRequest) -> SendAck {
        panic!("stale step was sent")
    }
    fn release(&mut self, lease: &Lease) {
        self.wire.release(lease)
    }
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

#[test]
fn pause_during_lease_does_not_send_or_assume_started_is_safe_to_retry() {
    for after_start in [false, true] {
        let case = Case::new();
        case.select(&case.choice).unwrap();
        case.allow().unwrap();
        let mut port = Interleaving {
            case: &case,
            wire: Wire::default(),
            after_start,
        };
        let result = case.send(&submit(), &mut port).unwrap();
        assert_eq!(
            result.run.state,
            if after_start {
                RUN_UNKNOWN
            } else {
                RUN_NOT_SENT
            }
        );
        assert_eq!(case.current().paused, !after_start);
        if !after_start {
            case.change("resume");
        }
        assert!(case.send(&submit(), &mut port).is_err());
        assert_eq!(port.wire.counts(), [1, usize::from(after_start), 0, 1]);
    }
}

#[test]
fn no_new_permission_from_replayed_selection_or_replaced_actor() {
    let mut case = Case::new();
    case.select(&case.choice).unwrap();
    case.allow().unwrap();
    let mut wire = Wire::default();
    for principal in [
        user().as_bot_actor("owner"),
        user().with_manager(true),
        user().without_permission("execute"),
        user().without_permission("disclose"),
        user().without_permission("write"),
    ] {
        case.owner = principal;
        assert!(case.send(&submit(), &mut wire).is_err());
        assert_eq!(wire.counts(), [0; 4]);
    }
    case.owner = user();
    let original = case.send(&submit(), &mut wire).unwrap();
    assert!(case.select(&case.choice).unwrap());
    case.inputs.readable_scopes.clear();
    assert!(case.send(&submit(), &mut wire).is_err());
    assert!(case.proof(&case.core, &case.task.id, 1).is_err());
    case.inputs.readable_scopes.insert(case.task.id.clone());
    assert_eq!(case.send(&submit(), &mut wire).unwrap().run, original.run);
    assert_eq!(wire.counts(), [1; 4]);
}

#[test]
fn a_second_approved_scope_cannot_reassign_an_unknown_step() {
    let case = Case::new();
    case.select(&case.choice).unwrap();
    case.allow().unwrap();
    let caller = case.caller();
    let mut other = case
        .core
        .execution_read_scope(
            &caller,
            NOW,
            &ReadExecutionScope {
                scope_id: "scope".into(),
            },
        )
        .unwrap()
        .scope;
    other.id = "other".into();
    other.route_ref = "another-route".into();
    case.core
        .execution_freeze_scope(&caller, &other, 1)
        .unwrap();
    case.core.execution_set_budget_pool("budget", 2).unwrap();
    case.core
        .execution_bind_scope_pool(&other.id, Some("budget"))
        .unwrap();
    let facts = CoordFactsAdapter::for_core(&case.core, &case.owner, &case.inputs);
    let api = DeliveryApi::new(case.owner.actor_id());
    let delivery = DeliveryEvidenceAdapter::for_core(&case.core, &api, &case.owner);
    let approval = case
        .core
        .execution_decide_task_grant(
            &caller,
            NOW,
            &DecideExecutionGrant {
                request_id: "allow-other".into(),
                scope_id: other.id.clone(),
                ..decision()
            },
            (
                &CoordinationDomain::new(&facts),
                &case.owner.actor_context(),
                &delivery,
            ),
        )
        .unwrap();
    let mut wire = Wire::default();
    let first = case.send(&submit(), &mut wire).unwrap().run;
    assert_eq!(first.state, RUN_UNKNOWN);
    let again = SubmitRun {
        scope_id: other.id.clone(),
        request_id: "other-submit".into(),
        ..submit()
    };
    assert_eq!(
        case.send(&again, &mut wire).unwrap_err().code,
        handoff::api::code::WRITE_LOCK_HELD
    );
    let grants = case
        .core
        .execution_read_scope(&caller, NOW, &ReadExecutionScope { scope_id: other.id })
        .unwrap()
        .grants;
    assert_eq!(grants, [approval.grant.unwrap()]);
    assert_eq!(wire.counts(), [1; 4]);
}
