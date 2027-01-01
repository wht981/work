use super::{
    environment::{bound, register, Probe},
    fixture::{caller, user, Scratch, EXP, NOW},
    ports::Wire,
    service::{Port, Service, LIMIT},
};
use handoff::api::{code, execution::*, ApiError};
use records::{dispatch::*, Core};
use std::{
    collections::HashSet,
    sync::{mpsc, Barrier},
    thread,
};

const SEED: u32 = 330;
const ATTEMPTS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Shared,
    Budget,
    Exclusive,
    Contended,
}

fn approve(core: &Core, id: &str, route: String) -> SubmitRun {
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
        content_ref: format!("draft-{id}"),
        route_ref: route,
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
    core.execution_decide_grant(
        &who,
        NOW,
        &DecideExecutionGrant {
            request_id: format!("allow-{id}"),
            expected_revision: 1,
            scope_id: id.into(),
            decision: DECISION_ALLOW.into(),
        },
    )
    .unwrap()
    .grant
    .unwrap();
    SubmitRun {
        request_id: format!("send-{id}"),
        scope_id: id.into(),
        expected_revision: 1,
    }
}

fn inputs(db: &Scratch, width: usize, case: Case) -> Vec<SubmitRun> {
    let mut core = db.open();
    register(&mut core);
    let mut probe = Probe::default();
    let mut routes = HashSet::new();
    let mut sessions = HashSet::new();
    let mut jobs = Vec::new();
    let mut seed = SEED;
    let mut preview = bound(&mut core, &mut probe, "session-0").0;
    for i in 0..width {
        if i > 0 && case != Case::Contended {
            preview = bound(&mut core, &mut probe, &format!("session-{i}")).0;
        }
        // Independent approvals and distinct resume routes, even for one native context.
        let route = core
            .harness_preview_route(NOW, &preview)
            .unwrap()
            .route
            .unwrap();
        assert!(routes.insert(route.id.clone()));
        sessions.insert(route.session_id.unwrap());
        jobs.push(approve(&core, &format!("job-{i}"), route.id));
        // Fixed input permutation. The scheduler is free to choose any winner.
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        jobs.swap(i, seed as usize % (i + 1));
    }
    assert_eq!(
        sessions.len(),
        if case == Case::Contended { 1 } else { width }
    );
    if case == Case::Budget {
        core.execution_set_budget_pool("budget", ATTEMPTS as i64)
            .unwrap();
        for job in &jobs {
            core.execution_bind_scope_pool(&job.scope_id, Some("budget"))
                .unwrap();
        }
    }
    jobs
}

struct ResultRow {
    outcome: Result<SubmitView, ApiError>,
    calls: [usize; 4],
}

fn race(db: &Scratch, jobs: &[SubmitRun], case: Case, peak: usize) -> Vec<ResultRow> {
    let service = Service::new();
    let start = Barrier::new(jobs.len());
    let connections: Vec<_> = jobs.iter().map(|_| db.open()).collect();
    thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        let mut workers = Vec::new();
        for (core, job) in connections.into_iter().zip(jobs) {
            let (service, start, tx) = (&service, &start, tx.clone());
            workers.push(scope.spawn(move || {
                start.wait();
                let mut port = Port::new(service, case, tx);
                let outcome =
                    core.execution_submit_run(&caller(&user("local")), NOW, job, &mut port);
                ResultRow {
                    outcome,
                    calls: port.counts(),
                }
            }));
        }
        drop(tx);
        let (leases, resumes): (Vec<_>, Vec<_>) = rx.into_iter().unzip();
        assert_eq!(leases.len(), peak);
        service.at_peak(&leases, case);
        for resume in resumes {
            resume.send(()).unwrap();
        }
        let results = workers.into_iter().map(|w| w.join().unwrap()).collect();
        service.check_cleanup(&leases, case);
        results
    })
}

fn verify_replay(core: &Core, job: &SubmitRun, row: ResultRow, case: Case) -> Option<String> {
    let who = caller(&user("local"));
    let mut replay_port = Wire::default();
    let query = ReadExecutionScope {
        scope_id: job.scope_id.clone(),
    };
    let grants = core.execution_read_scope(&who, NOW, &query).unwrap().grants;
    assert_eq!(grants.len(), 1);
    let expected = row.outcome.as_ref().ok().map(|view| &view.run.id);
    assert_eq!(grants[0].spent_by.as_ref(), expected);
    let replay = core.execution_submit_run(&who, NOW, job, &mut replay_port);
    assert_eq!(replay_port.counts(), [0; 4]);
    match row.outcome {
        Ok(view) => {
            assert!(!view.replayed);
            assert_eq!(view.run.request_id, job.request_id);
            assert_eq!(view.run.scope_id, job.scope_id);
            let again = replay.unwrap();
            assert!(again.replayed);
            assert_eq!(again.run, view.run);
            match view.run.state.as_str() {
                RUN_NOT_SENT if case == Case::Exclusive => assert_eq!(row.calls, [1, 0, 0, 0]),
                RUN_UNKNOWN if case == Case::Contended => assert_eq!(row.calls, [1; 4]),
                RUN_ACCEPTED if case != Case::Contended => assert_eq!(row.calls, [1; 4]),
                other => panic!("unexpected state {other}"),
            }
            Some(view.run.id)
        }
        Err(error) => {
            let expected = match case {
                Case::Contended => code::WRITE_LOCK_HELD,
                Case::Budget => code::NOT_PERMITTED,
                _ => panic!("unexpected rejection: {error:?}"),
            };
            assert_eq!(error.code, expected, "{error:?}");
            assert_eq!(row.calls, [0; 4]);
            assert_eq!(replay.unwrap_err().code, expected);
            None
        }
    }
}

pub fn exercise(width: usize, case: Case) {
    let db = Scratch::new();
    let jobs = inputs(&db, width, case);
    let peak = match case {
        Case::Shared => width,
        Case::Budget => ATTEMPTS,
        Case::Exclusive => LIMIT,
        Case::Contended => 1,
    };
    let results = race(&db, &jobs, case, peak);
    // Reopen only after all worker connections are gone. Even with capacity
    // restored, replaying a rejected or uncertain request must never send.
    let core = db.open();
    let mut runs = HashSet::new();
    let mut sends = 0;
    for (job, row) in jobs.iter().zip(results) {
        sends += row.calls[2];
        if let Some(id) = verify_replay(&core, job, row, case) {
            assert!(runs.insert(id));
        }
    }
    assert_eq!(
        runs.len(),
        if case == Case::Exclusive { width } else { peak }
    );
    assert_eq!(sends, peak);
    println!("C1 seed={SEED} case={case:?} width={width} runs={} peak_leases={peak} sends={sends} replay_sends=0 remaining=0", runs.len());
}
