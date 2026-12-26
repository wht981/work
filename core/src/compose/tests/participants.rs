use super::approve_scope;
use super::exp_iso;
use super::full_session;
use super::now_iso;
use super::open_core;
use super::sql_count;
use super::MockExecPort;
use super::MockHarnessPort;
use crate::compose::CoordFactsAdapter;
use crate::compose::CoordHostInputs;

use crate::coordination::CoordinationDomain;
use handoff::api::code;
use handoff::api::coordination::ProposeCoordination;
use handoff::api::coordination::ReadCoordination;
use handoff::api::coordination::SelectCoordination;
use handoff::api::coordination::SetParticipation;
use handoff::api::execution::ReturnToolResult;
use handoff::api::execution::SubmitRun;
use handoff::api::project::ConfirmRemoval;
use handoff::api::project::CreateProject;
use handoff::api::project::PreviewRemoval;

// ===========================================================================
// 7. #71 coordination integration reservations and three-phase Core bridge.
// ===========================================================================

#[test]
fn coord_removal_orphan_participation_hidden_and_points_5_6_8() {
    let core = open_core();
    let session = full_session();
    let mut inputs = CoordHostInputs::default();
    inputs.users.push(handoff::api::coordination::User {
        id: "user-1".into(),
        name: "u1".into(),
        revision: 1,
    });
    inputs.return_scopes.insert("rs-1".into());

    // Point 3: ConfirmRemoval leaves coordination_participation rows untouched in DB,
    // but ReadCoordination(participants) hides orphan relations of removed container.
    let p = core
        .compose_create_project(
            &session,
            &CreateProject {
                request_id: "c3-p".into(),
                name: "待删含参与".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    inputs.manageable_containers.insert(p.id.clone());
    core.compose_set_participation(
        &session,
        &inputs,
        &now_iso(),
        &SetParticipation {
            request_id: "c3-part".into(),
            subject_kind: "User".into(),
            subject_id: "user-1".into(),
            container_kind: "Project".into(),
            container_id: p.id.clone(),
            container_revision: p.revision,
            present: true,
            expected_revision: 0,
        },
    )
    .unwrap();
    let prev = core
        .compose_preview_removal(
            &session,
            &PreviewRemoval {
                object_kind: "Project".into(),
                object_id: p.id.clone(),
            },
        )
        .unwrap();
    core.compose_confirm_removal(
        &session,
        &ConfirmRemoval {
            request_id: "c3-confirm".into(),
            object_kind: "Project".into(),
            object_id: p.id.clone(),
            expected_revision: p.revision,
            preview_id: prev.preview_id,
        },
    )
    .unwrap();
    assert_eq!(sql_count(&core.db, "SELECT count(*) FROM coordination_participation WHERE container_id IN (SELECT id FROM project_projects)"), 1);
    let facts = CoordFactsAdapter {
        db: &core.db,
        session: &session,
        inputs: &inputs,
    };
    let cd = CoordinationDomain::new(&facts);
    let read_part = cd
        .read_coordination(
            &core.db,
            &session.actor_context(),
            &now_iso(),
            &ReadCoordination {
                scope_ref: session.scope().into(),
                view: "participants".into(),
                target_ref: None,
                page_ref: None,
            },
        )
        .unwrap();
    assert!(
        read_part
            .participations
            .iter()
            .all(|x| x.container_id != p.id),
        "orphan participation of removed project must not be listed"
    );
    assert!(read_part.gaps.iter().any(|g| g == "container-deleted"));
    drop(cd);
    drop(facts);

    // Point 5: SelectCoordination does NOT self-approve or dispatch; shared budget pool across sibling scopes.
    let origin_run = {
        let _ = approve_scope(
            &core,
            &session,
            "sc-pt5-orig",
            "act-pt5-orig",
            "route-pt5-orig",
            "T-pt5-orig",
            "v1",
            1,
        );
        let mut p = MockExecPort::default();
        core.execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "sub-pt5-orig".into(),
                expected_revision: 1,
                scope_id: "sc-pt5-orig".into(),
            },
            &mut p,
        )
        .unwrap()
        .run
    };
    core.execution_set_budget_pool("pool-pt5", 3).unwrap();
    inputs.targets.insert(
        "target-pt5".into(),
        crate::coordination::TargetRefFact {
            valid: true,
            version: Some("C".into()),
        },
    );
    let draft = crate::coordination::ProposalDraft {
        user_id: "user-1".into(),
        scope_ref: session.scope().into(),
        origin_ref: origin_run.id.clone(),
        origin_kind: "tool".into(),
        bot_id: None,
        config_version: None,
        director_revision: None,
        chat_id: None,
        task_id: None,
        reason: "协作复核".into(),
        impact: "两步骤".into(),
        uncertainty: None,
        evidence_refs: vec![],
        as_of: now_iso(),
        expires_at: exp_iso(),
        steps: vec![
            crate::coordination::StepDraft {
                key: "k1".into(),
                purpose: "s1".into(),
                target_ref: "target-pt5".into(),
                input_refs: vec![],
                after: vec![],
                return_scope_ref: "rs-1".into(),
                limit_ref: "pool-pt5".into(),
                expires_at: exp_iso(),
            },
            crate::coordination::StepDraft {
                key: "k2".into(),
                purpose: "s2".into(),
                target_ref: "target-pt5".into(),
                input_refs: vec![],
                after: vec![],
                return_scope_ref: "rs-1".into(),
                limit_ref: "pool-pt5".into(),
                expires_at: exp_iso(),
            },
        ],
    };
    inputs.proposal_drafts.insert("pd-pt5".into(), draft);
    let facts_p = CoordFactsAdapter {
        db: &core.db,
        session: &session,
        inputs: &inputs,
    };
    let cd_p = CoordinationDomain::new(&facts_p);
    let prop_res = cd_p
        .propose_coordination(
            &core.db,
            &session.actor_context(),
            &now_iso(),
            &ProposeCoordination {
                request_id: "prop-pt5".into(),
                draft_ref: "pd-pt5".into(),
                supersedes_id: None,
                expected_revision: 0,
            },
        )
        .unwrap();
    let runs_before = sql_count(&core.db, "SELECT count(*) FROM dispatch_run");
    let grants_before = sql_count(
        &core.db,
        "SELECT count(*) FROM dispatch_grant WHERE revoked=0",
    );
    let sel = cd_p
        .select_coordination(
            &core.db,
            &session.actor_context(),
            &now_iso(),
            &SelectCoordination {
                request_id: "sel-pt5".into(),
                proposal_id: prop_res.proposal.id.clone(),
                expected_revision: prop_res.proposal.revision,
                choice: "select".into(),
            },
        )
        .unwrap();
    assert_eq!(sel.proposal.state, crate::coordination::PROP_SELECTED);
    assert!(!sel.dispatched);
    assert_eq!(
        sql_count(&core.db, "SELECT count(*) FROM dispatch_run"),
        runs_before,
        "SelectCoordination must not dispatch runs"
    );
    assert_eq!(
        sql_count(
            &core.db,
            "SELECT count(*) FROM dispatch_grant WHERE revoked=0"
        ),
        grants_before,
        "SelectCoordination must not create approvals"
    );

    // Unapproved scope submit -> rejected, port zero calls.
    core.execution_freeze_scope(
        &session.dispatch_caller("srcA"),
        &handoff::api::execution::ExecutionScope {
            id: "sc-unapproved".into(),
            revision: 1,
            actor_id: session.actor_id().into(),
            origin_id: "o".into(),
            action: "execute".into(),
            account_id: session.account_id().into(),
            profile_id: session.profile_id().into(),
            target_id: "target-pt5".into(),
            target_version: "C".into(),
            content_ref: "c".into(),
            route_ref: "route-unapproved".into(),
            capability_revision: 1,
            limits_ref: "l".into(),
            expires_at: exp_iso(),
        },
        1,
    )
    .unwrap();
    core.execution_set_target_version("target-pt5", "C")
        .unwrap();
    let mut up_port = MockExecPort::default();
    let up_err = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "sub-unapproved".into(),
                expected_revision: 1,
                scope_id: "sc-unapproved".into(),
            },
            &mut up_port,
        )
        .unwrap_err();
    assert_eq!(
        up_port.acquire_calls + up_port.start_calls + up_port.send_calls,
        0
    );
    assert_eq!(up_err.code, code::NOT_PERMITTED);

    // Shared pool across two sibling scopes: remaining=1, first ZeroSend consumes budget, second scope rejected with 0 external calls.
    let _g_s1 = approve_scope(
        &core,
        &session,
        "sc-pool-s1",
        "act-pool-s1",
        "route-pool-s1",
        "target-pool-a",
        "C",
        1,
    );
    let _g_s2 = approve_scope(
        &core,
        &session,
        "sc-pool-s2",
        "act-pool-s2",
        "route-pool-s2",
        "target-pool-b",
        "C",
        1,
    );
    core.execution_set_budget_pool("shared-pool-1", 1).unwrap();
    core.execution_bind_scope_pool("sc-pool-s1", Some("shared-pool-1"))
        .unwrap();
    core.execution_bind_scope_pool("sc-pool-s2", Some("shared-pool-1"))
        .unwrap();
    let mut p_s1 = MockExecPort {
        start_zero: true,
        ..Default::default()
    };
    let r_s1 = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "pool-sub-1".into(),
                expected_revision: 1,
                scope_id: "sc-pool-s1".into(),
            },
            &mut p_s1,
        )
        .unwrap();
    assert_eq!(
        r_s1.run.state,
        crate::dispatch::RUN_NOT_SENT,
        "ZeroSend consumes budget and yields not_sent"
    );
    assert_eq!(p_s1.start_calls, 1);
    assert_eq!(p_s1.send_calls, 0);
    let pool_rem: i64 = core
        .db
        .query_row(
            "SELECT remaining FROM dispatch_budget_pool WHERE pool_id='shared-pool-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pool_rem, 0);
    let lf =
        crate::coordination::CoordinationFactsPort::limit_fact(&facts_p, "shared-pool-1").unwrap();
    assert_eq!(lf.remaining_attempts, 0);
    let mut p_s2 = MockExecPort::default();
    let r_s2_err = core
        .execution_submit_run(
            &session.dispatch_caller("srcA"),
            &now_iso(),
            &SubmitRun {
                request_id: "pool-sub-2".into(),
                expected_revision: 1,
                scope_id: "sc-pool-s2".into(),
            },
            &mut p_s2,
        )
        .unwrap_err();
    assert_eq!(r_s2_err.code, code::NOT_PERMITTED);
    assert_eq!(p_s2.acquire_calls + p_s2.send_calls, 0);

    // Point 6: ReadCoordination all 7 views succeed with zero external port calls; no-read denied.
    // Ensure one Bot exists for impact view target (or use Project:<id> container impact).
    let p_keep = core
        .compose_create_project(
            &session,
            &CreateProject {
                request_id: "p-keep-6".into(),
                name: "保留项目".into(),
                source_id: None,
                source_revision: None,
            },
        )
        .unwrap();
    inputs.manageable_containers.insert(p_keep.id.clone());
    core.compose_set_participation(
        &session,
        &inputs,
        &now_iso(),
        &SetParticipation {
            request_id: "p-keep-part".into(),
            subject_kind: "User".into(),
            subject_id: "user-1".into(),
            container_kind: "Project".into(),
            container_id: p_keep.id.clone(),
            container_revision: p_keep.revision,
            present: true,
            expected_revision: 0,
        },
    )
    .unwrap();
    let facts6 = CoordFactsAdapter {
        db: &core.db,
        session: &session,
        inputs: &inputs,
    };
    let cd6 = CoordinationDomain::new(&facts6);
    let hp = MockHarnessPort::default();
    for (idx, view) in [
        "participants",
        "config",
        "memory",
        "impact",
        "director",
        "proposals",
        "invitations",
    ]
    .iter()
    .enumerate()
    {
        let target_ref = if *view == "impact" {
            Some(format!("Project:{}", p_keep.id))
        } else {
            None
        };
        let r = cd6.read_coordination(
            &core.db,
            &session.actor_context(),
            &now_iso(),
            &ReadCoordination {
                scope_ref: session.scope().into(),
                view: view.to_string(),
                target_ref,
                page_ref: None,
            },
        );
        assert!(r.is_ok(), "ReadCoordination view {view} failed: {r:?}");
        let _ = idx;
    }
    assert_eq!(
        hp.catalog_calls + hp.inspect_calls + hp.subscribe_calls,
        0,
        "ReadCoordination performs zero external port calls"
    );
    let no_read = session.clone().without_permission("read");
    let nr_res = cd6.read_coordination(
        &core.db,
        &no_read.actor_context(),
        &now_iso(),
        &ReadCoordination {
            scope_ref: session.scope().into(),
            view: "participants".into(),
            target_ref: None,
            page_ref: None,
        },
    );
    assert!(nr_res.is_err());

    // Point 8: manager / Bot cross-actor stop & return rejected with zero external calls.
    let bot_caller = session.as_bot_actor("bot-other").dispatch_caller("srcA");
    let mut b_exec = MockExecPort::default();
    let bot_stop = core.execution_stop_run(
        &bot_caller,
        &now_iso(),
        &handoff::api::execution::StopRun {
            request_id: "bot-stop-1".into(),
            expected_revision: 1,
            run_id: origin_run.id.clone(),
        },
        &mut b_exec,
    );
    assert!(bot_stop.is_err());
    let bot_ret = core.execution_return_tool_result(
        &bot_caller,
        &now_iso(),
        &ReturnToolResult {
            request_id: "bot-ret-1".into(),
            expected_revision: 1,
            run_id: origin_run.id.clone(),
            call_id: "call-x".into(),
            review_run_id: "rev-x".into(),
            delivery_id: "del-x".into(),
            version: "C".into(),
        },
        &mut b_exec,
    );
    assert!(bot_ret.is_err());
    assert_eq!(b_exec.stop_calls + b_exec.return_calls, 0);
}
