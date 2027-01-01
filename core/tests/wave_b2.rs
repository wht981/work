//! Public project commands against a disposable graph. No execution port.
#[path = "wave_b2/fixture.rs"]
mod fixture;

use fixture::{register, select, Scratch};
use handoff::api::{
    delivery::Delivery,
    project::{ChangeTask, CreateTask, ReadTask, SetTaskDependency, Task},
};
use records::{
    compose::{DeliveryEvidenceAdapter, SessionPrincipal},
    delivery::DeliveryApi,
    project::{
        self, DenyAllAccess, Failure, NoDeliveryEvidence, NullTargetCatalog, ProjectDomain,
        PHASE_PENDING,
    },
};

use rusqlite::Connection;

const OWNER: &str = "owner";
const SCOPE: &str = "publish";

fn draft(key: &str) -> CreateTask {
    CreateTask {
        request_id: key.into(),
        title: key.into(),
        criteria: "verified report".into(),
        review_required: false,
        goal_ids: vec![],
        parent_id: None,
        parent_revision: None,
    }
}

fn read(id: &str) -> ReadTask {
    ReadTask {
        task_id: Some(id.into()),
        goal_id: None,
        include_archived: true,
    }
}

#[test]
fn wave_b2_reject() {
    let db = Connection::open_in_memory().unwrap();
    project::init(&db).unwrap();
    let domain = ProjectDomain::new(&db, &DenyAllAccess, &NullTargetCatalog, &NoDeliveryEvidence);
    let mut plan = ProjectDomain::task_plan("initial", 0);
    plan.drafts.extend([draft("source"), draft("target")]);
    plan.require("source", "target", SCOPE, "first");
    let receipt = domain.apply_plan(OWNER, "confirmed", &plan).unwrap();
    let source = &receipt.task_ids["source"];
    let target = &receipt.task_ids["target"];

    let before = db.total_changes();
    let mut cycle = ProjectDomain::task_plan("edit", receipt.graph_revision);
    cycle.existing.extend([source.clone(), target.clone()]);
    cycle.drafts.push(draft("middle"));
    cycle.require(target, "middle", "draft", "second");
    cycle.require("middle", source, SCOPE, "third");
    assert!(matches!(
        domain.validate_plan(&cycle),
        Err(Failure::Cycle(_))
    ));
    assert!(matches!(
        domain.apply_plan(OWNER, "edit", &cycle),
        Err(Failure::Cycle(_))
    ));
    assert_eq!(db.total_changes(), before);

    let mut missing = ProjectDomain::task_plan("edit", receipt.graph_revision);
    missing.drafts.push(draft("next"));
    missing.existing.push(source.clone());
    missing.require(source, "next", SCOPE, "one");
    missing.require("absent", "next", SCOPE, "two");
    assert!(matches!(
        domain.apply_plan(OWNER, "edit", &missing),
        Err(Failure::TargetMissing(_))
    ));
    assert_eq!(db.total_changes(), before);

    // A conflicting single-edge edit must not claim success with the old condition.
    let edge = SetTaskDependency {
        request_id: "replace".into(),
        task_id: target.clone(),
        expected_revision: 2,
        prerequisite_id: source.clone(),
        prerequisite_revision: 1,
        scope: SCOPE.into(),
        condition: Some("different".into()),
        linked: true,
    };
    assert!(matches!(
        domain.set_task_dependency(OWNER, &edge),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(db.total_changes(), before);
    assert_eq!(
        domain.read_task(&read(target)).unwrap()[0].dependencies[0].condition,
        "first"
    );

    // Removing a blocker releases the task only on the new graph.
    let mut stale = ProjectDomain::task_plan("edit", receipt.graph_revision);
    stale.drafts.push(draft("next"));
    domain.validate_plan(&stale).unwrap();
    domain
        .set_task_dependency(
            OWNER,
            &SetTaskDependency {
                linked: false,
                condition: None,
                ..edge
            },
        )
        .unwrap();
    let after = db.total_changes();
    let ids = std::slice::from_ref(target);
    assert!(matches!(
        domain.apply_plan(OWNER, "edit", &stale),
        Err(Failure::Conflict(_))
    ));
    assert!(matches!(
        domain.ready_tasks_at(ids, SCOPE, receipt.graph_revision),
        Err(Failure::Conflict(_))
    ));
    let fresh = domain.ready_tasks(ids, SCOPE).unwrap();
    assert_eq!(fresh.ready, ids);
    assert_eq!(db.total_changes(), after);
    let mut retry = ProjectDomain::task_plan("edit", fresh.graph_revision);
    retry.drafts = stale.drafts;
    let saved = domain.apply_plan(OWNER, "reconfirmed", &retry).unwrap();
    assert_eq!(saved.task_ids.len(), 1);
    assert_eq!(domain.events().unwrap().len(), 5);
}

#[test]
fn readiness_borrows_the_callers_transaction() {
    let db = Connection::open_in_memory().unwrap();
    project::init(&db).unwrap();
    let domain = ProjectDomain::new(&db, &DenyAllAccess, &NullTargetCatalog, &NoDeliveryEvidence);
    let task = domain.create_task(OWNER, &draft("only")).unwrap();
    let ids = [task.id];
    let tx = rusqlite::Transaction::new_unchecked(&db, rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let before = db.total_changes();
    let snapshot = domain.ready_tasks(&ids, SCOPE).unwrap();
    assert_eq!(snapshot.ready, ids);
    assert!(matches!(
        domain.ready_tasks_at(&ids, SCOPE, 0),
        Err(Failure::Conflict(_))
    ));
    assert_eq!(
        domain
            .ready_tasks_at(&ids, SCOPE, snapshot.graph_revision)
            .unwrap(),
        snapshot
    );
    assert!(!db.is_autocommit());
    assert_eq!(db.total_changes(), before);
    tx.rollback().unwrap();
}

fn complete(domain: &ProjectDomain<'_>, task: &Task, delivery: &Delivery) -> Task {
    let start = ChangeTask {
        request_id: format!("start-{}", delivery.id),
        task_id: task.id.clone(),
        expected_revision: task.revision,
        intent: "start".into(),
        reason: None,
        basis_id: Some("manual-handoff".into()),
        basis_revision: Some(1),
        version: None,
    };
    let active = domain.change_task(OWNER, &start).unwrap();
    domain
        .change_task(
            OWNER,
            &ChangeTask {
                request_id: format!("complete-{}", delivery.id),
                expected_revision: active.revision,
                intent: "complete".into(),
                basis_id: Some(delivery.id.clone()),
                basis_revision: Some(delivery.revision),
                version: Some(delivery.version.clone()),
                ..start
            },
        )
        .unwrap()
}

#[test]
fn wave_b2_normal() {
    let scratch = Scratch::new();
    let (core, mut db) = scratch.open();
    let session = SessionPrincipal::for_user(
        OWNER,
        "local",
        "account",
        "profile",
        "archive",
        "local",
        &["read", "write"],
    );
    let selected = select(&core, &db, &session);
    let api = DeliveryApi::new(OWNER);
    let evidence = DeliveryEvidenceAdapter::for_core(&core, &api, &session);
    let domain = ProjectDomain::new(&db, &DenyAllAccess, &NullTargetCatalog, &evidence);
    assert!(domain.events().unwrap().is_empty());

    // The host separately confirms the plan. The selected step supplies the draft key.
    let step = &selected.step_ids[0];
    let left = domain.create_task(OWNER, &draft("left")).unwrap();
    let right = domain.create_task(OWNER, &draft("right")).unwrap();
    let revision = domain.ready_tasks(&[], SCOPE).unwrap().graph_revision;
    let mut plan = ProjectDomain::task_plan(
        &format!("plan-{}-{}", selected.id, selected.revision),
        revision,
    );
    plan.existing.extend([left.id.clone(), right.id.clone()]);
    plan.drafts.push(CreateTask {
        title: selected.reason,
        ..draft(step)
    });
    plan.require(&left.id, step, SCOPE, "first");
    plan.require(&right.id, step, SCOPE, "second");
    domain.validate_plan(&plan).unwrap();
    let receipt = domain.apply_plan(OWNER, "confirm-plan", &plan).unwrap();
    let ids = [receipt.task_ids[step].clone()];
    let id = &ids[0];
    let initial = domain
        .ready_tasks_at(&ids, SCOPE, receipt.graph_revision)
        .unwrap();
    assert_eq!(initial.blocked[id].waiting.len(), 2);
    assert!(initial.ready.is_empty());
    assert_eq!(domain.ready_tasks(&ids, "draft").unwrap().ready, ids);

    let a = register(&mut db, &session, &left.id, "a", None);
    let b = register(&mut db, &session, &right.id, "b", None);
    let domain = ProjectDomain::new(&db, &DenyAllAccess, &NullTargetCatalog, &evidence);
    complete(&domain, &left, &a);
    let partial = domain.ready_tasks(&ids, SCOPE).unwrap();
    assert!(partial.ready.is_empty());
    assert!(matches!(&partial.blocked[id].waiting[..], [dep] if dep.prerequisite_id == right.id));
    complete(&domain, &right, &b);
    let ready = domain.ready_tasks(&ids, SCOPE).unwrap();
    assert_eq!(ready.ready, ids);
    assert!(matches!(
        domain.ready_tasks_at(&ids, SCOPE, partial.graph_revision),
        Err(Failure::Conflict(_))
    ));
    let events = domain.events().unwrap().len();

    let next = register(&mut db, &session, &right.id, "b2", Some(&b));
    assert_ne!(next.version, b.version);
    drop(db);
    drop(core);
    let (core, db) = scratch.open();
    let evidence = DeliveryEvidenceAdapter::for_core(&core, &api, &session);
    let domain = ProjectDomain::new(&db, &DenyAllAccess, &NullTargetCatalog, &evidence);
    let before = db.total_changes();
    assert_eq!(
        domain.apply_plan(OWNER, "confirm-plan", &plan).unwrap(),
        receipt
    );
    let blocked = domain
        .ready_tasks_at(&ids, SCOPE, ready.graph_revision)
        .unwrap();
    assert!(blocked.ready.is_empty());
    assert_eq!(blocked.blocked[id].waiting, partial.blocked[id].waiting);
    let view = domain.read_task(&read(id)).unwrap();
    assert_eq!(view[0].task.phase, PHASE_PENDING);
    assert_eq!(view[0].waiting[0].prerequisite_id, right.id);
    assert_eq!(domain.events().unwrap().len(), events);
    assert_eq!(db.total_changes(), before);
    for table in ["dispatch_grant", "dispatch_run", "coordination_step_run"] {
        let count: i64 = db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
}
