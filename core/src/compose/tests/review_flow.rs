use super::full_session;
use super::now_iso;
use super::now_s;
use super::open_core;
use super::FixedClock;
use super::MockSelections;
use super::OkEvidenceSource;
use crate::compose::ChatHarnessAdapter;
use crate::compose::DeliveryEvidenceAdapter;
use crate::compose::MaterialsAccessAdapter;
use crate::compose::MaterialsScopeAdapter;
use crate::compose::ScopeGrantFact;
use crate::delivery::DeliveryApi;
use crate::materials::MaterialsDomain;
use crate::materials::SelectionSnapshot;
use crate::materials::VersionObservation;
use crate::materials::KIND_TEXT;
use handoff::api::code;
use handoff::api::delivery::LinkEvidence;
use handoff::api::delivery::ReadDeliveries;
use handoff::api::delivery::RecordDecision;
use handoff::api::delivery::RegisterDelivery;
use handoff::api::project::ChangeTask;
use handoff::api::project::CreateProject;
use handoff::api::project::CreateTask;
use handoff::api::project::ReadProject;

#[test]
fn e2e_loop2_material_version_delivery_acceptance_version_rules_and_revoke() {
    let mut core = open_core();
    let session = full_session();

    // Real materials registration -> location inspection -> new version observation on location.
    let acc = MaterialsAccessAdapter {
        db: &core.db,
        session: &session,
        now: now_s(),
    };
    let dm = MaterialsDomain::with_access(&core.db, session.actor_id(), &acc);
    let snap = SelectionSnapshot {
        selection_id: "sel-e2e-m".into(),
        origin_id: "orig-e2e-m".into(),
        account_id: session.account_id().into(),
        root_id: "root-e2e".into(),
        host_id: Some("host-e2e".into()),
        object_id: "obj-e2e".into(),
        content_id: "c-v1".into(),
        kind: KIND_TEXT.into(),
        content: Some("初版".into()),
        seq: 1,
        observed_at: now_iso(),
    };
    let sels = MockSelections { snap };
    let reg = dm
        .register_material(
            &handoff::api::files::RegisterMaterial {
                request_id: "e2e-mat-reg".into(),
                selection_id: "sel-e2e-m".into(),
                source_id: None,
                expected_revision: None,
            },
            &sels,
        )
        .unwrap();

    struct SrcRead2;
    impl crate::materials::SourceReadPort for SrcRead2 {
        fn inspect(
            &self,
            req: &crate::materials::InspectRequest,
        ) -> crate::materials::PortResult<crate::materials::InspectReply> {
            Ok(crate::materials::InspectReply::Resolved(
                crate::materials::DirFact {
                    host_id: req.host_id.clone(),
                    root_id: req.root_id.clone(),
                    directory_id: req.candidate_id.clone(),
                    root_path: "/r".into(),
                    resolved_path: "/r/dir".into(),
                    link_escaped: false,
                    repository_id: None,
                    worktree_id: None,
                    worktree_fact: None,
                },
            ))
        }
        fn read(
            &self,
            _: &crate::materials::ReadRequest,
        ) -> crate::materials::PortResult<crate::materials::ReadReply> {
            Err(crate::materials::Failure::Unavailable("unused".into()))
        }
    }
    let scope_grants = [ScopeGrantFact {
        scope_id: "scope-loc-e2e".into(),
        host_id: "host-e2e".into(),
        root_id: "root-e2e".into(),
        directory_id: None,
        revision: 1,
    }];
    let scope_acc = MaterialsScopeAdapter {
        session: &session,
        grants: &scope_grants,
    };
    dm.inspect_location(
        "loc-key-e2e",
        &handoff::api::files::InspectLocation {
            source_id: reg.source.id.clone(),
            source_revision: reg.source.revision,
            candidate_id: "dir-e2e".into(),
            scope_id: "scope-loc-e2e".into(),
            project_id: None,
            harness_id: None,
        },
        &scope_acc,
        Some(&SrcRead2),
        None,
    )
    .unwrap();
    let (loc_id, loc_rev): (String, i64) = core
        .db
        .query_row(
            "SELECT id, revision FROM files_locations ORDER BY rowid DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(loc_rev >= 1);

    let v2_id = format!("{}-v2", reg.version.id);
    dm.observe_material_version(
        &reg.material.id,
        &VersionObservation {
            version_id: v2_id.clone(),
            content_id: "c-v2-e2e".into(),
            kind: KIND_TEXT.into(),
            content: Some("第二版".into()),
            seq: 2,
            observed_at: now_iso(),
            location_id: Some(loc_id.clone()),
            repository_id: None,
            commit_id: None,
            relative_id: None,
        },
    )
    .unwrap();
    let mv_loc: Option<String> = core
        .db
        .query_row(
            "SELECT location_id FROM files_versions WHERE id=?1",
            [&v2_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        mv_loc.as_deref(),
        Some(loc_id.as_str()),
        "material v2 bound to verified work location"
    );
    let ch_h = ChatHarnessAdapter {
        db: &core.db,
        session: &session,
        now: now_s(),
    };
    let mat_info = crate::chat::ChatHarnessPort::material(&ch_h, &reg.material.id).unwrap();
    assert_eq!(mat_info.state, crate::chat::MaterialState::Available);
    assert_eq!(
        crate::chat::ChatHarnessPort::material_version(&ch_h, &reg.material.id, &v2_id),
        crate::chat::MaterialState::Available
    );

    // Project + task with review_required.
    let p = core
        .compose_create_project(
            &session,
            &CreateProject {
                request_id: "e2e-proj".into(),
                name: "验收项目".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    let task = core
        .compose_create_task(
            &session,
            &CreateTask {
                request_id: "e2e-task".into(),
                title: "交付实现".into(),
                criteria: "c-accept".into(),
                review_required: true,
                goal_ids: vec![],
                parent_id: None,
                parent_revision: None,
            },
        )
        .unwrap();

    // Delivery linked to material v2 and version label "C".
    let api = DeliveryApi::new("user-1");
    api.ingest_artifact(&mut core.db, "art-e2e").unwrap();
    api.ingest_artifact_version(
        &mut core.db,
        "av-e2e-C",
        "art-e2e",
        "C",
        Some(&reg.material.id),
        Some(&v2_id),
    )
    .unwrap();
    api.confirm_current_version(&mut core.db, "art-e2e", "C")
        .unwrap();
    let rep = api
        .ingest_report(
            &mut core.db,
            &handoff::api::delivery::Report {
                id: "rep-e2e".into(),
                source_id: "src-rep".into(),
                account_id: session.account_id().into(),
                external_id: "ext-e2e".into(),
                event_id: "ev-e2e".into(),
                observed_at: now_iso(),
                recorded_at: now_iso(),
                text_ref: None,
                state: "available".into(),
                revision: 1,
            },
        )
        .unwrap();
    let d1 = core
        .compose_delivery_register(
            &session,
            &FixedClock,
            &RegisterDelivery {
                request_id: "e2e-del-reg".into(),
                report_ids: vec![rep.id.clone()],
                artifact_version_ids: vec!["av-e2e-C".into()],
                recipient_id: "user-1".into(),
                criteria: "c-accept".into(),
                task_ids: vec![task.id.clone()],
                supersedes_id: None,
                expected_revision: None,
            },
        )
        .unwrap();
    assert_eq!(d1.delivery.version, "C");
    let point = d1.points[0].clone();
    let le = core
        .compose_delivery_link_evidence(
            &session,
            &FixedClock,
            &OkEvidenceSource,
            &LinkEvidence {
                request_id: "e2e-le-1".into(),
                delivery_id: d1.delivery.id.clone(),
                expected_revision: d1.delivery.revision,
                report_id: rep.id.clone(),
                target_id: point.target_id.clone(),
                version: point.version.clone(),
                criterion: "c-accept".into(),
                method: "manual-check".into(),
                finding: "pass".into(),
                supersedes_id: None,
                reason: None,
            },
        )
        .unwrap();

    // Task start -> submit with delivery evidence (runs DeliveryEvidencePort inside project write tx!).
    let t1 = core
        .compose_change_task(
            &session,
            &ChangeTask {
                request_id: "e2e-t-start".into(),
                task_id: task.id.clone(),
                expected_revision: task.revision,
                intent: "start".into(),
                reason: None,
                basis_id: Some("basis-start".into()),
                version: None,
                basis_revision: Some(1),
            },
        )
        .unwrap();
    let d1_rev_now: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dapi_deliveries WHERE id=?1",
            [&d1.delivery.id],
            |r| r.get(0),
        )
        .unwrap();
    let t2 = core
        .compose_change_task(
            &session,
            &ChangeTask {
                request_id: "e2e-t-submit".into(),
                task_id: task.id.clone(),
                expected_revision: t1.revision,
                intent: "submit".into(),
                reason: None,
                basis_id: Some(d1.delivery.id.clone()),
                version: Some("C".into()),
                basis_revision: Some(d1_rev_now),
            },
        )
        .unwrap();
    assert_eq!(t2.phase, crate::project::PHASE_REVIEW);

    // Complete before any decision fails (Basis) and stays review.
    let early_complete = core.compose_change_task(
        &session,
        &ChangeTask {
            request_id: "e2e-c-early".into(),
            task_id: task.id.clone(),
            expected_revision: t2.revision,
            intent: "complete".into(),
            reason: None,
            basis_id: None,
            version: None,
            basis_revision: None,
        },
    );
    assert!(matches!(
        early_complete,
        Err(crate::project::Failure::Basis(_))
    ));

    // adopt is still open -> complete must NOT treat adopt as acceptance.
    let p_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dapi_points WHERE id=?1",
            [&point.id],
            |r| r.get(0),
        )
        .unwrap();
    core.compose_delivery_decision(
        &session,
        &FixedClock,
        &RecordDecision {
            request_id: "e2e-dec-adopt".into(),
            point_ids: vec![point.id.clone()],
            expected_revisions: vec![p_rev],
            delivery_ids: vec![d1.delivery.id.clone()],
            target_ids: vec![point.target_id.clone()],
            versions: vec![point.version.clone()],
            criterion: "c-accept".into(),
            action: "adopt".into(),
            evidence_ids: vec![le.evidence.id.clone()],
            reason: "".into(),
            supersedes_ids: None,
        },
    )
    .unwrap();
    let after_adopt_complete = core.compose_change_task(
        &session,
        &ChangeTask {
            request_id: "e2e-c-after-adopt".into(),
            task_id: task.id.clone(),
            expected_revision: t2.revision,
            intent: "complete".into(),
            reason: None,
            basis_id: None,
            version: None,
            basis_revision: None,
        },
    );
    assert!(matches!(
        after_adopt_complete,
        Err(crate::project::Failure::Basis(_))
    ));

    // Explicit accept (adopt -> accept ordinary transition) then complete succeeds.
    let p_rev2: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dapi_points WHERE id=?1",
            [&point.id],
            |r| r.get(0),
        )
        .unwrap();
    core.compose_delivery_decision(
        &session,
        &FixedClock,
        &RecordDecision {
            request_id: "e2e-dec-accept".into(),
            point_ids: vec![point.id.clone()],
            expected_revisions: vec![p_rev2],
            delivery_ids: vec![d1.delivery.id.clone()],
            target_ids: vec![point.target_id.clone()],
            versions: vec![point.version.clone()],
            criterion: "c-accept".into(),
            action: "accept".into(),
            evidence_ids: vec![le.evidence.id.clone()],
            reason: "".into(),
            supersedes_ids: None,
        },
    )
    .unwrap();
    let t_done = core
        .compose_change_task(
            &session,
            &ChangeTask {
                request_id: "e2e-c-done".into(),
                task_id: task.id.clone(),
                expected_revision: t2.revision,
                intent: "complete".into(),
                reason: None,
                basis_id: None,
                version: None,
                basis_revision: None,
            },
        )
        .unwrap();
    assert_eq!(t_done.phase, crate::project::PHASE_COMPLETED);

    // Old evidence cannot accept new version: adapter check_acceptance version mismatch returns Rejected.
    {
        let ev_adapter = DeliveryEvidenceAdapter {
            api: &api,
            db: &core.db,
            session: &session,
        };
        let mismatch = crate::project::DeliveryEvidencePort::check_acceptance(
            &ev_adapter,
            &crate::project::AcceptanceQuery {
                delivery_id: d1.delivery.id.clone(),
                task_id: task.id.clone(),
                version: "D".into(),
                criteria: "c-accept".into(),
            },
        );
        assert!(matches!(mismatch, crate::project::PortOutcome::Rejected(_)));
    }
    // Target's current_version advanced to D -> record_decision on old point version C is stale and rejected.
    api.ingest_artifact_version(
        &mut core.db,
        "av-e2e-D",
        "art-e2e",
        "D",
        Some(&reg.material.id),
        Some(&v2_id),
    )
    .unwrap();
    api.confirm_current_version(&mut core.db, "art-e2e", "D")
        .unwrap();
    let d1_fresh_rev: i64 = core
        .db
        .query_row(
            "SELECT revision FROM dapi_deliveries WHERE id=?1",
            [&d1.delivery.id],
            |r| r.get(0),
        )
        .unwrap();
    let d_sup = core
        .compose_delivery_register(
            &session,
            &FixedClock,
            &RegisterDelivery {
                request_id: "e2e-del-d".into(),
                report_ids: vec![rep.id.clone()],
                artifact_version_ids: vec!["av-e2e-D".into()],
                recipient_id: "user-1".into(),
                criteria: "c-accept".into(),
                task_ids: vec![task.id.clone()],
                supersedes_id: Some(d1.delivery.id.clone()),
                expected_revision: Some(d1_fresh_rev),
            },
        )
        .unwrap();
    assert_ne!(d_sup.delivery.id, d1.delivery.id);
    let ev_adapter2 = DeliveryEvidenceAdapter {
        api: &api,
        db: &core.db,
        session: &session,
    };
    assert!(matches!(
        crate::project::DeliveryEvidencePort::check_acceptance(
            &ev_adapter2,
            &crate::project::AcceptanceQuery {
                delivery_id: d1.delivery.id.clone(),
                task_id: task.id.clone(),
                version: "C".into(),
                criteria: "c-accept".into(),
            }
        ),
        crate::project::PortOutcome::Rejected(_)
    ));
    assert!(matches!(
        crate::project::DeliveryEvidencePort::check_delivery(
            &ev_adapter2,
            &crate::project::DeliveryQuery {
                delivery_id: d1.delivery.id.clone(),
                task_id: task.id.clone(),
                version: "C".into(),
                delivery_revision: d1_fresh_rev,
            }
        ),
        crate::project::PortOutcome::Rejected(_)
    ));

    // Revoked session permissions reject project write/read and delivery read / adapter checks.
    let no_write = session.clone().without_permission("write");
    assert!(matches!(
        core.compose_change_task(
            &no_write,
            &ChangeTask {
                request_id: "e2e-revoked-w".into(),
                task_id: task.id.clone(),
                expected_revision: t_done.revision,
                intent: "reopen".into(),
                reason: None,
                basis_id: None,
                version: None,
                basis_revision: None,
            }
        ),
        Err(crate::project::Failure::Denied)
    ));
    let no_read = session.clone().without_permission("read");
    assert!(matches!(
        core.compose_read_project(
            &no_read,
            &ReadProject {
                project_id: Some(p.id.clone()),
                name: None,
                include_archived: true
            }
        ),
        Err(crate::project::Failure::Denied)
    ));
    assert!(core
        .compose_delivery_read(
            &no_read,
            &ReadDeliveries {
                delivery_ids: Some(vec![d1.delivery.id.clone()]),
                task_id: None,
                after: None,
                limit: 10,
                include_history: false
            }
        )
        .is_err());
    let mut acc_rev = session.delivery_access();
    acc_rev.read = crate::delivery::Grant::Revoked;
    let dr_err = api
        .read_deliveries(
            &core.db,
            &acc_rev,
            &ReadDeliveries {
                delivery_ids: Some(vec![d1.delivery.id.clone()]),
                task_id: None,
                after: None,
                limit: 10,
                include_history: false,
            },
        )
        .unwrap_err();
    assert_eq!(dr_err.code, code::AUTHORIZATION_WITHDRAWN);
    let ev_no_write = DeliveryEvidenceAdapter {
        api: &api,
        db: &core.db,
        session: &no_write,
    };
    assert!(matches!(
        crate::project::DeliveryEvidencePort::check_delivery(
            &ev_no_write,
            &crate::project::DeliveryQuery {
                delivery_id: d_sup.delivery.id.clone(),
                task_id: task.id.clone(),
                version: "D".into(),
                delivery_revision: d_sup.delivery.revision,
            }
        ),
        crate::project::PortOutcome::Rejected(_)
    ));
}
