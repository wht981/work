//! Committed source withdrawal and memory cleanup cross a transaction boundary.
#[path = "bot_memory/fixture.rs"]
mod fixture;
use fixture::{owner, Case, NOW};
use handoff::api::files::RevokeSource;
use records::compose::{CoordFactsAdapter, SessionPrincipal};
use records::coordination::CoordinationDomain;

const CLOCK: i64 = 1_798_192_800;

fn req() -> RevokeSource {
    RevokeSource {
        request_id: "withdraw".into(),
        source_id: "src".into(),
        expected_revision: 7,
    }
}

fn populated() -> Case {
    let case = Case::new();
    let session = owner();
    let core = case.core();
    case.saved(&core);
    let facts = CoordFactsAdapter::for_core(&core, &session, &case.inputs);
    assert_eq!(
        CoordinationDomain::new(&facts)
            .populate_memory_cache(&case.db(), &session.actor_context(), NOW, &case.bot.id)
            .unwrap(),
        1
    );
    case
}

fn state(case: &Case) -> (i64, i64, i64, i64) {
    case.db()
        .query_row(
            "SELECT source_revoked, content_ref IS NULL, revision,
        (SELECT count(*) FROM coordination_memory_cache) FROM coordination_memory",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
}

fn check_replay(case: &Case) {
    let core = case.core();
    for _ in 0..2 {
        let result = core
            .compose_materials_revoke_source(&owner(), CLOCK, &req())
            .unwrap();
        assert!(result.pending_cleanup.is_empty());
        assert_eq!(result.source.state, "revoked");
        assert_eq!(result.source.revision, 8);
        assert_eq!(state(case), (1, 1, 2, 0));
    }
    case.assert_no_attempts();
}

#[test]
fn normal_withdrawal_clears_cached_and_persistent_references() {
    let case = populated();
    assert_eq!(state(&case), (0, 0, 1, 1));
    check_replay(&case);
}

#[test]
fn committed_withdrawal_survives_cleanup_failure_and_replay_only_retries_cleanup() {
    let case = populated();
    let db = case.db();
    db.execute_batch(
        "CREATE TRIGGER fail_cleanup BEFORE DELETE ON coordination_memory_cache
        BEGIN SELECT RAISE(ABORT,'synthetic failure'); END;",
    )
    .unwrap();
    for _ in 0..2 {
        let core = case.core();
        let outcome = core
            .compose_materials_revoke_source(&owner(), CLOCK, &req())
            .unwrap();
        assert_eq!(outcome.source.state, "revoked");
        assert_eq!(outcome.pending_cleanup, ["bot-memory"]);
        assert_eq!(state(&case), (0, 0, 1, 1));
        assert!(core
            .compose_change_bot_memory(&owner(), &case.inputs, NOW, &case.save, Some(7))
            .is_err());
    }
    db.execute_batch("DROP TRIGGER fail_cleanup").unwrap();
    check_replay(&case);
}

#[test]
fn only_the_original_authorized_request_can_resume_after_a_restart() {
    let case = populated();
    case.revoke(&case.core());
    let core = case.core();
    let mut mismatched = req();
    mismatched.expected_revision = 6;
    assert!(core
        .compose_materials_revoke_source(&owner(), CLOCK, &mismatched)
        .is_err());
    let other = SessionPrincipal::for_user(
        "other",
        "env",
        "acct",
        "profile",
        "archive",
        "scope",
        &["read", "write"],
    );
    for actor in [
        other,
        owner().without_permission("write"),
        owner().with_grant_expiry(1, CLOCK),
    ] {
        assert!(core
            .compose_materials_revoke_source(&actor, CLOCK, &req())
            .is_err());
        assert_eq!(state(&case), (0, 0, 1, 1));
    }
    drop(core);
    check_replay(&case);
}

#[test]
fn wrong_source_or_stale_revision_never_cleans_live_memory() {
    let case = populated();
    let core = case.core();
    let db = case.db();
    db.execute(
        "INSERT INTO files_sources VALUES('other',7,'origin','external','root',NULL,'available',?1,'u','acct')",
        [NOW],
    ).unwrap();
    let mut stale = req();
    stale.expected_revision = 6;
    assert!(core
        .compose_materials_revoke_source(&owner(), CLOCK, &stale)
        .is_err());
    assert_eq!(state(&case), (0, 0, 1, 1));
    let mut other = req();
    other.request_id = "other-withdraw".into();
    other.source_id = "other".into();
    let outcome = core
        .compose_materials_revoke_source(&owner(), CLOCK, &other)
        .unwrap();
    assert!(outcome.pending_cleanup.is_empty());
    assert_eq!(state(&case), (0, 0, 1, 1));
    case.assert_no_attempts();
}

#[test]
fn interrupted_cleanup_does_not_make_an_old_preview_usable_after_switching_back() {
    let case = populated();
    case.select_chat();
    let core = case.core();
    let id = case.saved(&core);
    let session = owner();
    let preview = core
        .compose_preview_bot_memory(&session, &case.inputs, NOW, "chat", &id, 7)
        .unwrap();
    case.switch("other-target");
    case.revoke(&core);
    drop(core);
    case.switch("first-target");
    let reopened = case.core();
    assert!(reopened
        .compose_preview_bot_memory(&session, &case.inputs, NOW, "chat", &id, 7)
        .is_err());
    assert!(reopened
        .compose_with_bot_memory(
            &session,
            &case.inputs,
            NOW,
            preview,
            |_| true,
            |_| panic!("unexpected delivery")
        )
        .is_err());
    check_replay(&case);
}
