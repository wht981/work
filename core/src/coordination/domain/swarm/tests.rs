use super::occupancy::Status;
use super::*;
use crate::coordination::{init, PROP_OPEN};
use handoff::api::code;
use handoff::api::coordination::{Bot, SelectCoordination};
use handoff::api::execution::ReturnToolResult;
use std::sync::{Arc, Barrier};

#[path = "fixture.rs"]
mod fixture;
use fixture::*;

#[path = "choice_tests.rs"]
mod choice_tests;

#[path = "link_tests.rs"]
mod link_tests;

fn actor() -> ActorContext {
    let mut a = ActorContext::user("user");
    a.permissions.extend(["execute".into(), "disclose".into()]);
    a
}

fn sim() -> Sim {
    let mut sim = Sim::default();
    sim.runs.insert(
        "parent".into(),
        Run {
            id: "parent".into(),
            request_id: "original".into(),
            revision: 4,
            state: "accepted".into(),
            actor_id: "user".into(),
            scope_id: "original".into(),
            grant_id: "original".into(),
            target_version: "v1".into(),
            origin_id: "local".into(),
            message_id: None,
            chat_id: Some("chat".into()),
            session_id: Some("original".into()),
            harness_id: None,
            bot_id: None,
            parent_run_id: None,
            retry_of: None,
            delivery_ids: None,
            native_run_id: None,
            checked_at: None,
        },
    );
    sim
}

fn choose() -> SelectCoordination {
    SelectCoordination {
        request_id: "confirm".into(),
        expected_revision: 1,
        proposal_id: "proposal".into(),
        choice: "select".into(),
    }
}

#[test]
fn selection_visibility_blocks_hidden_choices_without_consuming_the_request() {
    for choice in ["select", "withdraw"] {
        let db = Connection::open_in_memory().unwrap();
        seed(&db, false);
        let request = SelectCoordination {
            choice: choice.into(),
            ..choose()
        };
        let hidden = Facts {
            hide_proposal: true,
            ..Facts::default()
        };
        let domain = CoordinationDomain::new(&hidden);
        let before = domain.events(&db).unwrap();
        assert_eq!(
            domain
                .select_coordination(&db, &actor(), NOW, &request)
                .unwrap_err(),
            crate::coordination::hidden()
        );
        assert_eq!(domain.events(&db).unwrap(), before);

        let result = CoordinationDomain::new(&Facts::default())
            .select_coordination(&db, &actor(), NOW, &request)
            .unwrap();
        assert!(!result.replayed && !result.dispatched);
        assert_eq!(result.proposal.revision, 2);
    }
}

#[test]
fn selection_visibility_checks_current_access_before_replaying_a_receipt() {
    let db = Connection::open_in_memory().unwrap();
    seed(&db, false);
    let visible = Facts::default();
    let domain = CoordinationDomain::new(&visible);
    let saved = domain
        .select_coordination(&db, &actor(), NOW, &choose())
        .unwrap();
    let before = domain.events(&db).unwrap();
    let hidden = Facts {
        hide_proposal: true,
        ..Facts::default()
    };
    for choice in ["select", "withdraw"] {
        let request = SelectCoordination {
            choice: choice.into(),
            ..choose()
        };
        assert_eq!(
            CoordinationDomain::new(&hidden)
                .select_coordination(&db, &actor(), NOW, &request)
                .unwrap_err(),
            crate::coordination::hidden()
        );
    }

    let restored = domain
        .select_coordination(&db, &actor(), NOW, &choose())
        .unwrap();
    assert!(restored.replayed && !restored.dispatched);
    assert_eq!(restored.proposal, saved.proposal);
    assert_eq!(domain.events(&db).unwrap(), before);
}

fn seed(db: &Connection, select: bool) {
    init(db).unwrap();
    for id in ["one", "two", "three"] {
        bots::bot_insert(
            db,
            &bots::BotRow {
                bot: Bot {
                    id: id.into(),
                    name: id.into(),
                    owner_id: "user".into(),
                    revision: 1,
                    config_version: 1,
                    state: BOT_ENABLED.into(),
                },
                updated_ms: 0,
                updated_seq: 1,
            },
            NOW,
        )
        .unwrap();
    }
    let steps = vec!["A", "B", "C", "D"];
    let end = now_millis(END).unwrap();
    proposals::proposal_insert(
        db,
        &proposals::PropRow {
            prop: CoordinationProposal {
                id: "proposal".into(),
                revision: 1,
                user_id: "user".into(),
                scope_ref: "scope".into(),
                origin_ref: "origin".into(),
                origin_kind: "tool".into(),
                bot_id: Some("one".into()),
                config_version: Some(1),
                director_revision: None,
                chat_id: Some("chat".into()),
                task_id: Some("task".into()),
                reason: "check".into(),
                impact: "read".into(),
                uncertainty: None,
                evidence_refs: vec![],
                step_ids: steps.iter().map(|id| id.to_string()).collect(),
                as_of: NOW.into(),
                expires_at: END.into(),
                state: PROP_OPEN.into(),
            },
            as_of_ms: now_millis(NOW).unwrap(),
            expires_ms: end,
            updated_ms: 0,
            updated_seq: 1,
        },
        NOW,
    )
    .unwrap();
    for (pos, id) in steps.into_iter().enumerate() {
        proposals::step_insert(
            db,
            &proposals::StepRow {
                step: CoordinationStep {
                    id: id.into(),
                    proposal_id: "proposal".into(),
                    purpose: "check".into(),
                    target_ref: "report".into(),
                    input_refs: vec!["input".into()],
                    after: if id == "D" { vec!["B".into()] } else { vec![] },
                    return_scope_ref: "return".into(),
                    limit_ref: "budget".into(),
                    expires_at: END.into(),
                },
                expires_ms: end,
                pos: pos as i64,
            },
        )
        .unwrap();
    }
    if select {
        CoordinationDomain::new(&Facts::default())
            .select_coordination(db, &actor(), NOW, &choose())
            .unwrap();
    }
}

fn reserve(db: &Connection, exec: &Sim, step: &str) -> CoordResult<Claim> {
    let facts = Facts::default();
    CoordinationDomain::new(&facts).reserve_swarm_step(
        db,
        &actor(),
        NOW,
        &selection(step),
        &facts,
        exec,
    )
}

fn start(db: &Connection, exec: &mut Sim, step: &str) -> Claim {
    let claim = reserve(db, exec, step).unwrap();
    assert_ne!(claim.session_id, "original");
    assert_eq!(claim.chat_id, "chat");
    exec.start(&claim);
    let link = CoordinationDomain::new(&Facts::default())
        .link_step_run(
            db,
            &actor(),
            NOW,
            "proposal",
            step,
            &format!("run-{step}"),
            exec,
        )
        .unwrap();
    assert_eq!(link.parent_run_id.as_deref(), Some("parent"));
    claim
}

#[test]
fn three_workers_two_slots_stop_requires_confirmation_and_keeps_sibling() {
    let db = Connection::open_in_memory().unwrap();
    seed(&db, true);
    let mut exec = sim();
    let a = start(&db, &mut exec, "A");
    let b = start(&db, &mut exec, "B");
    assert_eq!((&*a.bot_id, &*b.bot_id), ("one", "two"));
    assert_ne!(a.session_id, b.session_id);
    // A stop request is not a receipt. B has no final proof, so C2 withholds D.
    assert_eq!(
        reserve(&db, &exec, "C").unwrap_err().code,
        code::WRITE_LOCK_HELD
    );
    assert!(reserve(&db, &exec, "D").is_err());
    assert_eq!(exec.links, 2);
    exec.runs.get_mut("run-A").unwrap().state = "interrupted".into();
    assert_eq!(a.status(&db, &exec).unwrap(), Status::Interrupted);
    assert!(reserve(&db, &exec, "A").is_err());
    let c = start(&db, &mut exec, "C");
    assert_eq!(c.bot_id, "three");
    assert_eq!(b.status(&db, &exec).unwrap(), Status::Running);
    assert_eq!(c.status(&db, &exec).unwrap(), Status::Running);
    assert_eq!(exec.links, 3);
    assert_eq!(
        exec.runs
            .values()
            .filter(|r| r.parent_run_id.is_some() && r.state == "accepted")
            .count(),
        2
    );
}

fn isolated_file(test: &str) -> std::path::PathBuf {
    let file = std::env::temp_dir().join(format!("swarm-{test}-{}.sqlite", std::process::id()));
    std::fs::File::create_new(&file).unwrap();
    file
}

#[test]
fn two_connections_race_for_one_step_only_one_claim_succeeds() {
    let file = isolated_file("race");
    seed(&Connection::open(&file).unwrap(), true);
    let barrier = Arc::new(Barrier::new(2));
    let results = std::thread::scope(|scope| {
        let launch = || {
            scope.spawn(|| {
                let db = Connection::open(&file).unwrap();
                barrier.wait();
                reserve(&db, &sim(), "A").map(|_| ()).map_err(|e| e.code)
            })
        };
        let (one, two) = (launch(), launch());
        [one.join().unwrap(), two.join().unwrap()]
    });
    std::fs::remove_file(file).unwrap();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(results.contains(&Err(code::WRITE_LOCK_HELD.to_string())));
}

#[test]
fn lost_node_unlinked_attempt_and_slow_receipt_freeze_across_reopen() {
    let file = isolated_file("restart");
    let mut exec = sim();
    {
        let db = Connection::open(&file).unwrap();
        seed(&db, true);
        let _unlinked = reserve(&db, &exec, "A").unwrap();
        start(&db, &mut exec, "B");
    }
    let db = Connection::open(&file).unwrap();
    let mut b = exec.runs.remove("run-B").unwrap();
    for step in ["A", "B", "C"] {
        assert_eq!(
            reserve(&db, &exec, step).unwrap_err().code,
            code::WRITE_LOCK_HELD
        );
    }
    for state in ["unknown", "accepted", "stopping"] {
        b.state = state.into();
        exec.runs.insert(b.id.clone(), b.clone());
        assert!(reserve(&db, &exec, "C").is_err());
    }
    b.state = "succeeded".into();
    let mut forged = b.clone();
    forged.grant_id = "other".into();
    exec.runs.insert(b.id.clone(), forged);
    assert!(reserve(&db, &exec, "C").is_err());
    exec.runs.insert(b.id.clone(), b);
    start(&db, &mut exec, "C");
    assert_eq!(exec.links, 2);
    drop(db);
    std::fs::remove_file(file).unwrap();
}

#[test]
fn unconfirmed_forged_task_stale_graph_or_bad_authority_never_reserve() {
    let db = Connection::open_in_memory().unwrap();
    seed(&db, false);
    let exec = sim();
    assert!(reserve(&db, &exec, "A").is_err());
    let facts = Facts::default();
    let dom = CoordinationDomain::new(&facts);
    dom.select_coordination(&db, &actor(), NOW, &choose())
        .unwrap();
    let before = db.total_changes();
    for bad in [
        Facts {
            exhausted: true,
            ..Facts::default()
        },
        Facts {
            revoked: true,
            ..Facts::default()
        },
        Facts {
            wrong_scope: true,
            ..Facts::default()
        },
        Facts {
            stale_env: true,
            ..Facts::default()
        },
        Facts {
            disabled: true,
            ..Facts::default()
        },
        Facts {
            same_session: true,
            ..Facts::default()
        },
        Facts {
            stale_input: true,
            ..Facts::default()
        },
        Facts {
            wrong_parent: true,
            ..Facts::default()
        },
        Facts {
            blocked: true,
            ..Facts::default()
        },
    ] {
        assert!(CoordinationDomain::new(&bad)
            .reserve_swarm_step(&db, &actor(), NOW, &selection("A"), &bad, &exec)
            .is_err());
    }
    for bad in [
        Selection {
            task_id: "forged".into(),
            ..selection("A")
        },
        Selection {
            proposal_revision: 1,
            ..selection("A")
        },
        Selection {
            graph_revision: 8,
            ..selection("A")
        },
        Selection {
            target_version: "v1".into(),
            ..selection("A")
        },
    ] {
        assert!(dom
            .reserve_swarm_step(&db, &actor(), NOW, &bad, &facts, &exec)
            .is_err());
    }
    assert!(dom
        .reserve_swarm_step(
            &db,
            &ActorContext::user("user"),
            NOW,
            &selection("A"),
            &facts,
            &exec
        )
        .is_err());
    assert_eq!(db.total_changes(), before);
    assert_eq!(exec.links, 0);
    assert!(reserve(&db, &exec, "A").is_ok());
}

#[test]
fn historical_selected_replay_after_disable_and_reenable_cannot_start_another_step() {
    let db = Connection::open_in_memory().unwrap();
    seed(&db, true);
    let mut exec = sim();
    let a = start(&db, &mut exec, "A");
    let facts = Facts::default();
    let dom = CoordinationDomain::new(&facts);
    let tx = db.unchecked_transaction().unwrap();
    tx.execute(
        "UPDATE coordination_bot SET state='disabled' WHERE id='one'",
        [],
    )
    .unwrap();
    dom.stale_bot_proposals(&tx, "one", None, NOW, now_millis(NOW).unwrap())
        .unwrap();
    tx.commit().unwrap();
    db.execute(
        "UPDATE coordination_bot SET state='enabled' WHERE id='one'",
        [],
    )
    .unwrap();
    let old = dom
        .select_coordination(&db, &actor(), NOW, &choose())
        .unwrap();
    assert!(old.replayed && old.proposal.state == PROP_SELECTED);
    assert_eq!(
        reserve(&db, &exec, "B").unwrap_err().code,
        code::REVISION_MISMATCH
    );
    assert_eq!(a.status(&db, &exec).unwrap(), Status::Running);
    assert_eq!(exec.links, 1);
}

#[test]
fn forged_child_or_other_parent_cannot_steal_a_pending_step() {
    let db = Connection::open_in_memory().unwrap();
    seed(&db, true);
    let mut exec = sim();
    let claim = reserve(&db, &exec, "A").unwrap();
    exec.start(&claim);
    let child = exec.runs["run-A"].clone();
    let facts = Facts::default();
    let dom = CoordinationDomain::new(&facts);
    let link =
        |exec: &mut Sim| dom.link_step_run(&db, &actor(), NOW, "proposal", "A", "run-A", exec);
    for wrong in [
        Run {
            parent_run_id: Some("elsewhere".into()),
            ..child.clone()
        },
        Run {
            chat_id: Some("new-chat".into()),
            ..child.clone()
        },
        Run {
            session_id: Some("original".into()),
            ..child.clone()
        },
        Run {
            target_version: "old".into(),
            ..child.clone()
        },
        Run {
            bot_id: Some("two".into()),
            ..child.clone()
        },
        Run {
            request_id: "other".into(),
            ..child.clone()
        },
    ] {
        exec.runs.insert("run-A".into(), wrong);
        assert!(link(&mut exec).is_err());
    }
    assert_eq!(exec.links, 0);
    assert_eq!(claim.status(&db, &exec).unwrap(), Status::Unknown);
    exec.runs.insert("run-A".into(), child);
    assert!(!link(&mut exec).unwrap().replayed);
    assert!(link(&mut exec).unwrap().replayed);
    assert_eq!(exec.links, 1);
}

#[test]
fn original_waiting_tool_only_old_revision_ended_parent_and_duplicates_do_not_send() {
    let db = Connection::open_in_memory().unwrap();
    seed(&db, true);
    let mut exec = sim();
    start(&db, &mut exec, "A");
    let facts = Facts::default();
    let dom = CoordinationDomain::new(&facts);
    let req = ReturnToolResult {
        request_id: "return".into(),
        expected_revision: 4,
        run_id: "parent".into(),
        call_id: "call-A".into(),
        review_run_id: "run-A".into(),
        delivery_id: "result".into(),
        version: "v2".into(),
    };
    let send = |exec: &mut Sim, req: &ReturnToolResult| {
        dom.return_to_origin(&db, &actor(), NOW, "A", req, exec)
    };
    assert!(send(&mut exec, &req).is_err());
    exec.runs.get_mut("run-A").unwrap().state = "succeeded".into();
    let moved = Facts {
        new_target: true,
        ..Facts::default()
    };
    let current = CoordinationDomain::new(&moved);
    assert!(current
        .return_to_origin(&db, &actor(), NOW, "A", &req, &mut exec)
        .is_err());
    for wrong in [
        ReturnToolResult {
            delivery_id: "other".into(),
            ..req.clone()
        },
        ReturnToolResult {
            version: "v1".into(),
            ..req.clone()
        },
        ReturnToolResult {
            expected_revision: 3,
            ..req.clone()
        },
        ReturnToolResult {
            run_id: "other".into(),
            ..req.clone()
        },
        ReturnToolResult {
            call_id: "call-B".into(),
            ..req.clone()
        },
    ] {
        assert!(send(&mut exec, &wrong).is_err());
    }
    for state in ["succeeded", "unknown", "failed", "interrupted"] {
        exec.runs.get_mut("parent").unwrap().state = state.into();
        assert!(send(&mut exec, &req).is_err());
    }
    assert_eq!(exec.sends, 0);
    exec.runs.get_mut("parent").unwrap().state = "accepted".into();
    let receipt = send(&mut exec, &req).unwrap();
    assert_eq!(receipt.tool_return.state, "unknown");
    assert!(
        current
            .return_to_origin(&db, &actor(), NOW, "A", &req, &mut exec)
            .unwrap()
            .replayed
    );
    assert!(send(&mut exec, &req).unwrap().replayed);
    let other = ReturnToolResult {
        request_id: "again".into(),
        ..req
    };
    assert!(send(&mut exec, &other).is_err());
    assert_eq!(exec.sends, 1);
}

#[test]
fn original_confirmation_versions_are_required_even_if_graph_and_request_both_move() {
    let db = Connection::open_in_memory().unwrap();
    seed(&db, true);
    let exec = sim();
    let facts = Facts {
        shifted: true,
        ..Facts::default()
    };
    let dom = CoordinationDomain::new(&facts);
    let err = dom
        .reserve_swarm_step(&db, &actor(), NOW, &shifted("A"), &facts, &exec)
        .unwrap_err();
    assert_eq!(err.code, code::REVISION_MISMATCH);
    // Simulate a pre-swarm selection. The old reply remains readable, but
    // reconstructing its approved input versions from current facts is unsafe.
    db.execute("UPDATE coordination_request SET result_json=json_remove(result_json,'$.versions') WHERE request_id='confirm'", []).unwrap();
    assert!(
        dom.select_coordination(&db, &actor(), NOW, &choose())
            .unwrap()
            .replayed
    );
    assert_eq!(
        reserve(&db, &exec, "A").unwrap_err().code,
        code::REVISION_MISMATCH
    );
    assert!(reservation(&db, "A").unwrap().is_none());
}

#[test]
fn failed_admission_commit_leaves_no_partial_claim() {
    let db = Connection::open_in_memory().unwrap();
    seed(&db, true);
    let exec = sim();
    db.execute_batch(
        "CREATE TRIGGER fail_claim BEFORE INSERT ON coordination_request
        WHEN NEW.action='ReserveSwarmStep' BEGIN SELECT RAISE(ABORT,'injected'); END;",
    )
    .unwrap();
    assert!(reserve(&db, &exec, "A").is_err());
    assert!(reservation(&db, "A").unwrap().is_none());
    db.execute_batch("DROP TRIGGER fail_claim").unwrap();
    assert!(reserve(&db, &exec, "A").is_ok());
    assert_eq!(exec.links, 0);
}
