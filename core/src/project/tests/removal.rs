use super::super::PHASE_CANCELLED;
use super::{expect_failure, Rig, ACTOR};
use handoff::api::project::{
    ChangeTask, ConfirmRemoval, CreateTask, PreviewRemoval, ReadProject, ReadTask, ReadTaskLinks,
    SetProjectLink,
};

#[test]
fn project_removal_preview_confirm_and_blocked() {
    let mut rig = Rig::new();
    rig.catalog = rig.catalog.with("Chat", "design", 4, "active");
    let project = rig.create_project("c1", "p");
    let task = rig.create_task("t1", "未结", true);
    let domain = rig.domain();
    domain
        .set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l1".to_string(),
                project_id: project.id.clone(),
                expected_revision: 1,
                target_kind: "Chat".to_string(),
                target_id: "design".to_string(),
                target_revision: 4,
                linked: true,
            },
        )
        .unwrap();
    domain
        .set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l2".to_string(),
                project_id: project.id.clone(),
                expected_revision: 2,
                target_kind: "Task".to_string(),
                target_id: task.id.clone(),
                target_revision: 1,
                linked: true,
            },
        )
        .unwrap();
    // 未结任务阻塞确认。
    let preview = domain
        .preview_removal(&PreviewRemoval {
            object_kind: "Project".to_string(),
            object_id: project.id.clone(),
        })
        .unwrap();
    assert_eq!(preview.revision, 3);
    assert_eq!(preview.open_items, vec![format!("task:{}", task.id)]);
    assert_eq!(preview.references.len(), 2);
    expect_failure(
        domain.confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm1".to_string(),
                object_kind: "Project".to_string(),
                object_id: project.id.clone(),
                expected_revision: 3,
                preview_id: preview.preview_id.clone(),
            },
        ),
        "blocked",
    );
    // 预览与确认对象不一致。
    expect_failure(
        domain.confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm2".to_string(),
                object_kind: "Project".to_string(),
                object_id: "other".to_string(),
                expected_revision: 3,
                preview_id: preview.preview_id.clone(),
            },
        ),
        "invalid",
    );
    // 影响变化后旧预览失效。
    let cancelled = rig
        .domain()
        .change_task(
            ACTOR,
            &ChangeTask {
                request_id: "x1".to_string(),
                task_id: task.id.clone(),
                expected_revision: 1,
                intent: "cancel".to_string(),
                reason: Some("不再需要".to_string()),
                basis_id: None,
                version: None,
                basis_revision: None,
            },
        )
        .unwrap();
    assert_eq!(cancelled.phase, PHASE_CANCELLED);
    expect_failure(
        domain.confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm3".to_string(),
                object_kind: "Project".to_string(),
                object_id: project.id.clone(),
                expected_revision: 3,
                preview_id: preview.preview_id.clone(),
            },
        ),
        "conflict",
    );
    // 重新预览后确认成功：只结束组织关联。
    let fresh = domain
        .preview_removal(&PreviewRemoval {
            object_kind: "Project".to_string(),
            object_id: project.id.clone(),
        })
        .unwrap();
    assert!(fresh.open_items.is_empty());
    let result = domain
        .confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm4".to_string(),
                object_kind: "Project".to_string(),
                object_id: project.id.clone(),
                expected_revision: 3,
                preview_id: fresh.preview_id.clone(),
            },
        )
        .unwrap();
    assert_eq!(result.last_revision, 4);
    assert_eq!(result.invalidated.len(), 2);
    // 任务与对话保留；项目不再可读。
    expect_failure(
        domain.read_project(&ReadProject {
            project_id: Some(project.id.clone()),
            name: None,
            include_archived: true,
        }),
        "denied",
    );
    let task_view = rig
        .domain()
        .read_task(&ReadTask {
            task_id: Some(task.id.clone()),
            goal_id: None,
            include_archived: true,
        })
        .unwrap();
    assert_eq!(task_view[0].task.phase, PHASE_CANCELLED);
    // 新写入拒绝，旧对象不复活。
    expect_failure(
        domain.set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l9".to_string(),
                project_id: project.id.clone(),
                expected_revision: 4,
                target_kind: "Chat".to_string(),
                target_id: "design".to_string(),
                target_revision: 4,
                linked: true,
            },
        ),
        "denied",
    );
}

#[test]
fn removal_preview_expired_and_unknown() {
    let rig = Rig::new();
    let project = rig.create_project("c1", "p");
    let mut domain = rig.domain();
    domain.set_preview_ttl(-1);
    let preview = domain
        .preview_removal(&PreviewRemoval {
            object_kind: "Project".to_string(),
            object_id: project.id.clone(),
        })
        .unwrap();
    expect_failure(
        domain.confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm1".to_string(),
                object_kind: "Project".to_string(),
                object_id: project.id.clone(),
                expected_revision: 1,
                preview_id: preview.preview_id.clone(),
            },
        ),
        "conflict",
    );
    expect_failure(
        domain.confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm2".to_string(),
                object_kind: "Project".to_string(),
                object_id: project.id.clone(),
                expected_revision: 1,
                preview_id: "prev-999".to_string(),
            },
        ),
        "invalid",
    );
    expect_failure(
        domain.preview_removal(&PreviewRemoval {
            object_kind: "Chat".to_string(),
            object_id: "design".to_string(),
        }),
        "invalid",
    );
}

#[test]
fn task_removal_requires_children_handled_and_invalidates_links() {
    let mut rig = Rig::new();
    rig.catalog = rig.catalog.with("Chat", "design", 4, "active");
    let project = rig.create_project("c1", "p");
    let parent = rig.create_task("t1", "父", true);
    let child = rig
        .domain()
        .create_task(
            ACTOR,
            &CreateTask {
                request_id: "t2".to_string(),
                title: "子".to_string(),
                criteria: "标准".to_string(),
                review_required: true,
                goal_ids: vec![],
                parent_id: Some(parent.id.clone()),
                parent_revision: Some(1),
            },
        )
        .unwrap();
    rig.set_link(
        "l1",
        &parent.id,
        "Chat",
        "design",
        0,
        true,
        Some("assigned"),
    )
    .unwrap();
    let domain = rig.domain();
    domain
        .set_project_link(
            ACTOR,
            &SetProjectLink {
                request_id: "l2".to_string(),
                project_id: project.id.clone(),
                expected_revision: 1,
                target_kind: "Task".to_string(),
                target_id: parent.id.clone(),
                target_revision: 2,
                linked: true,
            },
        )
        .unwrap();
    // 未处置子任务阻塞删除。
    let preview = domain
        .preview_removal(&PreviewRemoval {
            object_kind: "Task".to_string(),
            object_id: parent.id.clone(),
        })
        .unwrap();
    assert_eq!(preview.open_items, vec![format!("child:{}", child.id)]);
    expect_failure(
        domain.confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm1".to_string(),
                object_kind: "Task".to_string(),
                object_id: parent.id.clone(),
                expected_revision: 2,
                preview_id: preview.preview_id.clone(),
            },
        ),
        "blocked",
    );
    // 处置子任务（先删除子项）后重新预览并确认。
    let child_preview = domain
        .preview_removal(&PreviewRemoval {
            object_kind: "Task".to_string(),
            object_id: child.id.clone(),
        })
        .unwrap();
    domain
        .confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm2".to_string(),
                object_kind: "Task".to_string(),
                object_id: child.id.clone(),
                expected_revision: 1,
                preview_id: child_preview.preview_id.clone(),
            },
        )
        .unwrap();
    let fresh = domain
        .preview_removal(&PreviewRemoval {
            object_kind: "Task".to_string(),
            object_id: parent.id.clone(),
        })
        .unwrap();
    let result = domain
        .confirm_removal(
            ACTOR,
            &ConfirmRemoval {
                request_id: "rm3".to_string(),
                object_kind: "Task".to_string(),
                object_id: parent.id.clone(),
                expected_revision: 2,
                preview_id: fresh.preview_id.clone(),
            },
        )
        .unwrap();
    assert_eq!(result.last_revision, 3);
    assert!(result.invalidated.contains(&"Chat:design".to_string()));
    // 关系失效：TaskLinkChanged linked=false，项目侧也给解除事件。
    let events = domain.events().unwrap();
    let unlink_events: Vec<_> = events
        .iter()
        .filter(|e| e.kind == "TaskLinkChanged" && e.payload["linked"] == false)
        .collect();
    assert_eq!(unlink_events.len(), 1);
    assert_eq!(unlink_events[0].payload["targetId"], "design");
    assert!(events
        .iter()
        .any(|e| e.kind == "ProjectChanged" && e.payload["intent"] == "unlink"));
    assert!(events
        .iter()
        .any(|e| e.kind == "TaskChanged" && e.payload["intent"] == "remove"));
    // 旧请求不能复活对象：已删除任务的关联查询与读取一律拒绝。
    expect_failure(
        domain.read_task_links(&ReadTaskLinks {
            task_id: Some(parent.id.clone()),
            target_kind: Some("Chat".to_string()),
            target_id: Some("design".to_string()),
            mark: None,
            history: false,
        }),
        "denied",
    );
    expect_failure(
        domain.read_task(&ReadTask {
            task_id: Some(parent.id.clone()),
            goal_id: None,
            include_archived: true,
        }),
        "denied",
    );
}
