mod capabilities;
mod facts;
mod history;

use crate::coordination::{ActorContext, CoordinationDomain};
use facts::Facts;
use handoff::api::code;
use handoff::api::coordination::{Bot, SaveBot};
use rusqlite::Connection;

const NOW: &str = "2026-12-26T10:00:00Z";

fn save(id: &str, bot: Option<&Bot>, config: &str) -> SaveBot {
    SaveBot {
        request_id: id.into(),
        bot_id: bot.map(|b| b.id.clone()),
        name: "复核员".into(),
        expected_revision: bot.map_or(0, |b| b.revision),
        config_ref: config.into(),
    }
}

#[test]
fn stale_edit_with_retired_draft_conflicts_and_non_manager_writes_nothing() {
    let connection = Connection::open_in_memory().unwrap();
    let db = &connection;
    let facts = Facts::default();
    let domain = CoordinationDomain::new(&facts);
    let actor = ActorContext::user("owner");
    let first = domain
        .save_bot(db, &actor, NOW, &save("new", None, "review"))
        .unwrap();
    let edit = save("edit", Some(&first.bot), "restricted");
    let second = domain.save_bot(db, &actor, NOW, &edit).unwrap();
    let before = db.total_changes();

    let other = ActorContext::user("other");
    for req in [save("forged", Some(&second.bot), "review"), edit.clone()] {
        let err = domain.save_bot(db, &other, NOW, &req).unwrap_err();
        assert_eq!(err.code, code::NOT_PERMITTED);
    }
    assert!(domain.save_bot(db, &actor, NOW, &edit).unwrap().replayed);
    let obsolete = save("old-window", Some(&first.bot), "retired");
    let err = domain.save_bot(db, &actor, NOW, &obsolete).unwrap_err();
    assert_eq!(err.code, code::REVISION_MISMATCH);
    assert_eq!(db.total_changes(), before);
}

#[test]
fn direct_domain_create_and_copy_require_a_human_before_replay() {
    // This port grants by user_id alone, including to a delegated actor.
    let db = &Connection::open_in_memory().unwrap();
    let facts = Facts::default();
    let domain = CoordinationDomain::new(&facts);
    let owner = ActorContext::user("owner");
    let req = save("original", None, "review");
    let original = domain.save_bot(db, &owner, NOW, &req).unwrap();
    let copy = |actor: &ActorContext, key: &str| {
        domain.copy_bot(db, actor, NOW, ("scope", &original.bot.id, 1), key, "副本")
    };
    let saved = copy(&owner, "copy").unwrap();
    let before = db.total_changes();
    for kind in ["bot", "flow", "tool"] {
        let delegate = ActorContext {
            actor_kind: kind.into(),
            ..owner.clone()
        };
        for key in ["fresh-copy", "copy"] {
            assert_eq!(copy(&delegate, key).unwrap_err().code, code::NOT_PERMITTED);
        }
        for create in [&save("fresh", None, "review"), &req] {
            let err = domain.save_bot(db, &delegate, NOW, create).unwrap_err();
            assert_eq!(err.code, code::NOT_PERMITTED);
        }
    }
    let replay = copy(&owner, "copy").unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.bot, saved.bot);
    assert_eq!(db.total_changes(), before);
}

#[test]
fn copy_checks_scope_and_both_config_read_rights_before_replay() {
    let db = &Connection::open_in_memory().unwrap();
    let facts = Facts::default();
    let domain = CoordinationDomain::new(&facts);
    let actor = ActorContext::user("owner");
    let original = domain
        .save_bot(db, &actor, NOW, &save("new", None, "review"))
        .unwrap();
    let copy = |scope: &str, key: &str| {
        domain.copy_bot(db, &actor, NOW, (scope, &original.bot.id, 1), key, "副本")
    };
    let saved = copy("scope", "copy").unwrap();
    let before = db.total_changes();
    assert_eq!(
        copy("unreadable", "other").unwrap_err().code,
        code::NOT_PERMITTED
    );
    facts.hidden_config.replace(Some(original.bot.id.clone()));
    for key in ["copy", "fresh"] {
        assert_eq!(copy("scope", key).unwrap_err().code, code::NOT_PERMITTED);
    }
    facts.hidden_config.replace(Some(saved.bot.id));
    assert_eq!(copy("scope", "copy").unwrap_err().code, code::NOT_PERMITTED);
    assert_eq!(db.total_changes(), before);
}

#[test]
fn rename_returns_the_saved_version_even_on_replay() {
    let db = &Connection::open_in_memory().unwrap();
    let facts = Facts::default();
    let domain = CoordinationDomain::new(&facts);
    let actor = ActorContext::user("owner");
    let first = domain
        .save_bot(db, &actor, NOW, &save("new", None, "review"))
        .unwrap();
    let mut req = save("rename", Some(&first.bot), "review");
    req.name = "新名字".into();
    for replay in [false, true] {
        let result = domain.save_bot(db, &actor, NOW, &req).unwrap();
        assert_eq!(result.replayed, replay);
        assert_eq!(result.bot.revision, 2);
        assert_eq!(result.config, first.config);
        assert_eq!(result.config.version, result.bot.config_version);
    }
}
