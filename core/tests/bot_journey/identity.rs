use crate::{fixture::*, support::Lab};
use handoff::api::coordination::ParticipantChanged;
use rusqlite::{Connection, OpenFlags};

#[test]
fn b8_c01_normal() {
    let l = Lab::new();
    let b = l.bot();
    let edited = l.config("edit", Some(&b), "explain").unwrap();
    assert_eq!(b.id, edited.bot.id);
    assert_eq!((edited.bot.revision, edited.config.version), (2, 2));
    let l = l.reopen();
    let history = l.view(&b, "config", NOW);
    assert_eq!(history.bots, [edited.bot]);
    assert_eq!(history.configs.len(), 2);
    for (version, duty) in [(1, "review"), (2, "explain")] {
        let c = history
            .configs
            .iter()
            .find(|c| c.version == version)
            .unwrap();
        assert_eq!(c.duty, duty);
        assert_eq!(c.bot_id, b.id);
    }
    let db = Connection::open_with_flags(&l.db.0, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let mut query = db
        .prepare("SELECT kind, payload FROM coordination_event ORDER BY seq")
        .unwrap();
    let mut rows = query.query([]).unwrap();
    for revision in [1, 2] {
        let row = rows.next().unwrap().unwrap();
        assert_eq!(row.get::<_, String>(0).unwrap(), "ParticipantChanged");
        let e: ParticipantChanged =
            serde_json::from_str(&row.get::<_, String>(1).unwrap()).unwrap();
        assert_eq!(e.kind, "bot");
        assert_eq!(e.target_ref, b.id);
        assert_eq!(e.revision, revision);
    }
    assert!(rows.next().unwrap().is_none());
    l.quiet();
}

#[test]
fn b8_c01_reject() {
    let l = Lab::new();
    let b = l.bot();
    let edited = l.config("edit", Some(&b), "explain").unwrap();
    assert!(l.config("stale", Some(&b), "review").is_err());
    assert!(l.config("edit", Some(&b), "explain").unwrap().replayed);
    assert_eq!(l.view(&b, "config", NOW).bots, [edited.bot]);
    assert_eq!(l.db.count("SELECT count(*) FROM coordination_event"), 2);
    l.quiet();
}

#[test]
fn b8_c03_normal() {
    let mut l = Lab::new();
    let old = l.bot();
    let pinned = l.choose(Some(&old));
    let id = l.chat.target_id.clone();
    let new = l.config("edit", Some(&old), "explain").unwrap().bot;
    let mut l = l.reopen();
    assert_eq!(l.chat.target_id, id);
    let first = l.message(pinned);
    assert_eq!(first.message.target_id, id);
    let second = l.prepare(Some(&new));
    assert_ne!(second.message.target_id, id);
    checkpoint(&l.core, &l.s, &l.chat.id, "local only");
    l.chat = l.current();
    l.choose(None);
    let l = l.reopen();
    assert_eq!(draft(&l.core, &l.s, &l.chat.id).text, "local only");
    assert_eq!(
        page(&l.core, &l.s, &l.chat.id, 8, None).messages,
        [first.message, second.message]
    );
    l.quiet();
}

#[test]
fn b8_c03_reject() {
    let mut l = Lab::new();
    let mut b = l.bot();
    let revision = l.chat.revision;
    let route = l.route();
    let target = l.target(&route, Some(&b)).unwrap().unwrap();
    l.choose(None);
    let current = l.current();
    assert!(l.select(&target, revision).is_err());
    b.config_version = 0;
    let invalid = l.target(&route, Some(&b));
    if let Ok(Some(t)) = invalid {
        assert!(
            l.select(&t, current.revision).is_err(),
            "selected version zero"
        );
    }
    assert_eq!(l.current(), current);
    l.quiet();
}

#[test]
fn b8_c06_normal() {
    let l = Lab::new();
    let b = l.bot();
    let off = l.change(&b, "disabled", None).unwrap();
    assert_eq!(off.state, "disabled");
    let l = l.reopen();
    let on = l.change(&off, "enabled", None).unwrap();
    assert_eq!((on.revision, on.config_version), (3, 1));
    let off = l.change(&on, "disabled", None).unwrap();
    let impact = l.impact(&off);
    assert!(impact.can_delete);
    let deleted = l.change(&off, "deleted", Some(impact.impact_ref)).unwrap();
    assert_eq!(deleted.state, "deleted");
    assert!(l.reopen().change(&deleted, "enabled", None).is_err());
}

#[test]
fn b8_c06_reject() {
    let mut l = Lab::new();
    let b = l.bot();
    let off = l.change(&b, "disabled", None).unwrap();
    let impact = l.impact(&off);
    assert!(impact.can_delete);
    l.inputs
        .automations
        .insert(b.id.clone(), vec!["new responsibility".into()]);
    assert!(l.change(&off, "deleted", Some(impact.impact_ref)).is_err());
    assert_eq!(l.view(&b, "config", NOW).bots, [off]);
    l.quiet();
}

// Same local user, distinct account and profile. Selecting a recipient does
// not confirm a handoff of history or reassign an existing approval.
#[test]
fn changing_environment_keeps_local_history_and_draft() {
    let mut l = Lab::new();
    let first = l.bot();
    let old = l.prepare(Some(&first));
    l.grant(&old);
    checkpoint(&l.core, &l.s, &l.chat.id, "private draft");
    l.chat = l.current();
    let other = user("two");
    l.dir = directory(
        &mut l.core,
        &other,
        &l.chat,
        &mut crate::ports::Catalog::default(),
    );
    l.s = crate::environment::session(&other, other.account_id(), &l.dir.caps.scope_id);
    let (route, obs) = l.choose(None);
    assert_ne!(route.harness_id, old.route.harness_id);
    assert!(route.session_id.is_none() && route.source_session_id.is_none());
    assert!(route.cutoff_id.is_none() && route.material_ids.is_empty());
    assert!(!observe(&l.core, &l.s, &old.obs));
    let next = l.message((route, obs));
    assert!(next.message.reference_ids.is_empty());
    assert_ne!(next.req.thread, old.req.thread);
    l.blocked(&next);
    l.blocked(&old);
    let l = l.reopen();
    assert_eq!(draft(&l.core, &l.s, &l.chat.id).text, "private draft");
    assert_eq!(
        page(&l.core, &l.s, &l.chat.id, 8, None).messages,
        [old.message, next.message]
    );
    l.quiet();
}

#[test]
fn b8_c06_resume_requires_current_grant() {
    let mut observed = Vec::new();
    for (revision, expiry) in [(1, CLOCK + 1), (1, CLOCK - 1), (1, CLOCK), (0, CLOCK + 1)] {
        let mut l = Lab::new();
        // A model would also check catalog access against the host clock.
        // This case isolates the management grant at the fixture's NOW.
        let draft = l.inputs.config_drafts.get_mut("review").unwrap();
        draft.harness_id = None;
        draft.model_ref = None;
        let b = l.bot();
        let off = l.change(&b, "disabled", None).unwrap();
        let owner = l.s.clone();
        l.s = owner.clone().with_grant_expiry(revision, expiry);
        let result = l.change(&off, "enabled", None);
        l.s = owner;
        let l = l.reopen();
        let saved = l.view(&off, "config", NOW).bots;
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, b.id);
        observed.push((result.is_ok(), saved[0].state.clone(), saved[0].revision));
        l.quiet();
    }
    assert_eq!(
        observed,
        [
            (true, "enabled".into(), 3),
            (false, "disabled".into(), 2),
            (false, "disabled".into(), 2),
            (false, "disabled".into(), 2),
        ],
        "valid, expired, at expiry, zero grant revision"
    );
}
