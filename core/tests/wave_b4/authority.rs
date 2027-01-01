use super::*;

// NOW in seconds. An expiry at this instant is already invalid.
const AT: i64 = 1_798_156_800;

fn invalid_sessions() -> [SessionPrincipal; 4] {
    [
        user().with_grant_expiry(1, AT),
        user().with_grant_expiry(1, AT - 1),
        user().with_grant_expiry(0, AT + 1),
        user().with_grant_expiry(-1, AT + 1),
    ]
}

#[test]
fn invalid_session_cannot_choose_or_replay_choice() {
    let mut case = Case::new();
    for owner in invalid_sessions() {
        case.owner = owner;
        assert!(case.select(&case.choice).is_err());
    }
    case.owner = user().with_grant_expiry(1, AT + 1);
    assert!(!case.select(&case.choice).unwrap());
    for owner in invalid_sessions() {
        case.owner = owner;
        assert!(case.select(&case.choice).is_err());
    }
}

#[test]
fn invalid_session_cannot_approve_or_replay_approval() {
    let mut case = Case::new();
    case.select(&case.choice).unwrap();
    for owner in invalid_sessions() {
        case.owner = owner;
        assert!(case.allow().is_err());
    }
    case.owner = user().with_grant_expiry(1, AT + 1);
    let grant = case.allow().unwrap();
    for owner in invalid_sessions() {
        case.owner = owner;
        assert!(case.allow().is_err());
    }
    case.owner = user();
    assert_eq!(case.allow().unwrap(), grant);
}

#[test]
fn expiry_between_approval_and_submit_neither_sends_nor_spends() {
    let mut case = Case::new();
    case.select(&case.choice).unwrap();
    let grant = case.allow().unwrap();
    let mut wire = Wire::default();
    for owner in invalid_sessions() {
        case.owner = owner;
        let result = case.send(&submit(), &mut wire);
        assert_eq!(wire.counts(), [0; 4]);
        assert!(result.is_err());
    }
    case.owner = user().with_grant_expiry(1, AT + 1);
    assert!(case.proof(&case.core, &case.task.id, 1).is_err());
    assert_eq!(case.allow().unwrap(), grant);
    let sent = case.send(&submit(), &mut wire).unwrap();
    assert!(!sent.replayed);
    assert_eq!(sent.run.grant_id, grant.id);
    assert_eq!(wire.counts(), [1; 4]);
}

#[test]
fn old_request_and_read_grant_do_not_replace_current_session() {
    let mut case = Case::new();
    case.select(&case.choice).unwrap();
    case.allow().unwrap();
    let mut wire = Wire::default();
    let original = case.send(&submit(), &mut wire).unwrap().run;
    case.core
        .execution_register_read_grant("read", "source", "account", "profile", EXP)
        .unwrap();
    let query = ReconcileRun {
        request_id: "lookup".into(),
        run_id: original.id,
        expected_revision: original.revision,
    };
    let mut lookup = Lookup::default();
    for owner in invalid_sessions() {
        case.owner = owner;
        assert!(case.send(&submit(), &mut wire).is_err());
        assert!(case.proof(&case.core, &case.task.id, 1).is_err());
        assert!(case.reconcile(&query, &mut lookup).is_err());
    }
    assert!(lookup.calls.is_empty());
    case.owner = user();
    assert!(case.reconcile(&query, &mut lookup).unwrap().queried);
    case.owner = user().with_grant_expiry(1, AT);
    assert!(case.reconcile(&query, &mut lookup).is_err());
    assert_eq!(lookup.calls.len(), 1);
    assert_eq!(wire.counts(), [1; 4]);
}

#[derive(Clone, Copy)]
enum Change {
    Pause,
    PauseResume,
    ReplaceReadGrant,
}

struct ChangingLookup<'a> {
    case: &'a Case,
    lookup: Lookup,
    change: Change,
}

impl ReconcilePort for ChangingLookup<'_> {
    fn supports_reconcile(&self, _: &ReconcileRequest) -> bool {
        true
    }
    fn lookup(&mut self, req: &ReconcileRequest) -> Option<ReceiptObservation> {
        match self.change {
            Change::Pause | Change::PauseResume => {
                assert!(self.case.change("pause").paused);
                if matches!(self.change, Change::PauseResume) {
                    assert!(!self.case.change("resume").paused);
                }
            }
            Change::ReplaceReadGrant => {
                assert!(self.case.core.execution_revoke_read_grant("read").unwrap());
                self.case
                    .core
                    .execution_register_read_grant("new-read", "source", "account", "profile", EXP)
                    .unwrap();
            }
        }
        self.lookup.lookup(req)
    }
    fn supports_return(&self, _: &ReturnReconcileRequest) -> bool {
        false
    }
    fn lookup_return(&mut self, _: &ReturnReconcileRequest) -> Option<ReturnProof> {
        panic!("unexpected tool lookup")
    }
}

#[test]
fn pause_during_lookup_discards_the_reply_even_if_resumed_before_return() {
    for change in [Change::Pause, Change::PauseResume] {
        assert_changed_authority_discards_reply(change);
    }
}

#[test]
fn replacing_read_grant_does_not_revive_in_flight_reply() {
    assert_changed_authority_discards_reply(Change::ReplaceReadGrant);
}

fn assert_changed_authority_discards_reply(change: Change) {
    let case = Case::new();
    case.select(&case.choice).unwrap();
    case.allow().unwrap();
    let mut wire = Wire::default();
    let run = case.send(&submit(), &mut wire).unwrap().run;
    case.core
        .execution_register_read_grant("read", "source", "account", "profile", EXP)
        .unwrap();
    let query = ReconcileRun {
        request_id: "in-flight".into(),
        run_id: run.id.clone(),
        expected_revision: run.revision,
    };
    let mut port = ChangingLookup {
        case: &case,
        lookup: Lookup {
            reply: Some(wire.receipt(0, "accepted")),
            ..Default::default()
        },
        change,
    };
    let observed = case.reconcile(&query, &mut port);
    assert_eq!(port.lookup.calls.len(), 1);
    assert_eq!(case.proof(&case.core, &case.task.id, 1).unwrap().0, run);
    assert!(observed.is_err());
    if matches!(change, Change::Pause) {
        assert!(case.reconcile(&query, &mut port).is_err());
        case.change("resume");
    }
    let replay = case.reconcile(&query, &mut port.lookup).unwrap();
    assert!(replay.replayed && !replay.queried);
    assert_eq!(replay.run, run);
    assert_eq!(port.lookup.calls.len(), 1);
    port.lookup.reply = Some(wire.receipt(0, "accepted"));
    let fresh = ReconcileRun {
        request_id: "after-resume".into(),
        ..query
    };
    assert_eq!(
        case.reconcile(&fresh, &mut port.lookup).unwrap().run.state,
        "accepted"
    );
    assert_eq!(port.lookup.calls.len(), 2);
    assert_eq!(wire.counts(), [1; 4]);
}

#[test]
fn switched_source_and_stale_versions_cannot_reuse_approved_choice() {
    let mut case = Case::new();
    case.select(&case.choice).unwrap();
    case.allow().unwrap();
    let mut wire = Wire::default();
    case.owner = SessionPrincipal::for_user(
        "owner",
        "other-source",
        "account",
        "profile",
        "archive",
        "local",
        &[
            "read",
            "write",
            "approve",
            "execute",
            "disclose",
            "external_read",
        ],
    );
    assert!(case.select(&case.choice).is_err());
    assert!(case.allow().is_err());
    assert!(case.send(&submit(), &mut wire).is_err());
    case.owner = user();
    let stale = SubmitRun {
        expected_revision: 2,
        ..submit()
    };
    assert!(case.send(&stale, &mut wire).is_err());
    assert_eq!(wire.counts(), [0; 4]);
    case.send(&submit(), &mut wire).unwrap();
    assert!(case.send(&stale, &mut wire).is_err());
    case.core
        .execution_set_target_version("report", "v2")
        .unwrap();
    // Historical local choices remain readable. They cannot approve or submit.
    assert!(case.select(&case.choice).unwrap());
    assert!(case.allow().is_err());
    assert!(case.send(&submit(), &mut wire).is_err());
    assert_eq!(wire.counts(), [1; 4]);
}
