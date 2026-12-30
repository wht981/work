#[path = "bot_memory/fixture.rs"]
mod fixture;
#[path = "bot_memory/grant.rs"]
mod grant;

use fixture::{config, owner, Case, END, NOW};
use handoff::api::{
    code,
    coordination::{ChangeBotMemory, ReadCoordination},
};
use records::{
    compose::{CoordFactsAdapter, SessionPrincipal},
    coordination::CoordinationDomain,
};

#[test]
fn replay_after_withdrawal_never_returns_saved_reference() {
    let case = Case::new();
    let db = case.db();
    let core = case.core();
    let session = owner();
    let facts = CoordFactsAdapter::for_core(&core, &session, &case.inputs);
    let domain = CoordinationDomain::new(&facts);
    let actor = session.actor_context();
    domain
        .change_bot_memory(&db, &actor, NOW, &case.save)
        .unwrap();
    assert_eq!(domain.invalidate_source(&db, NOW, "src").unwrap(), 1);
    assert_eq!(
        domain
            .change_bot_memory(&db, &actor, NOW, &case.save)
            .unwrap_err()
            .code,
        code::AUTHORIZATION_WITHDRAWN
    );
}

#[test]
fn cache_refresh_at_expiry_removes_the_previous_entry() {
    let case = Case::new();
    let db = case.db();
    let core = case.core();
    let session = owner();
    let facts = CoordFactsAdapter::for_core(&core, &session, &case.inputs);
    let domain = CoordinationDomain::new(&facts);
    let actor = session.actor_context();
    domain
        .change_bot_memory(&db, &actor, NOW, &case.save)
        .unwrap();
    assert_eq!(
        domain
            .populate_memory_cache(&db, &actor, NOW, &case.bot.id)
            .unwrap(),
        1
    );
    assert_eq!(
        domain
            .populate_memory_cache(&db, &actor, END, &case.bot.id)
            .unwrap(),
        0
    );
    assert_eq!(domain.cached_memory_count(&db, None).unwrap(), 0);
}

#[test]
fn available_source_with_new_revision_is_not_the_saved_source() {
    let case = Case::new();
    let db = case.db();
    let core = case.core();
    let session = owner();
    let facts = CoordFactsAdapter::for_core(&core, &session, &case.inputs);
    let domain = CoordinationDomain::new(&facts);
    let actor = session.actor_context();
    domain
        .change_bot_memory(&db, &actor, NOW, &case.save)
        .unwrap();
    let read = || {
        core.compose_read_coordination(
            &session,
            &case.inputs,
            NOW,
            &ReadCoordination {
                scope_ref: "scope".into(),
                view: "memory".into(),
                target_ref: Some(case.bot.id.clone()),
                page_ref: None,
            },
        )
        .unwrap()
        .memories
        .len()
    };
    assert_eq!(read(), 1);
    db.execute("UPDATE files_sources SET revision=8", [])
        .unwrap();
    assert_eq!(read(), 0);
}

#[test]
fn b7_c07_normal() {
    let mut case = Case::new();
    case.select_chat();
    let session = owner();
    let core = case.core();
    let id = case.saved(&core);
    let mut other = case.inputs.memory_drafts["draft"].clone();
    other.content_ref = Some("unselected-ref".into());
    case.inputs.memory_drafts.insert("other".into(), other);
    core.compose_change_bot_memory(
        &session,
        &case.inputs,
        NOW,
        &ChangeBotMemory {
            request_id: "other-save".into(),
            draft_ref: Some("other".into()),
            ..case.save.clone()
        },
        Some(7),
    )
    .unwrap();
    let replay = core
        .compose_change_bot_memory(&session, &case.inputs, NOW, &case.save, Some(7))
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.memory.content_ref.as_deref(), Some("selected-ref"));
    assert_eq!(
        case.db()
            .query_row(
                "SELECT count(*) FROM coordination_request WHERE result_json LIKE '%selected-ref%'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    drop(core);
    let core = case.core();
    let preview = || {
        core.compose_preview_bot_memory(&session, &case.inputs, NOW, "chat", &id, 7)
            .unwrap()
    };
    let pending = preview();
    assert!(pending.memory().content_ref.is_none());
    assert_eq!(pending.target().bot_id.as_ref(), Some(&case.bot.id));
    assert_eq!(pending.target().bot_config_version, Some(1));
    let mut used = Vec::new();
    core.compose_with_bot_memory(
        &session,
        &case.inputs,
        NOW,
        pending,
        |p| {
            p.target().id == "first-target"
                && p.route().model_id.as_deref() == Some("model")
                && p.selection() == 1
                && p.purpose() == "work"
                && p.memory().id == id
                && p.source_revision() == 7
        },
        |content| used.push(content.to_owned()),
    )
    .unwrap();
    assert_eq!(used, ["selected-ref"]);
    let edited = config(&core, &case.db(), &case.inputs, "edit", Some(&case.bot));
    assert_eq!(edited.config_version, 2);
    assert_eq!(preview().target().bot_config_version, Some(1));
    let formerly_valid = preview();
    assert!(core
        .compose_invalidate_bot_memory_source(&session, &case.inputs, NOW, "src")
        .is_err());
    case.revoke(&core);
    assert_eq!(
        core.compose_with_bot_memory(
            &session,
            &case.inputs,
            NOW,
            formerly_valid,
            |p| p.memory().id == id,
            |c| used.push(c.into())
        )
        .unwrap_err()
        .code,
        code::AUTHORIZATION_WITHDRAWN
    );
    assert_eq!(used, ["selected-ref"]);
    assert_eq!(
        core.compose_invalidate_bot_memory_source(&session, &case.inputs, NOW, "src")
            .unwrap(),
        2
    );
    drop(core);
    let reopened = case.core();
    assert_eq!(
        reopened
            .compose_invalidate_bot_memory_source(&session, &case.inputs, NOW, "src")
            .unwrap(),
        0
    );
    assert!(reopened
        .compose_preview_bot_memory(&session, &case.inputs, NOW, "chat", &id, 7)
        .is_err());
    assert_eq!(
        reopened
            .compose_change_bot_memory(&session, &case.inputs, NOW, &case.save, Some(7))
            .unwrap_err()
            .code,
        code::AUTHORIZATION_WITHDRAWN
    );
    let db = case.db();
    let revoked = "SELECT count(*) FROM coordination_memory WHERE bot_id=?1
                   AND content_ref IS NULL AND source_revoked=1 AND revision=2";
    assert_eq!(
        db.query_row(revoked, [&case.bot.id], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    let events =
        "SELECT count(*) FROM coordination_event WHERE json_extract(payload,'$.kind')='memory'
                  AND payload NOT LIKE '%selected-ref%'";
    assert_eq!(db.query_row(events, [], |r| r.get::<_, i64>(0)).unwrap(), 4);
    case.assert_no_attempts();
}

#[test]
fn b7_c07_reject() {
    let case = Case::new();
    case.select_chat();
    let core = case.core();
    let session = owner();
    assert_eq!(
        core.compose_change_bot_memory(&session, &case.inputs, NOW, &case.save, Some(6))
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
    let id = case.saved(&core);
    let preview = || {
        core.compose_preview_bot_memory(&session, &case.inputs, NOW, "chat", &id, 7)
            .unwrap()
    };
    let mut count = 0;
    let mut consume = |_: &str| count += 1;
    let consent = |m: &handoff::api::coordination::BotMemory| m.id == id && m.revision == 1;
    for (user, account, profile, scope) in [
        ("other", "acct", "profile", "scope"),
        ("u", "wrong", "profile", "scope"),
        ("u", "acct", "other", "scope"),
        ("u", "acct", "profile", "other"),
    ] {
        let foreign = SessionPrincipal::for_user(
            user,
            "env",
            account,
            profile,
            "archive",
            scope,
            &["read", "write", "disclose"],
        );
        assert!(core
            .compose_preview_bot_memory(&foreign, &case.inputs, NOW, "chat", &id, 7)
            .is_err());
        assert_eq!(
            core.compose_with_bot_memory(
                &foreign,
                &case.inputs,
                NOW,
                preview(),
                |p| consent(p.memory()),
                &mut consume
            )
            .unwrap_err()
            .code,
            code::NOT_PERMITTED
        );
    }
    assert!(core
        .compose_preview_bot_memory(&session, &case.inputs, NOW, "chat", &id, 6)
        .is_err());
    assert!(core
        .compose_with_bot_memory(
            &session,
            &case.inputs,
            NOW,
            preview(),
            |_| false,
            &mut consume
        )
        .is_err());
    assert!(core
        .compose_with_bot_memory(
            &owner().without_permission("disclose"),
            &case.inputs,
            NOW,
            preview(),
            |p| consent(p.memory()),
            &mut consume
        )
        .is_err());
    assert_eq!(
        core.compose_with_bot_memory(
            &session,
            &case.inputs,
            END,
            preview(),
            |p| consent(p.memory()),
            &mut consume
        )
        .unwrap_err()
        .code,
        code::AUTHORIZATION_EXPIRED
    );
    let switched = preview();
    let back = preview();
    case.switch("other-target");
    assert_eq!(
        core.compose_with_bot_memory(
            &session,
            &case.inputs,
            NOW,
            switched,
            |p| consent(p.memory()),
            &mut consume
        )
        .unwrap_err()
        .code,
        code::NOT_PERMITTED
    );
    case.switch("first-target");
    assert_eq!(
        core.compose_with_bot_memory(
            &session,
            &case.inputs,
            NOW,
            back,
            |p| consent(p.memory()),
            &mut consume
        )
        .unwrap_err()
        .code,
        code::REVISION_MISMATCH
    );
    let before_scope_change = preview();
    let db = case.db();
    db.execute("UPDATE harness_route SET scope_id='other'", [])
        .unwrap();
    assert!(core
        .compose_with_bot_memory(
            &session,
            &case.inputs,
            NOW,
            before_scope_change,
            |p| consent(p.memory()),
            &mut consume
        )
        .is_err());
    db.execute("UPDATE harness_route SET scope_id='scope'", [])
        .unwrap();
    let before_change = preview();
    core.compose_change_bot_memory(
        &session,
        &case.inputs,
        NOW,
        &ChangeBotMemory {
            request_id: "correct".into(),
            operation: "correct".into(),
            memory_id: Some(id.clone()),
            expected_revision: 1,
            ..case.save.clone()
        },
        Some(7),
    )
    .unwrap();
    assert_eq!(
        core.compose_with_bot_memory(
            &session,
            &case.inputs,
            NOW,
            before_change,
            |p| consent(p.memory()),
            &mut consume
        )
        .unwrap_err()
        .code,
        code::REVISION_MISMATCH
    );
    assert!(core
        .compose_change_bot_memory(&session, &case.inputs, NOW, &case.save, Some(7))
        .is_err());
    let pending = preview();
    let result = core.compose_with_bot_memory(
        &session,
        &case.inputs,
        NOW,
        pending,
        |p| {
            case.revoke(&core);
            p.memory().id == id && p.memory().revision == 2
        },
        &mut consume,
    );
    assert_eq!(result.unwrap_err().code, code::AUTHORIZATION_WITHDRAWN);
    assert_eq!(count, 0);
    case.assert_no_attempts();
}

#[test]
fn reopen_between_material_withdrawal_and_cleanup_discards_cache() {
    let case = Case::new();
    let session = owner();
    let actor = session.actor_context();
    {
        let core = case.core();
        let db = case.db();
        let facts = CoordFactsAdapter::for_core(&core, &session, &case.inputs);
        let domain = CoordinationDomain::new(&facts);
        domain
            .change_bot_memory(&db, &actor, NOW, &case.save)
            .unwrap();
        assert_eq!(
            domain
                .populate_memory_cache(&db, &actor, NOW, &case.bot.id)
                .unwrap(),
            1
        );
        case.revoke(&core);
    }
    let core = case.core();
    let db = case.db();
    let view = core
        .compose_read_coordination(
            &session,
            &case.inputs,
            NOW,
            &ReadCoordination {
                scope_ref: "scope".into(),
                view: "memory".into(),
                target_ref: Some(case.bot.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert!(view.memories.is_empty() && view.sources.is_empty());
    let facts = CoordFactsAdapter::for_core(&core, &session, &case.inputs);
    let domain = CoordinationDomain::new(&facts);
    assert_eq!(
        domain.cached_memory_count(&db, Some(&case.bot.id)).unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM coordination_memory_cache", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap(),
        0
    );
    assert_eq!(
        domain
            .change_bot_memory(&db, &actor, NOW, &case.save)
            .unwrap_err()
            .code,
        code::AUTHORIZATION_WITHDRAWN
    );
}

#[test]
fn cache_cannot_supply_context_after_a_switch_or_expiry() {
    let case = Case::new();
    case.select_chat();
    let session = owner();
    let core = case.core();
    let id = case.saved(&core);
    let db = case.db();
    let facts = CoordFactsAdapter::for_core(&core, &session, &case.inputs);
    let domain = CoordinationDomain::new(&facts);
    let mut uses = 0;
    for (at, switch) in [(END, false), (NOW, true)] {
        let pending = core
            .compose_preview_bot_memory(&session, &case.inputs, NOW, "chat", &id, 7)
            .unwrap();
        assert_eq!(
            domain
                .populate_memory_cache(&db, &session.actor_context(), NOW, &case.bot.id)
                .unwrap(),
            1
        );
        let cached: String = db
            .query_row(
                "SELECT content_ref FROM coordination_memory_cache",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!cached.contains("selected-ref"));
        if switch {
            case.switch("other-target");
        }
        assert!(core
            .compose_with_bot_memory(
                &session,
                &case.inputs,
                at,
                pending,
                |p| p.memory().id == id && p.target().id == "first-target",
                |_| uses += 1
            )
            .is_err());
        assert_eq!(domain.cached_memory_count(&db, None).unwrap(), 0);
    }
    assert_eq!(uses, 0);
    case.assert_no_attempts();
}
