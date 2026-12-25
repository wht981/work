use super::super::{
    NoDeliveryEvidence, ProjectDomain, PHASE_ACTIVE, PHASE_CANCELLED, PHASE_COMPLETED,
    PHASE_PENDING, PHASE_REVIEW,
};
use super::{expect_failure, MockDelivery, PortFail, Rig, ACTOR};
use handoff::api::project::{ChangeTask, ReadTask};

#[test]
fn start_requires_basis_and_clears_round() {
    let rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    // 缺依据拒绝启动，任务不变。
    let before = rig.dump();
    expect_failure(rig.change("s0", &task, "start"), "basis");
    assert_eq!(rig.dump(), before);
    let started = rig.start("s1", &task).unwrap();
    assert_eq!(started.phase, PHASE_ACTIVE);
    assert!(started.delivery_id.is_none());
    // 重复启动拒绝。
    expect_failure(rig.start("s2", &started), "invalid");
}

#[test]
fn pause_blocks_submit_and_resume() {
    let mut rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    rig.delivery = rig
        .delivery
        .with_delivery("d1", 1, "C", &[task.id.as_str()], "标准");
    let started = rig.start("s1", &task).unwrap();
    let mut pause_req = ChangeTask {
        request_id: "p1".to_string(),
        task_id: task.id.clone(),
        expected_revision: started.revision,
        intent: "pause".to_string(),
        reason: Some("等待".to_string()),
        basis_id: None,
        version: None,
        basis_revision: None,
    };
    let paused = rig.domain().change_task(ACTOR, &pause_req).unwrap();
    assert!(paused.paused);
    assert_eq!(paused.phase, PHASE_ACTIVE);
    // 暂停期间提交拒绝，阶段保留。
    expect_failure(rig.submit("p2", &paused, "d1", "C"), "paused");
    pause_req.request_id = "p3".to_string();
    pause_req.expected_revision = paused.revision;
    pause_req.intent = "resume".to_string();
    pause_req.reason = None;
    let resumed = rig.domain().change_task(ACTOR, &pause_req).unwrap();
    assert!(!resumed.paused);
    let submitted = rig.submit("p4", &resumed, "d1", "C").unwrap();
    assert_eq!(submitted.phase, PHASE_REVIEW);
}

#[test]
fn submit_verifies_delivery_via_port() {
    let mut rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    let started = rig.start("s1", &task).unwrap();
    // 未知交付拒绝。
    expect_failure(rig.submit("b1", &started, "ghost", "C"), "basis");
    rig.delivery = rig
        .delivery
        .with_delivery("d1", 1, "C", &[task.id.as_str()], "标准");
    // 版本错配拒绝（同版本不同对象/标准错配由端口事实核对）。
    expect_failure(rig.submit("b2", &started, "d1", "B"), "basis");
    // 旧交付修订拒绝。
    let mut stale_req = ChangeTask {
        request_id: "b3".to_string(),
        task_id: task.id.clone(),
        expected_revision: started.revision,
        intent: "submit".to_string(),
        reason: None,
        basis_id: Some("d1".to_string()),
        version: Some("C".to_string()),
        basis_revision: Some(9),
    };
    expect_failure(rig.domain().change_task(ACTOR, &stale_req), "basis");
    // 跨目标错配：交付不含该任务。
    rig.delivery = MockDelivery::default().with_delivery("d2", 1, "C", &["other-task"], "标准");
    stale_req.request_id = "b4".to_string();
    stale_req.basis_id = Some("d2".to_string());
    stale_req.basis_revision = Some(1);
    expect_failure(rig.domain().change_task(ACTOR, &stale_req), "basis");
    let still_active = rig
        .domain()
        .read_task(&ReadTask {
            task_id: Some(task.id.clone()),
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    assert_eq!(still_active[0].task.phase, PHASE_ACTIVE);
}

#[test]
fn submit_and_complete_review_required() {
    let mut rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    rig.delivery = rig
        .delivery
        .with_delivery("d1", 1, "C", &[task.id.as_str()], "标准")
        .accept("d1", &task.id, "C");
    let started = rig.start("s1", &task).unwrap();
    let submitted = rig.submit("s2", &started, "d1", "C").unwrap();
    assert_eq!(submitted.phase, PHASE_REVIEW);
    assert_eq!(submitted.delivery_id.as_deref(), Some("d1"));
    assert_eq!(submitted.version.as_deref(), Some("C"));
    let completed = rig.change("s3", &submitted, "complete").unwrap();
    assert_eq!(completed.phase, PHASE_COMPLETED);
    // 终态重复操作拒绝。
    expect_failure(rig.change("s4", &completed, "complete"), "invalid");
}

#[test]
fn complete_rejected_without_valid_decision() {
    let mut rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    rig.delivery = rig
        .delivery
        .with_delivery("d1", 1, "C", &[task.id.as_str()], "标准");
    let started = rig.start("s1", &task).unwrap();
    let submitted = rig.submit("s2", &started, "d1", "C").unwrap();
    // 无有效决定：拒绝，绝不标记完成。
    expect_failure(rig.change("c1", &submitted, "complete"), "basis");
    let view = rig
        .domain()
        .read_task(&ReadTask {
            task_id: Some(task.id.clone()),
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    assert_eq!(view[0].task.phase, PHASE_REVIEW);
}

#[test]
fn complete_rejected_when_port_unsupported_or_unavailable() {
    for fail in [PortFail::Unsupported, PortFail::Unavailable] {
        let mut rig = Rig::new();
        let task = rig.create_task("t1", "任务", true);
        let started = rig.start("s1", &task).unwrap();
        rig.delivery =
            MockDelivery::default().with_delivery("d1", 1, "C", &[task.id.as_str()], "标准");
        let submitted = rig.submit("s2", &started, "d1", "C").unwrap();
        rig.delivery.fail = Some(fail);
        let candidate = match rig.domain().change_task(
            ACTOR,
            &ChangeTask {
                request_id: "c1".to_string(),
                task_id: task.id.clone(),
                expected_revision: submitted.revision,
                intent: "complete".to_string(),
                reason: None,
                basis_id: None,
                version: None,
                basis_revision: None,
            },
        ) {
            Err(failure) => failure.candidate().to_string(),
            Ok(_) => panic!("端口异常时不得完成"),
        };
        assert!(candidate == "unsupported" || candidate == "unavailable");
        let view = rig
            .domain()
            .read_task(&ReadTask {
                task_id: Some(task.id.clone()),
                goal_id: None,
                include_archived: false,
            })
            .unwrap();
        assert_eq!(view[0].task.phase, PHASE_REVIEW);
    }
}

#[test]
fn delivery_port_unwired_refuses_submit() {
    let rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    let started = rig.start("s1", &task).unwrap();
    let no_delivery = NoDeliveryEvidence;
    let domain = ProjectDomain::new(&rig.db, &rig.access, &rig.catalog, &no_delivery);
    let result = domain.change_task(
        ACTOR,
        &ChangeTask {
            request_id: "s9".to_string(),
            task_id: task.id.clone(),
            expected_revision: started.revision,
            intent: "submit".to_string(),
            reason: None,
            basis_id: Some("d1".to_string()),
            version: Some("C".to_string()),
            basis_revision: Some(1),
        },
    );
    // 缺提供方时禁用相应写入，保持待验收降级而不是完成。
    expect_failure(result, "unsupported");
    let view = rig
        .domain()
        .read_task(&ReadTask {
            task_id: Some(task.id.clone()),
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    assert_eq!(view[0].task.phase, PHASE_ACTIVE);
}

#[test]
fn complete_review_not_required_from_active() {
    let mut rig = Rig::new();
    let task = rig.create_task("t1", "任务", false);
    let started = rig.start("s1", &task).unwrap();
    // 缺核实依据拒绝。
    expect_failure(rig.change("c0", &started, "complete"), "basis");
    rig.delivery = rig
        .delivery
        .with_delivery("d1", 1, "C", &[task.id.as_str()], "标准");
    let completed = rig
        .domain()
        .change_task(
            ACTOR,
            &ChangeTask {
                request_id: "c1".to_string(),
                task_id: task.id.clone(),
                expected_revision: started.revision,
                intent: "complete".to_string(),
                reason: None,
                basis_id: Some("d1".to_string()),
                version: Some("C".to_string()),
                basis_revision: Some(1),
            },
        )
        .unwrap();
    assert_eq!(completed.phase, PHASE_COMPLETED);
}

#[test]
fn return_then_complete_blocked_until_retake() {
    let mut rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    rig.delivery = rig
        .delivery
        .with_delivery("d1", 1, "C", &[task.id.as_str()], "标准")
        .accept("d1", &task.id, "C");
    rig.delivery.returned.insert("dec-1".to_string());
    let started = rig.start("s1", &task).unwrap();
    let submitted = rig.submit("s2", &started, "d1", "C").unwrap();
    // 无效退回决定拒绝。
    let mut return_req = ChangeTask {
        request_id: "r0".to_string(),
        task_id: task.id.clone(),
        expected_revision: submitted.revision,
        intent: "return".to_string(),
        reason: Some("不符合标准".to_string()),
        basis_id: Some("dec-x".to_string()),
        version: None,
        basis_revision: None,
    };
    expect_failure(rig.domain().change_task(ACTOR, &return_req), "basis");
    return_req.request_id = "r1".to_string();
    return_req.basis_id = Some("dec-1".to_string());
    let returned = rig.domain().change_task(ACTOR, &return_req).unwrap();
    assert_eq!(returned.phase, PHASE_REVIEW);
    assert_eq!(returned.decision_id.as_deref(), Some("dec-1"));
    // 退回后即使原决定已验收也不能完成。
    expect_failure(rig.change("r2", &returned, "complete"), "basis");
    // 同号换参报 reused；同号同参重放返回首次结果。
    let mut changed_req = return_req.clone();
    changed_req.reason = Some("换参".to_string());
    expect_failure(rig.domain().change_task(ACTOR, &changed_req), "reused");
    let replayed = rig.domain().change_task(ACTOR, &return_req).unwrap();
    assert_eq!(replayed, returned);
    // 重复退回拒绝（waiting：本轮已退回）。
    let mut second_return = return_req.clone();
    second_return.request_id = "r3".to_string();
    second_return.expected_revision = returned.revision;
    expect_failure(rig.domain().change_task(ACTOR, &second_return), "basis");
    // 显式接手后重新提交再验收。
    let retaken = rig.start("r4", &returned).unwrap();
    assert_eq!(retaken.phase, PHASE_ACTIVE);
    assert!(retaken.delivery_id.is_none());
    let resubmitted = rig.submit("r5", &retaken, "d1", "C").unwrap();
    let completed = rig.change("r6", &resubmitted, "complete").unwrap();
    assert_eq!(completed.phase, PHASE_COMPLETED);
}

#[test]
fn cancelled_after_return_requires_reopen() {
    let mut rig = Rig::new();
    let task = rig.create_task("t1", "任务", true);
    rig.delivery = rig
        .delivery
        .with_delivery("d1", 1, "C", &[task.id.as_str()], "标准");
    rig.delivery.returned.insert("dec-1".to_string());
    // 先归档，验证重开保留归档位。
    let archived = rig.change("a0", &task, "archive").unwrap();
    let started = rig.start("s1", &archived).unwrap();
    let submitted = rig.submit("s2", &started, "d1", "C").unwrap();
    let returned = rig
        .domain()
        .change_task(
            ACTOR,
            &ChangeTask {
                request_id: "r1".to_string(),
                task_id: task.id.clone(),
                expected_revision: submitted.revision,
                intent: "return".to_string(),
                reason: Some("不符合标准".to_string()),
                basis_id: Some("dec-1".to_string()),
                version: None,
                basis_revision: None,
            },
        )
        .unwrap();
    let cancelled = rig
        .domain()
        .change_task(
            ACTOR,
            &ChangeTask {
                request_id: "x1".to_string(),
                task_id: task.id.clone(),
                expected_revision: returned.revision,
                intent: "cancel".to_string(),
                reason: Some("不再需要".to_string()),
                basis_id: None,
                version: None,
                basis_revision: None,
            },
        )
        .unwrap();
    assert_eq!(cancelled.phase, PHASE_CANCELLED);
    // 退回后取消不能直接启动：拒绝且状态逐字节不变。
    let before = rig.dump();
    expect_failure(rig.start("x2", &cancelled), "invalid");
    assert_eq!(rig.dump(), before);
    // 重复取消拒绝。
    expect_failure(rig.change("x3", &cancelled, "cancel"), "invalid");
    // 显式重开：清旧依据与退回标记，保留归档。
    let reopened = rig.change("x4", &cancelled, "reopen").unwrap();
    assert_eq!(reopened.phase, PHASE_PENDING);
    assert!(reopened.archived);
    assert!(reopened.version.is_none());
    assert!(reopened.delivery_id.is_none());
    assert!(reopened.decision_id.is_none());
    assert!(reopened.reason.is_none());
    // 缺新依据拒绝启动；凭新依据正常接手。
    expect_failure(rig.change("x5", &reopened, "start"), "basis");
    let restarted = rig.start("x6", &reopened).unwrap();
    assert_eq!(restarted.phase, PHASE_ACTIVE);
}

#[test]
fn reopen_from_completed_and_archive_any_phase() {
    let rig = Rig::new();
    let task = rig.create_task("t1", "任务", false);
    // pending 不能重开。
    expect_failure(rig.change("e1", &task, "reopen"), "invalid");
    // 归档不改变阶段。
    let archived = rig.change("e2", &task, "archive").unwrap();
    assert!(archived.archived);
    assert_eq!(archived.phase, PHASE_PENDING);
    let restored = rig.change("e3", &archived, "restore").unwrap();
    assert!(!restored.archived);
    // includeArchived 过滤。
    let archived_again = rig.change("e4", &restored, "archive").unwrap();
    let listed = rig
        .domain()
        .read_task(&ReadTask {
            task_id: None,
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    assert!(listed.is_empty());
    let with_archived = rig
        .domain()
        .read_task(&ReadTask {
            task_id: Some(archived_again.id.clone()),
            goal_id: None,
            include_archived: true,
        })
        .unwrap();
    assert_eq!(with_archived.len(), 1);
}
