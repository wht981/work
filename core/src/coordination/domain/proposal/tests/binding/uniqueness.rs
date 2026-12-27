use super::*;

mod entry_points;

fn assert_exists(error: handoff::api::ApiError) {
    assert_eq!(error.code, code::REQUEST_MISMATCH);
    assert_eq!(error.reason, "该草案版本的提案已存在。");
    assert_eq!(error.scope, None);
    assert!(error.allowed.is_empty());
}

#[test]
fn same_version_new_source_cannot_replay_or_create_a_second_proposal() {
    let mut f = Fixture::new();
    let owner = f.actor.clone();
    let original = f.original(TOOLS).unwrap();
    let first = f.submit(&original, REVIEW).unwrap().saved;
    let writes = f.core.db.total_changes();
    f.actor.source_id = "another-window".into();

    // The old binding cannot be borrowed. A fresh valid one cannot take over.
    assert_eq!(
        f.submit(&original, REVIEW).unwrap_err().code,
        code::NOT_PERMITTED
    );
    assert_eq!(
        f.validate(&first, TOOLS).unwrap_err().code,
        code::NOT_PERMITTED
    );
    assert_exists(f.suggest(NOW, TOOLS, REVIEW).unwrap_err());
    assert_exists(f.suggest(NOW, TOOLS, LOOKUP).unwrap_err());
    f.actor.actor_kind = "tool".into();
    assert_exists(f.suggest(NOW, TOOLS, REVIEW).unwrap_err());
    f.actor = owner;
    f.validate(&first, TOOLS).unwrap();
    let replay = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved;
    assert!(replay.replayed);
    assert_eq!(replay.proposal, first.proposal);
    assert_eq!(replay.steps, first.steps);
    assert_eq!(f.core.db.total_changes(), writes);
    assert_eq!(f.proposal_events(), 1);
    f.assert_effects(1, 1);
}

#[test]
fn cross_source_must_pass_live_authorization_before_any_existence_hint() {
    let mut f = Fixture::new();
    let first = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved;
    f.actor.source_id = "another-window".into();
    let bound = f.original(TOOLS).unwrap();
    let writes = f.core.db.total_changes();
    f.facts.trusted = false;
    assert_eq!(
        f.submit(&bound, REVIEW).unwrap_err().code,
        code::NOT_PERMITTED
    );
    f.facts.trusted = true;
    assert_eq!(
        f.suggest(NOW, &["read"], REVIEW).unwrap_err().code,
        code::NOT_PERMITTED
    );
    assert_eq!(
        f.suggest(END, TOOLS, REVIEW).unwrap_err().code,
        code::AUTHORIZATION_EXPIRED
    );
    f.facts.inputs.get_mut("a").unwrap().readable = false;
    assert_eq!(
        f.submit(&bound, REVIEW).unwrap_err(),
        crate::coordination::hidden()
    );
    assert!(f.validate(&first, TOOLS).is_err());
    assert_eq!(f.core.db.total_changes(), writes);
    f.assert_effects(1, 1);
}

#[test]
fn another_account_profile_user_or_revision_has_its_own_draft() {
    for different in ["account", "profile", "user", "revision"] {
        let mut f = Fixture::new();
        let first = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved;
        match different {
            "account" => f.actor.account_id = "other-account".into(),
            "profile" => f.actor.profile_id = "other-profile".into(),
            "revision" => f.facts.draft_ref = "selection-7@r2",
            "user" => {
                f.actor = ActorContext::user("peer");
                f.draft().user_id = "peer".into();
                let draft = f.facts.draft.as_ref().unwrap();
                CoordinationDomain::new(&f.facts)
                    .set_director(
                        &f.core.db,
                        &f.actor,
                        NOW,
                        &SetDirector {
                            request_id: "appoint-peer".into(),
                            user_id: f.actor.user_id.clone(),
                            scope_ref: draft.scope_ref.clone(),
                            expected_revision: 0,
                            bot_id: draft.bot_id.clone(),
                            expires_at: Some(END.into()),
                        },
                    )
                    .unwrap();
            }
            _ => unreachable!(),
        }
        let second = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved;
        assert!(!second.replayed);
        assert_ne!(second.proposal.id, first.proposal.id);
        f.validate(&second, TOOLS).unwrap();
        assert!(f.validate(&first, TOOLS).is_err());
        assert_eq!(f.proposal_events(), 2);
        f.assert_effects(2, 2);
    }
}

#[test]
fn two_connections_competing_for_the_same_revision_commit_once() {
    race([("window-a", false), ("window-b", false)]);
}

fn race(contenders: [(&str, bool); 2]) {
    let mut f = Fixture::new();
    let nonce: String = f
        .core
        .db
        .query_row("SELECT hex(randomblob(16))", [], |r| r.get(0))
        .unwrap();
    let path = std::env::temp_dir().join(format!("director-{nonce}.sqlite"));
    f.core
        .db
        .execute("VACUUM INTO ?1", [path.to_str().unwrap()])
        .unwrap();
    let gate = std::sync::Barrier::new(2);
    let requests = contenders.map(|(source, manual)| {
        f.actor.source_id = source.into();
        let db = rusqlite::Connection::open(&path).unwrap();
        (db, f.actor.clone(), f.original(TOOLS).unwrap(), manual)
    });
    let facts = &f.facts;
    let results = std::thread::scope(|scope| {
        let start = &gate;
        requests
            .map(|(db, actor, original, manual)| {
                scope.spawn(move || {
                    start.wait();
                    let domain = CoordinationDomain::new(facts);
                    if manual {
                        domain.propose_coordination(
                            &db,
                            &actor,
                            NOW,
                            &entry_points::request("manual", DRAFT),
                        )
                    } else {
                        domain
                            .propose_director_intent(&db, &actor, NOW, &original, TOOLS, REVIEW)
                            .map(|p| p.saved)
                    }
                })
            })
            .map(|thread| thread.join().unwrap())
    });
    f.core.db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(f.proposal_events(), 1);
    f.assert_effects(1, 1);
    drop(f);
    std::fs::remove_file(path).unwrap();
    match results {
        [Ok(first), Err(error)] | [Err(error), Ok(first)] => {
            assert!(!first.replayed);
            assert_exists(error);
        }
        other => panic!("expected one proposal and one conflict, got {other:?}"),
    }
}

#[test]
fn existing_proposal_is_not_a_read_grant_or_a_second_write() {
    let mut f = Fixture::new();
    let db = &f.core.db;
    let count = || {
        db.query_row("SELECT count(*) FROM coordination_request", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap()
    };
    let before = count();
    let first = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved;
    // Only the original receipt and reverse link, no extra claim record.
    assert_eq!(count(), before + 2);
    f.facts.proposal_visible = false;
    assert_eq!(
        f.suggest(NOW, TOOLS, REVIEW).unwrap_err(),
        crate::coordination::hidden()
    );
    f.actor.source_id = "another-window".into();
    assert_exists(f.suggest(NOW, TOOLS, REVIEW).unwrap_err());
    assert_eq!(
        f.validate(&first, TOOLS).unwrap_err(),
        crate::coordination::hidden()
    );
    // An unreadable source must never decode another source's stored result.
    let corrupt =
        "UPDATE coordination_request SET result_json='invalid' WHERE action='ProposeCoordination'";
    assert_eq!(db.execute(corrupt, []).unwrap(), 1);
    let writes = db.total_changes();
    assert_exists(f.suggest(NOW, TOOLS, REVIEW).unwrap_err());
    assert_eq!(count(), before + 2);
    assert_eq!(db.total_changes(), writes);
    f.assert_effects(1, 1);
}

#[test]
fn preexisting_source_bound_receipt_still_occupies_its_draft_without_a_migration() {
    let mut f = Fixture::new();
    let original = f.original(TOOLS).unwrap();
    let first = f.submit(&original, REVIEW).unwrap().saved;
    // Restore the exact previous storage layout. The proposal and input
    // fingerprint are unchanged, only the journal key and reverse link differ.
    let db = &f.core.db;
    assert_eq!(
        db.execute(
            "UPDATE coordination_request SET request_id=?1 WHERE action='ProposeCoordination'",
            [&original.request_id]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.execute(
            "UPDATE coordination_request SET result_json='null' WHERE action='DirectorProposal'",
            []
        )
        .unwrap(),
        1
    );
    let writes = db.total_changes();
    f.validate(&first, TOOLS).unwrap();
    let replay = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved;
    assert!(replay.replayed);
    assert_eq!(replay.proposal, first.proposal);
    f.actor.source_id = "another-window".into();
    assert_exists(f.suggest(NOW, TOOLS, REVIEW).unwrap_err());
    assert!(f.validate(&first, TOOLS).is_err());
    assert_eq!(db.total_changes(), writes);
    f.actor.account_id = "other-account".into();
    assert!(!f.suggest(NOW, TOOLS, REVIEW).unwrap().saved.replayed);
    f.assert_effects(2, 2);
}

#[test]
fn failed_receipt_does_not_reserve_the_draft_or_leave_a_reverse_link() {
    let mut f = Fixture::new();
    let db = &f.core.db;
    db.execute_batch(
        "CREATE TEMP TRIGGER fail_receipt BEFORE INSERT ON coordination_request
         WHEN NEW.action = 'ProposeCoordination'
         BEGIN SELECT RAISE(ABORT, 'receipt unavailable'); END;",
    )
    .unwrap();
    assert_eq!(
        f.suggest(NOW, TOOLS, REVIEW).unwrap_err().code,
        code::TEMPORARILY_UNAVAILABLE
    );
    assert_eq!(f.proposal_events(), 0);
    f.assert_effects(0, 0);
    let links: i64 = db
        .query_row(
            "SELECT count(*) FROM coordination_request WHERE action='DirectorProposal'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(links, 0);
    db.execute_batch("DROP TRIGGER fail_receipt").unwrap();
    let original = f.actor.clone();
    f.actor.source_id = "another-window".into();
    let saved = f.suggest(NOW, TOOLS, REVIEW).unwrap().saved;
    f.validate(&saved, TOOLS).unwrap();
    f.actor = original;
    assert_exists(f.suggest(NOW, TOOLS, REVIEW).unwrap_err());
    assert_eq!(f.proposal_events(), 1);
    f.assert_effects(1, 1);
}
