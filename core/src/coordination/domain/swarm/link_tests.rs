use super::*;

fn legacy_child(exec: &mut Sim, id: &str) {
    let mut run = exec.runs["parent"].clone();
    run.id = id.into();
    run.request_id = format!("before-{id}");
    exec.runs.insert(run.id.clone(), run);
}

#[test]
fn late_commit_cannot_steal_a_new_reservation() {
    let file = isolated_file("late");
    let db = Connection::open(&file).unwrap();
    seed(&db, true);
    let mut exec = sim();
    legacy_child(&mut exec, "old");
    let facts = Facts::default();
    let domain = CoordinationDomain::new(&facts);
    let old = domain
        .link_step_run_precheck(&db, &actor(), NOW, "proposal", "A", "old", &exec)
        .unwrap();
    old.apply_bridge(&mut exec).unwrap();

    let claim = reserve(&Connection::open(&file).unwrap(), &exec, "A").unwrap();
    exec.start(&claim);
    let before = db.total_changes();
    assert_eq!(
        domain
            .link_step_run_commit(&db, &actor(), NOW, &old)
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
    assert_eq!(db.total_changes(), before);
    assert_eq!(links::child_for_step(&db, "A").unwrap(), None);
    assert_eq!(claim.status(&db, &exec).unwrap(), Status::Unknown);

    let link = domain
        .link_step_run(&db, &actor(), NOW, "proposal", "A", "run-A", &mut exec)
        .unwrap();
    assert!(!link.replayed);
    assert_eq!(claim.status(&db, &exec).unwrap(), Status::Running);
    assert_eq!(
        links::child_for_step(&db, "A").unwrap().as_deref(),
        Some("run-A")
    );
    assert!(links::step_run(&db, "old").unwrap().is_none());
    drop(db);
    std::fs::remove_file(file).unwrap();
}

#[test]
fn commit_checks_the_entire_reserved_attempt_even_with_the_same_request_id() {
    let db = Connection::open_in_memory().unwrap();
    seed(&db, true);
    let mut exec = sim();
    let mut claim = reserve(&db, &exec, "A").unwrap();
    exec.start(&claim);
    let facts = Facts::default();
    let domain = CoordinationDomain::new(&facts);
    let plan = domain
        .link_step_run_precheck(&db, &actor(), NOW, "proposal", "A", "run-A", &exec)
        .unwrap();
    plan.apply_bridge(&mut exec).unwrap();

    // Simulate replacement of both pieces of internally consistent evidence.
    let replace = |claim: &Claim| {
        let selected = fingerprint(&claim.selected).unwrap();
        let result = fingerprint(claim).unwrap();
        db.execute(
            "UPDATE coordination_request SET params=?1,result_json=?2 WHERE request_id=?3",
            [&selected, &result, &claim.submit.request_id],
        )
        .unwrap();
        let before = db.total_changes();
        assert_eq!(
            domain
                .link_step_run_commit(&db, &actor(), NOW, &plan)
                .unwrap_err()
                .code,
            code::REVISION_MISMATCH
        );
        assert_eq!(db.total_changes(), before);
        assert!(links::child_for_step(&db, "A").unwrap().is_none());
    };
    claim.selected.graph_revision += 1;
    replace(&claim);
    claim.selected.graph_revision -= 1;
    claim.submit.expected_revision += 1;
    replace(&claim);
    claim.submit.expected_revision -= 1;
    claim.config_version += 1;
    replace(&claim);
    db.execute(
        "DELETE FROM coordination_request WHERE request_id='swarm:A'",
        [],
    )
    .unwrap();
    assert!(domain
        .link_step_run_commit(&db, &actor(), NOW, &plan)
        .is_err());
    assert!(links::child_for_step(&db, "A").unwrap().is_none());
}

#[test]
fn legacy_commit_rechecks_versions_and_serializes_competing_plans() {
    let db = Connection::open_in_memory().unwrap();
    seed(&db, true);
    let mut exec = sim();
    legacy_child(&mut exec, "first");
    legacy_child(&mut exec, "second");
    let facts = Facts::default();
    let domain = CoordinationDomain::new(&facts);
    let precheck = |id: &str| {
        domain
            .link_step_run_precheck(&db, &actor(), NOW, "proposal", "A", id, &exec)
            .unwrap()
    };
    let competing_step = domain
        .link_step_run_precheck(&db, &actor(), NOW, "proposal", "B", "first", &exec)
        .unwrap();
    let first = precheck("first");
    let second = precheck("second");
    competing_step.apply_bridge(&mut exec).unwrap();
    first.apply_bridge(&mut exec).unwrap();
    second.apply_bridge(&mut exec).unwrap();
    let before = db.total_changes();
    assert_eq!(
        domain
            .link_step_run_commit(&db, &actor(), END, &first)
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
    for changed in [
        Facts {
            new_target: true,
            ..Facts::default()
        },
        Facts {
            stale_input: true,
            ..Facts::default()
        },
    ] {
        assert_eq!(
            CoordinationDomain::new(&changed)
                .link_step_run_commit(&db, &actor(), NOW, &first)
                .unwrap_err()
                .code,
            code::REVISION_MISMATCH
        );
    }
    assert_eq!(db.total_changes(), before);
    assert!(
        !domain
            .link_step_run_commit(&db, &actor(), NOW, &first)
            .unwrap()
            .replayed
    );
    let before = db.total_changes();
    assert_eq!(
        domain
            .link_step_run_commit(&db, &actor(), NOW, &competing_step)
            .unwrap_err()
            .code,
        code::REQUEST_MISMATCH
    );
    assert!(links::child_for_step(&db, "B").unwrap().is_none());
    assert_eq!(
        domain
            .link_step_run_commit(&db, &actor(), NOW, &second)
            .unwrap_err()
            .code,
        code::WRITE_LOCK_HELD
    );
    assert_eq!(db.total_changes(), before);
    assert_eq!(
        links::child_for_step(&db, "A").unwrap().as_deref(),
        Some("first")
    );
}

#[test]
fn replay_precedes_liveness_and_liveness_precedes_occupancy_without_bridge_io() {
    for reserved in [false, true] {
        let db = Connection::open_in_memory().unwrap();
        seed(&db, true);
        let mut exec = sim();
        let facts = Facts::default();
        let domain = CoordinationDomain::new(&facts);
        if reserved {
            start(&db, &mut exec, "A");
        } else {
            legacy_child(&mut exec, "run-A");
            domain
                .link_step_run(&db, &actor(), NOW, "proposal", "A", "run-A", &mut exec)
                .unwrap();
        }
        let reads = exec.reads.get();
        let mut check = |at: &str, expected: &str| {
            let before = db.total_changes();
            assert!(
                domain
                    .link_step_run(&db, &actor(), at, "proposal", "A", "run-A", &mut exec)
                    .unwrap()
                    .replayed
            );
            assert_eq!(
                domain
                    .link_step_run(&db, &actor(), at, "proposal", "A", "another", &mut exec)
                    .unwrap_err()
                    .code,
                expected
            );
            assert_eq!(db.total_changes(), before);
            assert_eq!(exec.reads.get(), reads);
            assert_eq!(exec.links, 1);
        };
        check(NOW, code::WRITE_LOCK_HELD);
        check(END, code::REVISION_MISMATCH);
        let tx = db.unchecked_transaction().unwrap();
        domain
            .stale_bot_proposals(&tx, "one", None, NOW, now_millis(NOW).unwrap())
            .unwrap();
        tx.commit().unwrap();
        check(NOW, code::TARGET_MISMATCH);
    }
}

#[test]
fn pending_original_run_can_recover_after_expiry_without_a_second_grant() {
    let db = Connection::open_in_memory().unwrap();
    seed(&db, true);
    let mut exec = sim();
    let claim = reserve(&db, &exec, "A").unwrap();
    exec.start(&claim);
    let facts = Facts {
        exhausted: true,
        ..Facts::default()
    };
    let domain = CoordinationDomain::new(&facts);
    let plan = domain
        .link_step_run_precheck(&db, &actor(), END, "proposal", "A", "run-A", &exec)
        .unwrap();
    plan.apply_bridge(&mut exec).unwrap();
    let before = db.total_changes();
    assert!(
        !domain
            .link_step_run_commit(&db, &actor(), END, &plan)
            .unwrap()
            .replayed
    );
    assert!(
        domain
            .link_step_run_commit(&db, &actor(), END, &plan)
            .unwrap()
            .replayed
    );
    assert_eq!(db.total_changes(), before + 1);
    assert_eq!(exec.links, 1);
    assert_eq!(claim.status(&db, &exec).unwrap(), Status::Running);
}
