use super::fixture::*;
use handoff::api::project::*;
use records::project::Failure;

fn change(p: &Project, intent: &str) -> ChangeProject {
    ChangeProject {
        request_id: format!("{}-{intent}-{}", p.id, p.revision),
        project_id: p.id.clone(),
        expected_revision: p.revision,
        intent: intent.into(),
        name: (intent == "rename").then(|| "新名".into()),
    }
}

#[test]
fn p8_c01_normal() {
    let f = Case::new();
    let mut a = f.create("first");
    let b = f.create("second");
    assert_ne!(a.id, b.id);
    let result = f.core.compose_read_project(
        &f.user,
        &ReadProject {
            project_id: None,
            name: Some(a.name.clone()),
            include_archived: false,
        },
    );
    let Err(Failure::Ambiguous(candidates)) = result else {
        panic!("name must require a choice")
    };
    assert_eq!(candidates.len(), 2);
    assert!(candidates.contains(&a) && candidates.contains(&b));
    let (chat, msg) = f.history();
    f.link(&mut a, "link", "Chat", &chat.id, chat.revision, true);
    for intent in ["rename", "archive", "restore"] {
        let next = f
            .core
            .compose_change_project(&f.user, &change(&a, intent))
            .unwrap();
        assert_eq!(next.id, a.id);
        assert_eq!(next.revision, a.revision + 1);
        assert_eq!(next.archived, intent == "archive");
        assert_eq!(next.name, "新名");
        f.event("ProjectChanged", &a.id, next.revision);
        f.assert_history(&chat, &msg);
        a = next;
    }
    let f = f.reopen();
    let v = f.view(&a);
    assert_eq!(v.project, a);
    assert_eq!(v.links.len(), 1);
    assert_eq!(v.links[0].target_id, chat.id);
    assert_eq!(f.view(&b).project, b);
    assert!(f.view(&b).links.is_empty());
    assert_eq!(f.picks.get(), 0);
}

#[test]
fn p8_c01_reject() {
    let f = Case::new();
    let a = f.create("first");
    let b = f.create("second");
    let newer = f
        .core
        .compose_change_project(&f.user, &change(&a, "rename"))
        .unwrap();
    assert!(matches!(
        f.core
            .compose_change_project(&f.user, &change(&a, "archive")),
        Err(Failure::Conflict(_))
    ));
    let f = f.reopen();
    assert_eq!(f.view(&a).project, newer);
    assert_eq!(f.view(&b).project, b);
    assert_eq!(f.count("SELECT count(*) FROM project_events"), 3);
    f.event("ProjectChanged", &a.id, newer.revision);
    assert_eq!(f.picks.get(), 0);
}

#[test]
fn p8_c02_normal() {
    let f = Case::new();
    let mut a = f.create("first");
    let mut b = f.create("second");
    let (chat, msg) = f.history();
    let t = f
        .core
        .compose_create_task(
            &f.user,
            &CreateTask {
                request_id: "task".into(),
                title: "检查".into(),
                criteria: "核对".into(),
                review_required: false,
                goal_ids: vec![],
                parent_id: None,
                parent_revision: None,
            },
        )
        .unwrap();
    let r = f.register("v1").unwrap();
    f.link(&mut a, "a-chat", "Chat", &chat.id, chat.revision, true);
    f.link(&mut b, "b-chat", "Chat", &chat.id, chat.revision, true);
    f.link(&mut a, "a-task", "Task", &t.id, t.revision, true);
    f.link(
        &mut a,
        "a-src",
        "Source",
        &r.source.id,
        r.source.revision,
        true,
    );
    f.link(&mut a, "unlink", "Chat", &chat.id, chat.revision, false);
    let f = f.reopen();
    let links = f.view(&a).links;
    assert_eq!(links.len(), 2);
    assert!(links
        .iter()
        .any(|l| l.target_kind == "Source" && l.target_id == r.source.id));
    assert!(links
        .iter()
        .any(|l| l.target_kind == "Task" && l.target_id == t.id));
    let other = f.view(&b).links;
    assert_eq!(other.len(), 1);
    assert_eq!(other[0].target_id, chat.id);
    f.assert_history(&chat, &msg);
    assert_eq!(f.picks.get(), 1);
}

#[test]
fn p8_c02_reject() {
    let f = Case::new();
    let a = f.create("first");
    let b = f.create("second");
    let r = f.register("v1").unwrap();
    let req = SetProjectLink {
        request_id: "foreign".into(),
        project_id: a.id.clone(),
        expected_revision: a.revision,
        target_kind: "Source".into(),
        target_id: r.source.id.clone(),
        target_revision: r.source.revision,
        linked: true,
    };
    let other = f
        .core
        .compose_set_project_link(&principal("elsewhere"), &req);
    let revoked = f.revoke(&r);
    let stale = f.core.compose_set_project_link(
        &f.user,
        &SetProjectLink {
            request_id: "revoked".into(),
            project_id: b.id.clone(),
            target_revision: revoked.source.revision,
            ..req
        },
    );
    assert!(matches!(
        stale,
        Err(Failure::Unavailable(_) | Failure::Denied | Failure::Revoked)
    ));
    let f = f.reopen();
    assert!(f.view(&b).links.is_empty());
    assert!(
        matches!(other, Err(Failure::Denied | Failure::Unavailable(_))),
        "foreign account linked Source, rows={}",
        f.view(&a).links.len()
    );
    assert!(f.view(&a).links.is_empty());
    assert_eq!(f.count("SELECT count(*) FROM project_events"), 2);
    assert_eq!(f.picks.get(), 1);
}
