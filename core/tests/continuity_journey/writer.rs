use super::{environment::*, fixture::*, ports::Wire};
use handoff::api::{code, execution::*, ApiError};
use records::{
    dispatch::{RunApprovalObservation, SubmitView},
    Core,
};
use std::sync::Barrier;

fn permit(core: &Core, id: &str, route: &str) -> SubmitRun {
    let who = caller(&user("local"));
    let scope = ExecutionScope {
        id: id.into(),
        revision: 1,
        actor_id: who.actor_id.clone(),
        origin_id: format!("origin-{id}"),
        action: "execute".into(),
        account_id: who.account_id.clone(),
        profile_id: who.profile_id.clone(),
        target_id: format!("target-{id}"),
        target_version: "1".into(),
        content_ref: format!("ref-{id}"),
        route_ref: route.into(),
        capability_revision: 1,
        limits_ref: "once".into(),
        expires_at: EXP.into(),
    };
    core.execution_set_target_version(&scope.target_id, "1")
        .unwrap();
    core.execution_freeze_scope(&who, &scope, 1).unwrap();
    core.execution_request_approval(
        &who,
        NOW,
        &RequestExecutionApproval {
            request_id: format!("ask-{id}"),
            expected_revision: 1,
            scope_id: id.into(),
        },
    )
    .unwrap();
    let grant = core
        .execution_decide_grant(
            &who,
            NOW,
            &DecideExecutionGrant {
                request_id: format!("allow-{id}"),
                expected_revision: 1,
                scope_id: id.into(),
                decision: "allow".into(),
            },
        )
        .unwrap()
        .grant
        .unwrap();
    assert!(grant.spent_by.is_none());
    SubmitRun {
        request_id: format!("submit-{id}"),
        scope_id: id.into(),
        expected_revision: 1,
    }
}

fn submit(core: &Core, req: &SubmitRun, wire: &mut Wire) -> Result<SubmitView, ApiError> {
    core.execution_submit_run(&caller(&user("local")), NOW, req, wire)
}

fn race(db: &Scratch, same: bool) {
    let mut core = db.open();
    register(&mut core);
    let mut p = Probe::default();
    let (a, _) = bound(&mut core, &mut p, "one");
    let b = if same {
        a.clone()
    } else {
        bound(&mut core, &mut p, "two").0
    };
    let left = core.harness_preview_route(NOW, &a).unwrap().route.unwrap();
    let right = core.harness_preview_route(NOW, &b).unwrap().route.unwrap();
    assert_ne!(left.id, right.id);
    assert_eq!(left.session_id == right.session_id, same);
    let requests = [
        permit(&core, "left", &left.id),
        permit(&core, "right", &right.id),
    ];
    drop(core);

    // Both connections are open before either submission can enter Core.
    let barrier = Barrier::new(2);
    let (a, b) = (db.open(), db.open());
    let launch = |core: Core, req: &SubmitRun| {
        let mut wire = Wire::default();
        barrier.wait();
        let result = submit(&core, req, &mut wire);
        (result, wire.counts())
    };
    let results = std::thread::scope(|scope| {
        let peer = scope.spawn(|| launch(a, &requests[0]));
        let other = launch(b, &requests[1]);
        [peer.join().unwrap(), other]
    });
    let expected = if same { 1 } else { 2 };
    let count = results.iter().filter(|(v, _)| v.is_ok()).count();
    let spent = db.count("SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL");
    let writers = db.count("SELECT count(*) FROM dispatch_run WHERE writer_held=1");
    let sends: usize = results.iter().map(|(_, calls)| calls[2]).sum();
    assert_eq!(
        (count, spent, writers, sends),
        (expected, expected as i64, expected as i64, expected),
        "{results:?}"
    );
    let core = db.open();
    for (request, (result, calls)) in requests.iter().zip(results) {
        let mut wire = Wire::default();
        match result {
            Ok(view) => {
                assert_eq!(calls, [1; 4]);
                assert_eq!(view.run.state, "unknown");
                let replay = submit(&core, request, &mut wire).unwrap();
                assert!(replay.replayed);
                assert_eq!(replay.run, view.run);
                let old = SubmitRun {
                    request_id: format!("again-{}", request.scope_id),
                    ..request.clone()
                };
                assert!(submit(&core, &old, &mut wire).is_err());
            }
            Err(e) => {
                assert_eq!(calls, [0; 4]);
                assert_eq!(e.code, code::WRITE_LOCK_HELD);
                assert_eq!(
                    submit(&core, request, &mut wire).unwrap_err().code,
                    code::WRITE_LOCK_HELD
                );
            }
        }
        assert_eq!(wire.counts(), [0; 4]);
    }
}

#[test]
fn w8_s07_normal() {
    race(&Scratch::new(), false);
    let db = Scratch::new();
    let mut core = db.open();
    register(&mut core);
    let (req, _) = bound(&mut core, &mut Probe::default(), "same");
    let first = core
        .harness_preview_route(NOW, &req)
        .unwrap()
        .route
        .unwrap();
    let second = core
        .harness_preview_route(NOW, &req)
        .unwrap()
        .route
        .unwrap();
    let mut wire = Wire {
        acknowledge: true,
        ..Default::default()
    };
    let old = submit(&core, &permit(&core, "first", &first.id), &mut wire)
        .unwrap()
        .run;
    assert_eq!(old.state, "accepted");
    let pending = core
        .execution_record_run_approval(
            NOW,
            &RunApprovalObservation {
                run_id: old.id,
                scope_id: old.scope_id,
                route_id: first.id,
                generation: 1,
                item_id: "i".into(),
                native_approval_id: "7".into(),
                expires_at: EXP.into(),
            },
        )
        .unwrap();
    let done = wire.receipt(0, "succeeded");
    assert!(core.execution_observe_receipt(NOW, &done).unwrap().recorded);
    let next = permit(&core, "next", &second.id);
    assert_eq!(
        submit(&core, &next, &mut wire).unwrap_err().code,
        code::WRITE_LOCK_HELD
    );
    assert_eq!(wire.counts(), [1; 4]);
    core.execution_resolve_approval_externally(NOW, &pending.id, "deny")
        .unwrap();
    assert_eq!(
        db.count("SELECT count(*) FROM dispatch_run WHERE writer_held=1"),
        0
    );
    let accepted = submit(&core, &next, &mut wire).unwrap();
    assert_eq!(accepted.run.state, "accepted");
    assert!(!core.execution_observe_receipt(NOW, &done).unwrap().recorded);
    assert_eq!(
        db.count("SELECT count(*) FROM dispatch_run WHERE writer_held=1"),
        1
    );
    assert_eq!(wire.counts(), [2; 4]);
}

#[test]
fn w8_s07_reject() {
    race(&Scratch::new(), true);
}
