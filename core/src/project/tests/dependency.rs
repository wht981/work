use super::{expect_failure, Rig, ACTOR};
use handoff::api::project::{ReadTask, SetTaskDependency};

#[test]
fn task_dependency_cycle_and_condition_rules() {
    let rig = Rig::new();
    let a = rig.create_task("a", "A", false);
    let b = rig.create_task("b", "B", false);
    let c = rig.create_task("c", "C", false);
    let domain = rig.domain();
    // 解除时带 condition 拒绝；新增缺 condition 拒绝。
    expect_failure(
        domain.set_task_dependency(
            ACTOR,
            &SetTaskDependency {
                request_id: "d0".to_string(),
                task_id: a.id.clone(),
                expected_revision: 1,
                prerequisite_id: b.id.clone(),
                prerequisite_revision: 1,
                scope: "read".to_string(),
                condition: None,
                linked: true,
            },
        ),
        "invalid",
    );
    let linked = domain
        .set_task_dependency(
            ACTOR,
            &SetTaskDependency {
                request_id: "d1".to_string(),
                task_id: a.id.clone(),
                expected_revision: 1,
                prerequisite_id: b.id.clone(),
                prerequisite_revision: 1,
                scope: "publish".to_string(),
                condition: Some("完成".to_string()),
                linked: true,
            },
        )
        .unwrap();
    // 关系修订取本次任务修订。
    assert_eq!(linked.revision, 2);
    domain
        .set_task_dependency(
            ACTOR,
            &SetTaskDependency {
                request_id: "d2".to_string(),
                task_id: b.id.clone(),
                expected_revision: 1,
                prerequisite_id: c.id.clone(),
                prerequisite_revision: 1,
                scope: "write".to_string(),
                condition: Some("完成".to_string()),
                linked: true,
            },
        )
        .unwrap();
    // 整图查环：C→A 成环，自环也拒绝；失败零写入。
    let before = rig.dump();
    expect_failure(
        domain.set_task_dependency(
            ACTOR,
            &SetTaskDependency {
                request_id: "d3".to_string(),
                task_id: c.id.clone(),
                expected_revision: 1,
                prerequisite_id: a.id.clone(),
                prerequisite_revision: 2,
                scope: "read".to_string(),
                condition: Some("完成".to_string()),
                linked: true,
            },
        ),
        "cycle",
    );
    expect_failure(
        domain.set_task_dependency(
            ACTOR,
            &SetTaskDependency {
                request_id: "d4".to_string(),
                task_id: a.id.clone(),
                expected_revision: 2,
                prerequisite_id: a.id.clone(),
                prerequisite_revision: 2,
                scope: "read".to_string(),
                condition: Some("完成".to_string()),
                linked: true,
            },
        ),
        "cycle",
    );
    assert_eq!(rig.dump(), before);
    // 等待派生：A 的 publish 范围等待 B。
    let view = domain
        .read_task(&ReadTask {
            task_id: Some(a.id.clone()),
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    assert_eq!(view[0].waiting.len(), 1);
    assert_eq!(view[0].waiting[0].prerequisite_id, b.id);
    // 解除依赖，任务修订再推进。
    let unlinked = domain
        .set_task_dependency(
            ACTOR,
            &SetTaskDependency {
                request_id: "d5".to_string(),
                task_id: a.id.clone(),
                expected_revision: 2,
                prerequisite_id: b.id.clone(),
                prerequisite_revision: 2,
                scope: "publish".to_string(),
                condition: None,
                linked: false,
            },
        )
        .unwrap();
    assert_eq!(unlinked.revision, 3);
    let view = domain
        .read_task(&ReadTask {
            task_id: Some(a.id.clone()),
            goal_id: None,
            include_archived: false,
        })
        .unwrap();
    assert!(view[0].waiting.is_empty());
    assert!(view[0].dependencies.is_empty());
}
