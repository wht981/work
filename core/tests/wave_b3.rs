//! B3 exercises existing Project, Chat, Materials, Coordination and Harness
//! records through Core. Only directory and client observations are synthetic.
#[path = "wave_b3/fixture.rs"]
mod fixture;
#[path = "project_links/fixture.rs"]
mod links;

use fixture::{allowed, client, Case};
use handoff::api::project::{ChangeProject, ReadTaskLinks, TransferTaskLink};
use links::NOW;
use records::project::Failure;

#[test]
fn wave_b3_normal() {
    let mut case = Case::new("b3-normal");
    case.select(None);
    let core = case.db.open();
    let task_id = case.task.0.clone();
    let task = (task_id.as_str(), case.task.1);
    let (graph, ready) = core
        .compose_task_readiness(&case.who, task.0, "review")
        .unwrap();
    assert!(ready);
    let basis = ("review", graph);
    let client = client(&case.model.route().capabilities_id);
    let allowed = allowed();
    let choice = || core.compose_task_choice(&case.who, NOW, &case.model, &allowed, &client);
    let plain = choice().bind(task, basis, case.input()).unwrap();
    assert_eq!(plain.task(), task);
    assert_eq!(plain.readiness(), basis);
    assert_eq!(plain.chat_link().target_id, case.chat.0);
    assert_eq!(plain.chat_link().revision, 1);
    assert!(plain.bot_link().is_none());
    assert_eq!(plain.target().bot_config_version, None);
    assert_eq!(plain.location(), &case.location);
    assert_eq!(plain.route(), case.model.route());
    assert!(plain.route().material_ids.is_empty());
    assert_eq!((plain.selection(), plain.generation()), (1, 1));
    choice().verify(&plain, task, basis, case.input()).unwrap();

    let bot = case.bot(None);
    case.link("Bot", &bot.id, 0, "assigned");
    case.select(Some(&bot));
    let core = case.db.open();
    let client = fixture::client(&case.model.route().capabilities_id);
    let choice = || core.compose_task_choice(&case.who, NOW, &case.model, &allowed, &client);
    assert!(choice().verify(&plain, task, basis, case.input()).is_err());
    let selected = choice().bind(task, basis, case.input()).unwrap();
    assert_eq!(selected.selection(), 2);
    assert_eq!(selected.bot_link().unwrap().target_id, bot.id);
    assert_eq!(selected.target().bot_config_version, Some(1));
    assert_eq!(selected.location(), plain.location());
    assert_eq!(selected.chat_link(), plain.chat_link());
    assert_eq!(selected.route(), plain.route());
    choice()
        .verify(&selected, task, basis, case.input())
        .unwrap();
    assert!(!case.who.has("execute") && !case.who.has("disclose"));
    case.idle();
}

#[test]
fn wave_b3_reject() {
    let mut case = Case::new("b3-reject");
    let bot = case.bot(None);
    case.link("Bot", &bot.id, 0, "assigned");
    case.select(Some(&bot));
    let core = case.db.open();
    let graph = core
        .compose_task_readiness(&case.who, &case.task.0, "review")
        .unwrap()
        .0;
    let basis = ("review", graph);
    let allowed = allowed();
    let old = {
        let client = client(&case.model.route().capabilities_id);
        core.compose_task_choice(&case.who, NOW, &case.model, &allowed, &client)
            .bind(case.task(), basis, case.input())
            .unwrap()
    };
    let edited = case.bot(Some(&bot));
    case.select(Some(&edited));
    let client = client(&case.model.route().capabilities_id);
    let choice = || core.compose_task_choice(&case.who, NOW, &case.model, &allowed, &client);
    let task = case.task();
    assert!(choice().verify(&old, task, basis, case.input()).is_err());
    let current = choice().bind(task, basis, case.input()).unwrap();
    assert_eq!(old.target().bot_config_version, Some(1));
    assert_eq!(current.target().bot_config_version, Some(2));
    assert_eq!(old.route(), current.route());
    let other = links::project(&core, &case.who, "other");
    let mut changed = case.inspect.clone();
    changed.project_id = Some(other.id);
    assert!(choice()
        .verify(&current, task, basis, ("inspect", &changed, &case.grant))
        .is_err());
    let mut regrant = case.grant.clone();
    regrant.revision += 1;
    assert!(choice()
        .verify(&current, task, basis, ("inspect", &case.inspect, &regrant))
        .is_err());
    for who in [
        case.who.clone().without_permission("external_read"),
        case.who.clone().without_permission("read"),
        case.who.clone().as_bot_actor("owner"),
        case.who.clone().with_purpose("other"),
    ] {
        assert!(core
            .compose_task_choice(&who, NOW, &case.model, &allowed, &client)
            .verify(&current, task, basis, case.input())
            .is_err());
    }
    assert!(choice()
        .bind((task.0, task.1 + 1), basis, case.input())
        .is_err());
    assert!(choice()
        .bind(task, ("review", graph - 1), case.input())
        .is_err());
    assert!(choice()
        .verify(&current, task, ("other", graph), case.input())
        .is_err());
    choice()
        .verify(&current, task, basis, case.input())
        .unwrap();

    case.db
        .open()
        .harness_advance_generation("env", None, &records::chat::iso8601(NOW))
        .unwrap();
    assert!(choice()
        .verify(&current, task, basis, case.input())
        .is_err());
    assert!(choice().bind(task, basis, case.input()).is_err());
    case.idle();
}

#[test]
fn transfer_and_return_preserve_history_without_reviving_the_old_selection() {
    let mut case = Case::new("b3-transfer");
    let bot = case.bot(None);
    case.link("Bot", &bot.id, 0, "assigned");
    case.select(Some(&bot));
    let core = case.db.open();
    let client = client(&case.model.route().capabilities_id);
    let allowed = allowed();
    let choice = || core.compose_task_choice(&case.who, NOW, &case.model, &allowed, &client);
    let task = case.task();
    let graph = core
        .compose_task_readiness(&case.who, task.0, "review")
        .unwrap()
        .0;
    let basis = ("review", graph);
    let original = choice().bind(task, basis, case.input()).unwrap();
    let transfer = TransferTaskLink {
        request_id: "handoff".into(),
        task_id: case.task.0.clone(),
        from_kind: "Bot".into(),
        from_id: bot.id.clone(),
        from_revision: 1,
        to_kind: "User".into(),
        to_id: case.who.user_id().into(),
        to_revision: 0,
    };
    assert_eq!(
        core.compose_transfer_task_link(&case.who, &transfer)
            .unwrap(),
        (2, 1)
    );
    let links = core
        .compose_read_task_links(
            &case.who,
            &ReadTaskLinks {
                task_id: Some(case.task.0.clone()),
                target_kind: Some("Bot".into()),
                target_id: Some(bot.id.clone()),
                mark: None,
                history: true,
            },
        )
        .unwrap();
    assert_eq!(links.links[0].mark, "related");
    assert_eq!(links.history.len(), 2);
    assert_eq!(
        core.with_chat(&case.who, NOW, None, None, |chat| chat
            .selected_target(&case.who.chat_auth(), &case.chat.0)
            .unwrap())
            .as_ref(),
        Some(original.target())
    );
    assert!(matches!(
        choice().bind(task, basis, case.input()),
        Err(Failure::Denied)
    ));
    core.compose_transfer_task_link(
        &case.who,
        &TransferTaskLink {
            request_id: "back".into(),
            task_id: case.task.0.clone(),
            from_kind: "User".into(),
            from_id: case.who.user_id().into(),
            from_revision: 1,
            to_kind: "Bot".into(),
            to_id: bot.id,
            to_revision: 2,
        },
    )
    .unwrap();
    assert!(choice()
        .verify(&original, task, basis, case.input())
        .is_err());
    let fresh = choice().bind(task, basis, case.input()).unwrap();
    assert_eq!(fresh.bot_link().unwrap().revision, 3);
    choice().verify(&fresh, task, basis, case.input()).unwrap();

    let id = case.inspect.project_id.as_ref().unwrap();
    let project = core
        .compose_read_project(&case.who, &links::query(id))
        .unwrap()
        .remove(0)
        .project;
    core.compose_change_project(
        &case.who,
        &ChangeProject {
            request_id: "rename".into(),
            project_id: project.id,
            expected_revision: project.revision,
            intent: "rename".into(),
            name: Some("changed".into()),
        },
    )
    .unwrap();
    assert!(choice().verify(&fresh, task, basis, case.input()).is_err());
    case.idle();
}

#[test]
fn paused_task_and_reselecting_the_same_chat_target_require_fresh_choices() {
    use handoff::api::{chat::SelectChatTarget, project::ChangeTask};
    let mut case = Case::new("b3-pause");
    case.select(None);
    let core = case.db.open();
    let client = client(&case.model.route().capabilities_id);
    let allowed = allowed();
    let choice = || core.compose_task_choice(&case.who, NOW, &case.model, &allowed, &client);
    let task = case.task();
    let status = || {
        core.compose_task_readiness(&case.who, task.0, "review")
            .unwrap()
    };
    let basis = ("review", status().0);
    let old = choice().bind(task, basis, case.input()).unwrap();
    core.with_chat(&case.who, NOW, None, None, |chat| {
        chat.select_chat_target(
            &case.who.chat_auth(),
            &SelectChatTarget {
                request_id: "repeat".into(),
                chat_id: case.chat.0.clone(),
                expected_revision: case.chat.1,
                target_id: Some(old.target().id.clone()),
                location_id: None,
            },
        )
    })
    .unwrap();
    let selected = choice().bind(task, basis, case.input()).unwrap();
    assert_eq!(selected.target(), old.target());
    assert!(selected.selection() > old.selection());
    assert!(choice().verify(&old, task, basis, case.input()).is_err());
    let change = |intent: &str, expected_revision| {
        core.compose_change_task(
            &case.who,
            &ChangeTask {
                request_id: intent.into(),
                task_id: task.0.into(),
                expected_revision,
                intent: intent.into(),
                reason: (intent == "pause").then(|| "hold".into()),
                version: None,
                basis_id: None,
                basis_revision: None,
            },
        )
        .unwrap()
    };
    let paused = change("pause", task.1);
    let (revision, ready) = status();
    assert!(!ready);
    assert!(matches!(
        choice().bind(
            (task.0, paused.revision),
            ("review", revision),
            case.input()
        ),
        Err(Failure::Blocked(_))
    ));
    let resumed = change("resume", paused.revision);
    let (revision, ready) = status();
    assert!(ready);
    assert!(choice()
        .verify(&selected, task, basis, case.input())
        .is_err());
    let current = choice()
        .bind(
            (task.0, resumed.revision),
            ("review", revision),
            case.input(),
        )
        .unwrap();
    assert_eq!(current.task().1, resumed.revision);
    case.idle();
}

#[test]
fn session_recovery_does_not_restore_a_selection_or_pass_materials() {
    use handoff::api::harness::PreviewSessionRoute;
    use records::harness::{AvailabilitySignal, MODE_NEW, MODE_RESUME};
    let mut case = Case::new("b3-session");
    let mut core = case.db.open();
    let route = case.model.route().clone();
    let client = client(&route.capabilities_id);
    let allowed = allowed();
    let now = records::chat::iso8601(NOW);
    let request = PreviewSessionRoute {
        chat_id: route.chat_id.clone(),
        harness_id: route.harness_id.clone(),
        selection: route.selection,
        scope_id: route.scope_id.clone(),
        mode: MODE_NEW.into(),
        model_id: route.model_id.clone(),
        session_id: None,
        source_session_id: None,
        cutoff_id: None,
        material_ids: vec!["old-excerpt@1".into()],
    };
    case.model = core
        .harness_preview_model(&now, &request, &allowed, &client)
        .unwrap();
    case.select(None);
    let graph = core
        .compose_task_readiness(&case.who, &case.task.0, "review")
        .unwrap()
        .0;
    let basis = ("review", graph);
    assert!(matches!(
        core.compose_task_choice(&case.who, NOW, &case.model, &allowed, &client)
            .bind(case.task(), basis, case.input()),
        Err(Failure::Denied)
    ));
    case.idle();

    let intent = core
        .harness_register_intent(
            &route.chat_id,
            "env",
            MODE_NEW,
            None,
            None,
            &route.scope_id,
            Some("run"),
        )
        .unwrap();
    let session = core
        .harness_bind_session(&intent, "synthetic-session", "run", true)
        .unwrap();
    let resume = PreviewSessionRoute {
        mode: MODE_RESUME.into(),
        session_id: Some(session.id.clone()),
        material_ids: vec![],
        ..request
    };
    case.model = core
        .harness_preview_model(&now, &resume, &allowed, &client)
        .unwrap();
    case.select(None);
    let choice = || core.compose_task_choice(&case.who, NOW, &case.model, &allowed, &client);
    let selected = choice().bind(case.task(), basis, case.input()).unwrap();
    assert_eq!(selected.route().session_id, resume.session_id);
    assert!(selected.route().material_ids.is_empty());
    for (signal, proof) in [
        (AvailabilitySignal::Lost, false),
        (AvailabilitySignal::Recovered, true),
    ] {
        case.db
            .open()
            .harness_note_availability(&session.id, signal, proof)
            .unwrap();
        assert!(choice()
            .verify(&selected, case.task(), basis, case.input())
            .is_err());
    }
    case.db.check_effects(3);
    assert_eq!(case.ports.inspections.get(), 1);
}
