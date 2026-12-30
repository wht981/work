use super::fixture::{owner, Case, NOW};
use handoff::api::{code, coordination::ReadCoordination};
use records::{
    compose::{CoordFactsAdapter, SessionPrincipal},
    coordination::CoordinationDomain,
};

// The record remains live until 11:00. Only the grant expires at 10:00:01.
const EXPIRY: i64 = 1_798_192_801;
const BEFORE: &str = "2026-12-25T10:00:00.999Z";
const AT: &str = "2026-12-25T10:00:01Z";
const AFTER: &str = "2026-12-25T10:00:01.001Z";

fn request(case: &Case) -> ReadCoordination {
    ReadCoordination {
        scope_ref: "scope".into(),
        view: "memory".into(),
        target_ref: Some(case.bot.id.clone()),
        page_ref: None,
    }
}

fn saved_case() -> (Case, String) {
    let case = Case::new();
    case.select_chat();
    let id = case.saved(&case.core());
    (case, id)
}

fn assert_denied(session: SessionPrincipal, now: &str) {
    let (case, id) = saved_case();
    let core = case.core();
    let db = case.db();
    let facts = CoordFactsAdapter::for_core(&core, &session, &case.inputs);
    let domain = CoordinationDomain::new(&facts);
    let read = core.compose_read_coordination(&session, &case.inputs, now, &request(&case));
    let (rows, refs, sources) = match read {
        Ok(view) => (
            view.memories.len(),
            view.memories
                .iter()
                .filter(|m| m.content_ref.is_some())
                .count(),
            view.sources.len(),
        ),
        Err(err) => {
            assert!(matches!(
                err.code.as_str(),
                code::NOT_PERMITTED | code::AUTHORIZATION_EXPIRED
            ));
            (0, 0, 0)
        }
    };
    let fill = domain.populate_memory_cache(&db, &session.actor_context(), now, &case.bot.id);
    let count = domain.cached_memory_count(&db, None).unwrap();
    assert_eq!(
        (rows, refs, sources, count),
        (0, 0, 0, 0),
        "cache result: {fill:?}"
    );
    assert!(matches!(
        fill.unwrap_err().code.as_str(),
        code::NOT_PERMITTED | code::AUTHORIZATION_EXPIRED
    ));
    assert_eq!(db.total_changes(), 0);

    assert!(core
        .compose_preview_bot_memory(&session, &case.inputs, now, "chat", &id, 7)
        .is_err());
    let pending = core
        .compose_preview_bot_memory(&owner(), &case.inputs, NOW, "chat", &id, 7)
        .unwrap();
    assert!(core
        .compose_with_bot_memory(
            &session,
            &case.inputs,
            now,
            pending,
            |_| panic!("invalid grant reached consent"),
            |_| panic!("invalid grant consumed content"),
        )
        .is_err());
    case.assert_no_attempts();
}

#[test]
fn expired_grant_cannot_read_or_refill() {
    assert_denied(owner().with_grant_expiry(1, EXPIRY), AFTER);
}

#[test]
fn grant_expires_at_the_exact_boundary() {
    assert_denied(owner().with_grant_expiry(1, EXPIRY), AT);
}

#[test]
fn zero_grant_revision_cannot_read_or_refill() {
    assert_denied(owner().with_grant_expiry(0, EXPIRY), BEFORE);
}

#[test]
fn removed_read_cannot_read_or_refill() {
    assert_denied(owner().without_permission("read"), BEFORE);
}

#[test]
fn delegated_actor_cannot_use_the_owners_memory() {
    assert_denied(owner().as_bot_actor("agent"), BEFORE);
}

#[test]
fn renewed_grant_requires_a_new_preview() {
    let (case, id) = saved_case();
    let core = case.core();
    let preview = |user: &SessionPrincipal| {
        core.compose_preview_bot_memory(user, &case.inputs, NOW, "chat", &id, 7)
            .unwrap()
    };
    let pending = preview(&owner());
    let renewed = owner().with_grant_expiry(2, EXPIRY);
    assert!(core
        .compose_with_bot_memory(
            &renewed,
            &case.inputs,
            BEFORE,
            pending,
            |_| panic!("old preview reached consent"),
            |_| panic!("old preview consumed content"),
        )
        .is_err());
    assert_eq!(preview(&renewed).memory().id, id);
    case.assert_no_attempts();
}

#[test]
fn live_grant_can_read_and_fill_until_the_last_millisecond() {
    let (case, id) = saved_case();
    let core = case.core();
    let db = case.db();
    let session = owner().with_grant_expiry(7, EXPIRY);
    let facts = CoordFactsAdapter::for_core(&core, &session, &case.inputs);
    let domain = CoordinationDomain::new(&facts);
    let view = core
        .compose_read_coordination(&session, &case.inputs, BEFORE, &request(&case))
        .unwrap();
    assert_eq!(view.sources, ["src"]);
    assert_eq!(view.memories.len(), 1);
    assert_eq!(view.memories[0].id, id);
    assert_eq!(
        view.memories[0].content_ref.as_deref(),
        Some("selected-ref")
    );
    assert_eq!(
        domain
            .populate_memory_cache(&db, &session.actor_context(), BEFORE, &case.bot.id)
            .unwrap(),
        1
    );
    assert_eq!(domain.cached_memory_count(&db, None).unwrap(), 1);
    case.assert_no_attempts();
}

#[test]
fn expired_session_cannot_replace_an_existing_cache_or_replay_a_write() {
    let case = Case::new();
    case.select_chat();
    let core = case.core();
    let db = case.db();
    let session = owner().with_grant_expiry(1, EXPIRY);
    let facts = CoordFactsAdapter::for_core(&core, &session, &case.inputs);
    let domain = CoordinationDomain::new(&facts);
    let actor = session.actor_context();
    let saved = domain
        .change_bot_memory(&db, &actor, NOW, &case.save)
        .unwrap();
    let pending = core
        .compose_preview_bot_memory(&session, &case.inputs, BEFORE, "chat", &saved.memory.id, 7)
        .unwrap();
    assert_eq!(
        domain
            .populate_memory_cache(&db, &actor, BEFORE, &case.bot.id)
            .unwrap(),
        1
    );
    let before = db.total_changes();
    let replay = domain.change_bot_memory(&db, &actor, AT, &case.save);
    let fill = domain.populate_memory_cache(&db, &actor, AT, &case.bot.id);
    assert!(
        replay.is_err() && fill.is_err(),
        "replayed={}, cache={fill:?}",
        replay.is_ok()
    );
    assert_eq!(db.total_changes(), before);
    assert!(core
        .compose_with_bot_memory(
            &session,
            &case.inputs,
            AT,
            pending,
            |_| panic!("expired grant reached consent"),
            |_| panic!("expired grant consumed content"),
        )
        .is_err());
    let stamp: String = db
        .query_row(
            "SELECT derived_at FROM coordination_memory_cache",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stamp, BEFORE);
    case.assert_no_attempts();
}

#[test]
fn another_profile_cannot_fill_cache_using_the_saving_actor() {
    let (case, _) = saved_case();
    let core = case.core();
    let db = case.db();
    let other = SessionPrincipal::for_user(
        "u",
        "env",
        "acct",
        "another",
        "archive",
        "scope",
        &["read", "write"],
    );
    let facts = CoordFactsAdapter::for_core(&core, &other, &case.inputs);
    let domain = CoordinationDomain::new(&facts);
    assert!(domain
        .populate_memory_cache(&db, &owner().actor_context(), NOW, &case.bot.id)
        .is_err());
    assert_eq!(domain.cached_memory_count(&db, None).unwrap(), 0);
    assert_eq!(db.total_changes(), 0);
    case.assert_no_attempts();
}

fn other_session(account: &str, profile: &str) -> SessionPrincipal {
    SessionPrincipal::for_user(
        "u",
        "env",
        account,
        profile,
        "archive",
        "scope",
        &["read", "write"],
    )
}

fn refresh(case: &Case, user: &SessionPrincipal, now: &str) -> usize {
    let core = case.core();
    let facts = CoordFactsAdapter::for_core(&core, user, &case.inputs);
    CoordinationDomain::new(&facts)
        .populate_memory_cache(&case.db(), &user.actor_context(), now, &case.bot.id)
        .unwrap()
}

fn cache_entries(case: &Case) -> Vec<(String, String)> {
    case.db()
        .prepare("SELECT memory_id, derived_at FROM coordination_memory_cache ORDER BY derived_at")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn switching_account_or_profile_preserves_the_original_cache_without_exposing_it() {
    let (case, id) = saved_case();
    assert_eq!(refresh(&case, &owner(), NOW), 1);
    for user in [
        other_session("other", "profile"),
        other_session("acct", "other"),
    ] {
        assert_eq!(refresh(&case, &user, BEFORE), 0);
        let view = case
            .core()
            .compose_read_coordination(&user, &case.inputs, BEFORE, &request(&case))
            .unwrap();
        assert!(view.memories.is_empty() && view.sources.is_empty());
        assert_eq!(cache_entries(&case), [(id.clone(), NOW.into())]);
    }
    case.assert_no_attempts();
}

#[test]
fn refresh_is_per_profile_but_source_withdrawal_clears_both_profiles() {
    let (case, first) = saved_case();
    let other = other_session("acct", "other");
    let mut save = case.save.clone();
    save.request_id = "second-profile".into();
    let second = case
        .core()
        .compose_change_bot_memory(&other, &case.inputs, NOW, &save, Some(7))
        .unwrap()
        .memory
        .id;
    assert_ne!(first, second);
    assert_eq!(refresh(&case, &owner(), NOW), 1);
    assert_eq!(refresh(&case, &other, BEFORE), 1);
    assert_eq!(refresh(&case, &owner(), AT), 1);
    assert_eq!(
        cache_entries(&case),
        [(second, BEFORE.into()), (first, AT.into())]
    );

    let core = case.core();
    case.revoke(&core);
    assert_eq!(
        core.compose_invalidate_bot_memory_source(&owner(), &case.inputs, AFTER, "src")
            .unwrap(),
        2
    );
    assert!(cache_entries(&case).is_empty());
    for user in [owner(), other] {
        assert_eq!(refresh(&case, &user, AFTER), 0);
        let view = core
            .compose_read_coordination(&user, &case.inputs, AFTER, &request(&case))
            .unwrap();
        assert!(view.memories.is_empty() && view.sources.is_empty());
    }
    case.assert_no_attempts();
}

#[test]
fn refresh_after_material_withdrawal_drops_even_another_profiles_index() {
    let (case, _) = saved_case();
    assert_eq!(refresh(&case, &owner(), NOW), 1);
    case.revoke(&case.core());
    // Simulate reopening before the explicit cleanup has run.
    assert_eq!(refresh(&case, &other_session("acct", "other"), BEFORE), 0);
    assert!(cache_entries(&case).is_empty());
    case.assert_no_attempts();
}

#[test]
fn cleanup_requires_a_live_human_grant_and_ownership_of_the_revoked_source() {
    let (case, _) = saved_case();
    let core = case.core();
    let session = owner().with_grant_expiry(1, EXPIRY);
    let db = case.db();
    let facts = CoordFactsAdapter::for_core(&core, &session, &case.inputs);
    let domain = CoordinationDomain::new(&facts);
    assert_eq!(
        domain
            .populate_memory_cache(&db, &session.actor_context(), NOW, &case.bot.id)
            .unwrap(),
        1
    );
    let cleanup = |user: &SessionPrincipal, time: &str| {
        core.compose_invalidate_bot_memory_source(user, &case.inputs, time, "src")
    };
    let state = || {
        db.query_row(
            "SELECT source_revoked, content_ref IS NULL, revision,
             (SELECT count(*) FROM coordination_memory_cache) FROM coordination_memory",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .unwrap()
    };
    assert!(cleanup(&session, NOW).is_err());
    case.revoke(&core);
    let principal = |user, account, profile| {
        SessionPrincipal::for_user(
            user,
            "env",
            account,
            profile,
            "archive",
            "scope",
            &["read", "write"],
        )
    };
    for (label, invalid, time) in [
        ("wrong actor", principal("other", "acct", "profile"), BEFORE),
        ("wrong account", principal("u", "other", "profile"), BEFORE),
        ("delegated", owner().as_bot_actor("u"), BEFORE),
        ("read only", owner().without_permission("write"), BEFORE),
        ("at expiry", owner().with_grant_expiry(1, EXPIRY), AT),
        ("no read", owner().without_permission("read"), BEFORE),
        ("missing profile", principal("u", "acct", ""), BEFORE),
        (
            "zero revision",
            owner().with_grant_expiry(0, EXPIRY),
            BEFORE,
        ),
        ("expired", owner().with_grant_expiry(1, EXPIRY), AFTER),
    ] {
        assert!(cleanup(&invalid, time).is_err(), "{label}");
        assert_eq!(state(), (0, 0, 1, 1), "{label}");
    }
    assert_eq!(cleanup(&session, BEFORE).unwrap(), 1);
    assert_eq!(state(), (1, 1, 2, 0));
    assert_eq!(cleanup(&owner(), AFTER).unwrap(), 0);
    assert_eq!(state(), (1, 1, 2, 0));
    case.assert_no_attempts();
}
