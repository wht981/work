use super::super::{
    store, RunApprovalObservation, DECISION_ALLOW, KIND_INTERRUPTED, KIND_SUCCEEDED, RUN_ACCEPTED,
    RUN_INTERRUPTED, RUN_SUCCEEDED,
};
use super::{
    caller, decide_allow, freeze, obs_at, request_approval, scope_def, submit_req,
    temp_dispatch_db, MockExec, EXP, NOW,
};
use crate::Core;
use handoff::api::code;
use handoff::api::execution::{AnswerRunApproval, Run, StopRun};
use std::sync::{mpsc, Arc, Barrier};
use std::time::Duration;

// Both requests have the same purpose, but independent message origins and targets.
pub(super) fn prepare(core: &mut Core, id: &str, route: &str) {
    let c = caller();
    let mut scope = scope_def(id, "send", route);
    scope.origin_id = format!("origin-{id}");
    scope.target_id = format!("message-{id}");
    core.execution_set_target_version(&scope.target_id, &scope.target_version)
        .unwrap();
    freeze(core, &c, &scope);
    request_approval(core, &c, id);
    decide_allow(core, &c, id);
}

#[test]
fn competing_connections_spend_only_the_winners_grant() {
    let path = temp_dispatch_db("compete");
    let mut core = Core::open(&path).unwrap();
    prepare(&mut core, "a", "same");
    prepare(&mut core, "b", "same");
    let start = Arc::new(Barrier::new(2));
    let workers = ["a", "b"].map(|id| {
        let peer = Core::open(&path).unwrap();
        let start = start.clone();
        std::thread::spawn(move || {
            let mut port = MockExec::ready();
            start.wait();
            let result = peer.execution_submit_run(&caller(), NOW, &submit_req(id, id), &mut port);
            (id, result, port)
        })
    });
    let mut wins = 0;
    for worker in workers {
        let (id, result, port) = worker.join().unwrap();
        let grant = store::grant_for_scope(&core.db, id, 1).unwrap().unwrap();
        let request = store::request(&core.db, id).unwrap();
        match result {
            Ok(view) => {
                wins += 1;
                assert_eq!(grant.spent_by, Some(view.run.id));
                assert!(request.is_some());
                assert_eq!(
                    (port.acquire_calls, port.send_calls, port.release_calls),
                    (1, 1, 1)
                );
            }
            Err(err) => {
                assert_eq!(err.code, code::WRITE_LOCK_HELD);
                assert!(grant.spent_by.is_none() && request.is_none());
                assert_eq!(port.external_calls(), 0);
            }
        }
    }
    assert_eq!(wins, 1);
    drop(core);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn independent_threads_overlap_then_stop_b_and_continue_a() {
    let path = temp_dispatch_db("overlap");
    let mut core = Core::open(&path).unwrap();
    prepare(&mut core, "a", "thread-a");
    prepare(&mut core, "b", "thread-b");
    let peer = Core::open(&path).unwrap();
    let (entered, wait_a) = mpsc::channel();
    let (resume, wait_b) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut port = MockExec::ready();
        port.send_accept = true;
        port.on_send = Some(Box::new(move || {
            entered.send(()).unwrap();
            wait_b.recv_timeout(Duration::from_secs(30)).unwrap();
        }));
        let a = peer
            .execution_submit_run(&caller(), NOW, &submit_req("a", "a"), &mut port)
            .unwrap();
        assert_eq!((port.send_calls, port.release_calls), (1, 1));
        a.run
    });
    wait_a.recv_timeout(Duration::from_secs(30)).unwrap();
    let mut port = MockExec::ready();
    port.send_accept = true;
    let b = core.execution_submit_run(&caller(), NOW, &submit_req("b", "b"), &mut port);
    resume.send(()).unwrap();
    let a = worker.join().unwrap();
    let b = b.unwrap().run;
    assert_eq!((port.send_calls, port.release_calls), (1, 1));
    assert_eq!(
        (a.state.as_str(), b.state.as_str()),
        (RUN_ACCEPTED, RUN_ACCEPTED)
    );
    stop_one(&core, &a, &b, &mut port);
    drop(core);
    std::fs::remove_file(path).unwrap();
}

fn stop_one(core: &Core, a: &Run, b: &Run, port: &mut MockExec) {
    let approval = core
        .execution_record_run_approval(
            NOW,
            &RunApprovalObservation {
                run_id: a.id.clone(),
                route_id: "thread-a".into(),
                generation: 1,
                item_id: "i".into(),
                native_approval_id: "approve".into(),
                scope_id: "a".into(),
                expires_at: EXP.into(),
            },
        )
        .unwrap();
    let stop = StopRun {
        request_id: "stop".into(),
        expected_revision: b.revision,
        run_id: b.id.clone(),
    };
    let c = caller();
    let result = core.execution_stop_run(&c, NOW, &stop, port).unwrap();
    assert_eq!(result.stop.state, "confirmed");
    assert!(
        core.execution_stop_run(&c, NOW, &stop, port)
            .unwrap()
            .replayed
    );
    assert_eq!(port.stop_calls, 1);
    assert_eq!(
        (&port.stops[0].run_id, port.stops[0].route_id.as_str()),
        (&b.id, "thread-b")
    );
    assert_eq!(
        store::run(&core.db, &b.id).unwrap().unwrap().state,
        RUN_ACCEPTED
    );

    let interrupted = obs_at(b, "thread-b", "end", KIND_INTERRUPTED);
    let done = core.execution_observe_receipt(NOW, &interrupted).unwrap();
    assert_eq!(done.run.unwrap().state, RUN_INTERRUPTED);
    assert!(!store::run(&core.db, &b.id).unwrap().unwrap().writer_held);
    assert!(store::run(&core.db, &a.id).unwrap().unwrap().writer_held);
    let answer = AnswerRunApproval {
        request_id: "answer".into(),
        approval_id: approval.id,
        decision: DECISION_ALLOW.into(),
        expected_revision: approval.revision,
    };
    core.execution_answer_approval(&c, NOW, &answer, port)
        .unwrap();
    assert_eq!(port.answer_calls, 1);
    assert_eq!(
        (&port.answered[0].run_id, port.answered[0].route_id.as_str()),
        (&a.id, "thread-a")
    );
    let succeeded = obs_at(a, "thread-a", "end", KIND_SUCCEEDED);
    let done = core.execution_observe_receipt(NOW, &succeeded).unwrap();
    assert_eq!(done.run.unwrap().state, RUN_SUCCEEDED);
    assert!(!store::run(&core.db, &a.id).unwrap().unwrap().writer_held);
}

#[test]
fn unknown_fences_the_origin_and_the_target_across_new_routes() {
    let mut core = Core::memory().unwrap();
    let c = caller();
    prepare(&mut core, "a", "thread-a");
    let mut port = MockExec::ready();
    let run = core
        .execution_submit_run(&c, NOW, &submit_req("a", "a"), &mut port)
        .unwrap()
        .run;
    for (id, origin, target) in [
        ("same-action", "origin-a", "new-target"),
        ("same-target", "new-origin", "message-a"),
    ] {
        let mut s = scope_def(id, "send", "thread-b");
        s.origin_id = origin.to_string();
        s.target_id = target.to_string();
        core.execution_set_target_version(target, &s.target_version)
            .unwrap();
        freeze(&mut core, &c, &s);
        request_approval(&mut core, &c, id);
        let grant = decide_allow(&mut core, &c, id);
        let blocked = core.execution_submit_run(&c, NOW, &submit_req(id, id), &mut port);
        assert_eq!(blocked.unwrap_err().code, code::WRITE_LOCK_HELD);
        assert!(store::grant(&core.db, &grant.id)
            .unwrap()
            .unwrap()
            .spent_by
            .is_none());
        assert!(store::request(&core.db, id).unwrap().is_none());
    }
    assert!(store::run(&core.db, &run.id).unwrap().unwrap().writer_held);
    assert_eq!((port.acquire_calls, port.send_calls), (1, 1));
}
