//! Delete confirmations must also account for attempts that finished
//! before the first confirmation. All writes below use disposable databases.
use super::*;
use records::{compose::SessionPrincipal, Core};

fn settle(core: &Core, wire: &Wire) {
    let run = core
        .execution_observe_receipt(NOW, &wire.receipt(0, "succeeded"))
        .unwrap()
        .run
        .unwrap();
    assert_eq!(run.state, "succeeded");
    assert_eq!(wire.counts(), [1; 4]);
    assert!(wire.answers.is_empty() && wire.stops.is_empty());
}

fn completed_chat(core: &mut Core, session: &SessionPrincipal) {
    let mut wire = Wire::default();
    let turn = fixture::ready(core, session, &mut wire);
    fixture::send(core, session, &mut wire, &turn.req).unwrap();
    assert!(fixture::run(core, session, &turn).bot_id.is_none());
    settle(core, &wire);
}

#[test]
fn finished_before_first_confirmation_invalidates_preview() {
    check_history(History::NewlyFinished);
}

#[test]
fn equal_counts_do_not_substitute_for_attempt_identity() {
    check_history(History::ReplacedFinished);
}

#[test]
fn equal_inflight_counts_still_require_the_original_attempt() {
    check_history(History::ReplacedInFlight);
}

#[derive(PartialEq)]
enum History {
    NewlyFinished,
    ReplacedFinished,
    ReplacedInFlight,
}

fn check_history(history: History) {
    let live = Scratch::new();
    let mut core = live.open();
    let db = Connection::open(&live.0).unwrap();
    let session = user("history");
    let actor = session.actor_context();
    let inputs = inputs();
    let facts = CoordFactsAdapter::for_core(&core, &session, &inputs);
    let bot = CoordinationDomain::new(&facts)
        .save_bot(&db, &actor, NOW, &save())
        .unwrap()
        .bot;
    let snapshot = Scratch::new();
    db.execute("VACUUM INTO ?1", [snapshot.0.to_str().unwrap()])
        .unwrap();
    let earlier = snapshot.open();
    let old_reader = CoordFactsAdapter::for_core(&earlier, &session, &inputs);
    // In the replacement scenario, build two independent histories with
    // one attempt for this Bot each. Shift the actual Run ID with
    // a normal chat, without updating or deleting any dispatch ledger row.
    let previous = if history != History::NewlyFinished {
        let mut other = Wire::default();
        let run = attempt::submit(&earlier, &session, &bot, &mut other);
        if history == History::ReplacedFinished {
            settle(&earlier, &other);
        }
        completed_chat(&mut core, &session);
        Some(run.id)
    } else {
        None
    };
    let facts = CoordFactsAdapter::for_core(&core, &session, &inputs);
    let domain = CoordinationDomain::new(&facts);
    let mut wire = Wire::default();
    let run = attempt::submit(&core, &session, &bot, &mut wire);
    assert_eq!(run.state, "unknown");
    assert_ne!(previous.as_ref(), Some(&run.id));
    let change = |req: &ChangeBotState| core.compose_change_bot_state(&session, &inputs, NOW, req);
    let paused = change(&state(&bot, "pause", BOT_DISABLED, None))
        .unwrap()
        .bot;
    let old = CoordinationDomain::new(&old_reader)
        .preview_bot_impact(&db, &actor, NOW, &bot.id)
        .unwrap();
    let stale = state(&paused, "old", BOT_DELETED, Some(old.impact_ref));
    let events = domain.events(&db).unwrap();
    if history == History::ReplacedInFlight {
        assert!(!old.can_delete);
        assert_eq!(old.inflight_runs, [previous.unwrap()]);
        assert_eq!(change(&stale).unwrap_err().code, code::REVISION_MISMATCH);
        assert_eq!(domain.events(&db).unwrap(), events);
        let current = domain
            .preview_bot_impact(&db, &actor, NOW, &bot.id)
            .unwrap();
        assert!(!current.can_delete);
        assert_eq!(current.inflight_runs, [run.id.clone()]);
        assert_eq!(attempt::read(&core, &session, &run.id), run);
        assert_eq!(wire.counts(), [1; 4]);
        return;
    }
    assert!(old.can_delete && old.inflight_runs.is_empty());
    settle(&core, &wire);
    let finished = attempt::read(&core, &session, &run.id);
    assert_eq!(finished.bot_id.as_ref(), Some(&bot.id));
    assert_eq!(finished.state, "succeeded");
    assert_eq!(change(&stale).unwrap_err().code, code::REVISION_MISMATCH);
    assert_eq!(domain.events(&db).unwrap(), events);
    let Some(ImpactView::Bot(fresh)) = core
        .compose_read_coordination(&session, &inputs, NOW, &view("impact", &bot.id))
        .unwrap()
        .impact
    else {
        panic!("missing impact")
    };
    assert!(fresh.can_delete && fresh.inflight_runs.is_empty());
    let confirm = state(&paused, "fresh", BOT_DELETED, Some(fresh.impact_ref));
    assert_eq!(change(&confirm).unwrap().bot.state, BOT_DELETED);
    assert_eq!(attempt::read(&core, &session, &run.id), finished);
    assert_eq!(wire.counts(), [1; 4]);
}

#[test]
fn unavailable_runs_reject_preview_and_confirmation_without_writes() {
    unavailable("dispatch_run", true);
}

#[test]
fn unavailable_tasks_reject_preview_and_confirmation_without_writes() {
    unavailable("project_task_links", false);
}

fn unavailable(table: &str, with_run: bool) {
    let live = Scratch::new();
    let core = live.open();
    let db = Connection::open(&live.0).unwrap();
    let session = user("fault");
    let actor = session.actor_context();
    let inputs = inputs();
    let facts = CoordFactsAdapter::for_core(&core, &session, &inputs);
    let domain = CoordinationDomain::new(&facts);
    let bot = domain.save_bot(&db, &actor, NOW, &save()).unwrap().bot;
    let snapshot = Scratch::new();
    db.execute("VACUUM INTO ?1", [snapshot.0.to_str().unwrap()])
        .unwrap();
    let earlier = snapshot.open();
    let old_reader = CoordFactsAdapter::for_core(&earlier, &session, &inputs);
    let mut wire = Wire::default();
    let run = with_run.then(|| attempt::submit(&core, &session, &bot, &mut wire));
    let change = |req: &ChangeBotState| core.compose_change_bot_state(&session, &inputs, NOW, req);
    let paused = change(&state(&bot, "pause", BOT_DISABLED, None))
        .unwrap()
        .bot;
    let old = CoordinationDomain::new(&old_reader)
        .preview_bot_impact(&db, &actor, NOW, &bot.id)
        .unwrap();
    assert!(old.can_delete);
    let delete = state(&paused, "delete", BOT_DELETED, Some(old.impact_ref));
    let events = domain.events(&db).unwrap();
    // Fault injection only. Keep the preview, state and original attempt intact.
    db.execute(&format!("ALTER TABLE {table} RENAME TO unavailable"), [])
        .unwrap();
    let version = || {
        db.query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    let before = version();
    let preview = core.compose_read_coordination(&session, &inputs, NOW, &view("impact", &bot.id));
    let confirmation = change(&delete);
    assert_eq!(
        (
            preview.err().map(|e| e.code),
            confirmation.err().map(|e| e.code)
        ),
        (
            Some(code::TEMPORARILY_UNAVAILABLE.into()),
            Some(code::TEMPORARILY_UNAVAILABLE.into())
        )
    );
    assert_eq!(version(), before);
    assert_eq!(domain.events(&db).unwrap(), events);
    db.execute(&format!("ALTER TABLE unavailable RENAME TO {table}"), [])
        .unwrap();
    if let Some(run) = run {
        assert_eq!(run.state, "unknown");
        assert_eq!(attempt::read(&core, &session, &run.id), run);
        assert_eq!(change(&delete).unwrap_err().code, code::REVISION_MISMATCH);
        assert_eq!(wire.counts(), [1; 4]);
    } else {
        assert_eq!(change(&delete).unwrap().bot.state, BOT_DELETED);
        assert_eq!(wire.counts(), [0; 4]);
    }
}

#[test]
fn missing_task_table_fails_closed() {
    unavailable("project_tasks", false);
}

#[test]
fn unchanged_completed_attempt_survives_reopen_and_delete() {
    let live = Scratch::new();
    let session = user("reopen");
    let inputs = inputs();
    let core = live.open();
    let bot = core
        .compose_save_bot(&session, &inputs, NOW, &save())
        .unwrap()
        .bot;
    let mut wire = Wire::default();
    let run = attempt::submit(&core, &session, &bot, &mut wire);
    settle(&core, &wire);
    let terminal = attempt::read(&core, &session, &run.id);
    assert_eq!(terminal.state, "succeeded");
    let paused = core
        .compose_change_bot_state(
            &session,
            &inputs,
            NOW,
            &state(&bot, "pause", BOT_DISABLED, None),
        )
        .unwrap()
        .bot;
    let Some(ImpactView::Bot(preview)) = core
        .compose_read_coordination(&session, &inputs, NOW, &view("impact", &bot.id))
        .unwrap()
        .impact
    else {
        panic!("no impact")
    };
    assert!(preview.can_delete && preview.inflight_runs.is_empty());
    drop(core);
    let reopened = live.open();
    let req = state(&paused, "delete", BOT_DELETED, Some(preview.impact_ref));
    assert_eq!(
        reopened
            .compose_change_bot_state(&session, &inputs, NOW, &req)
            .unwrap()
            .bot
            .state,
        BOT_DELETED
    );
    assert!(
        reopened
            .compose_change_bot_state(&session, &inputs, NOW, &req)
            .unwrap()
            .replayed
    );
    assert_eq!(attempt::read(&reopened, &session, &run.id), terminal);
    assert_eq!(wire.counts(), [1; 4]);
}
