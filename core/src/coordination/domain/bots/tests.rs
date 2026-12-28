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
