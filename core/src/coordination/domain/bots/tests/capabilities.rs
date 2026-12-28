use super::{save, Facts, NOW};
use crate::coordination::{ActorContext, CoordinationDomain, BOT_DISABLED, BOT_ENABLED};
use handoff::api::code;
use handoff::api::coordination::ChangeBotState;
use handoff::api::harness::{HarnessCapabilities, SessionRoute};
use rusqlite::Connection;

fn model(harness: &str, revision: i64, actions: &[&str]) -> HarnessCapabilities {
    HarnessCapabilities {
        id: format!("caps-{harness}-{revision}"),
        revision,
        harness_id: harness.into(),
        scope_id: "scope".into(),
        observed_at: "2026-12-26T09:00:00Z".into(),
        expires_at: "2026-12-26T11:00:00Z".into(),
        complete: true,
        model_ids: vec!["common-name".into()],
        actions: actions.iter().copied().map(String::from).collect(),
        evidence_id: "offline-catalog".into(),
    }
}

fn route(caps: &HarnessCapabilities) -> SessionRoute {
    SessionRoute {
        id: "preview".into(),
        chat_id: "chat".into(),
        harness_id: caps.harness_id.clone(),
        mode: "new".into(),
        selection: 1,
        scope_id: caps.scope_id.clone(),
        capabilities_id: caps.id.clone(),
        model_id: Some("common-name".into()),
        session_id: None,
        source_session_id: None,
        cutoff_id: None,
        material_ids: vec![],
        differences: vec![],
    }
}

#[test]
fn one_bot_two_environments_narrowing_the_model_never_expands_the_role() {
    let connection = Connection::open_in_memory().unwrap();
    let db = &connection;
    let facts = Facts::default();
    let domain = CoordinationDomain::new(&facts);
    let actor = ActorContext::user("owner");
    let saved = domain
        .save_bot(db, &actor, NOW, &save("new", None, "review"))
        .unwrap();
    let before = db.total_changes();
    let requested = ["search", "write", "read", "read", "skill-v1"].map(String::from);
    let preview = |target: &SessionRoute, caps: &HarnessCapabilities| {
        domain.bot_capabilities(db, &actor, NOW, &saved.bot, target, &requested, |_| {
            Some(caps.clone())
        })
    };
    let a = model("a", 7, &["read", "search", "write", "skill-v1"]);
    let b = model("b", 7, &["search"]);
    let narrowed = model("a", 8, &["read"]);
    let full = preview(&route(&a), &a).unwrap();
    assert_eq!(full.allowed, ["search", "read"]);
    assert_eq!(full.outside_role, ["write", "skill-v1"]);
    assert!(full.unsupported.is_empty());
    assert_eq!(preview(&route(&b), &b).unwrap().allowed, ["search"]);
    assert_eq!(
        preview(&route(&a), &narrowed).unwrap_err().code,
        code::REVISION_MISMATCH
    );
    let limited = preview(&route(&narrowed), &narrowed).unwrap();
    assert_eq!(limited.allowed, ["read"]);
    assert_eq!(limited.unsupported, ["search"]);
    assert_eq!(limited.capability_revision, 8);
    assert_eq!(limited.config, saved.config);
    assert_eq!(db.total_changes(), before);

    let edited = domain
        .save_bot(
            db,
            &actor,
            NOW,
            &save("edit", Some(&saved.bot), "restricted"),
        )
        .unwrap();
    let mut wrong_config = edited.bot.clone();
    wrong_config.config_version = saved.config.version;
    let check = |pin| {
        domain.bot_capabilities(db, &actor, NOW, pin, &route(&a), &requested, |_| {
            Some(a.clone())
        })
    };
    assert_eq!(
        check(&wrong_config).unwrap_err().code,
        code::REVISION_MISMATCH
    );
    let revised = check(&edited.bot).unwrap();
    assert_eq!(revised.allowed, ["read"]);
    assert_eq!(revised.outside_role, ["search", "write", "skill-v1"]);
    assert_eq!(revised.config, edited.config);
}

#[test]
fn stale_ambiguous_or_invisible_model_evidence_never_selects_tools() {
    let connection = Connection::open_in_memory().unwrap();
    let db = &connection;
    let facts = Facts::default();
    let domain = CoordinationDomain::new(&facts);
    let actor = ActorContext::user("owner");
    let bot = domain
        .save_bot(db, &actor, NOW, &save("new", None, "review"))
        .unwrap()
        .bot;
    let caps = model("a", 1, &["read"]);
    let target = route(&caps);
    let before = db.total_changes();
    let query = |current| {
        domain.bot_capabilities(db, &actor, NOW, &bot, &target, &["read".into()], |_| {
            current
        })
    };
    assert_eq!(query(None).unwrap_err().code, code::CAPABILITY_MISSING);
    for changed in [
        HarnessCapabilities {
            harness_id: "b".into(),
            ..caps.clone()
        },
        HarnessCapabilities {
            scope_id: "another".into(),
            ..caps.clone()
        },
        HarnessCapabilities {
            model_ids: vec!["other".into()],
            ..caps.clone()
        },
        HarnessCapabilities {
            model_ids: vec!["common-name".into(), "other".into()],
            ..caps.clone()
        },
        HarnessCapabilities {
            complete: false,
            ..caps.clone()
        },
        HarnessCapabilities {
            evidence_id: String::new(),
            ..caps.clone()
        },
        HarnessCapabilities {
            observed_at: "2026-12-26T10:01:00Z".into(),
            ..caps.clone()
        },
        HarnessCapabilities {
            expires_at: NOW.into(),
            ..caps.clone()
        },
    ] {
        assert!(query(Some(changed)).is_err());
    }
    let mut hidden = target.clone();
    hidden.scope_id = "secret".into();
    let err = domain
        .bot_capabilities(db, &actor, NOW, &bot, &hidden, &[], |_| {
            panic!("无权时不能读取环境")
        })
        .unwrap_err();
    assert_eq!(err.code, code::NOT_PERMITTED);
    assert_eq!(db.total_changes(), before);
}

#[test]
fn disabled_and_reenabled_bot_rejects_an_old_selection_before_catalog_lookup() {
    let connection = Connection::open_in_memory().unwrap();
    let db = &connection;
    let facts = Facts::default();
    let domain = CoordinationDomain::new(&facts);
    let actor = ActorContext::user("owner");
    let first = domain
        .save_bot(db, &actor, NOW, &save("new", None, "review"))
        .unwrap()
        .bot;
    let caps = model("a", 1, &["read"]);
    let target = route(&caps);
    let mut current = first.clone();
    for (state, code) in [
        (BOT_DISABLED, code::NOT_PERMITTED),
        (BOT_ENABLED, code::REVISION_MISMATCH),
    ] {
        current = domain
            .change_bot_state(
                db,
                &actor,
                NOW,
                &ChangeBotState {
                    request_id: state.into(),
                    bot_id: current.id.clone(),
                    expected_revision: current.revision,
                    state: state.into(),
                    impact_ref: None,
                },
            )
            .unwrap()
            .bot;
        let err = domain
            .bot_capabilities(db, &actor, NOW, &first, &target, &["read".into()], |_| {
                panic!("旧选择不能读取环境")
            })
            .unwrap_err();
        assert_eq!(err.code, code);
    }
    assert_eq!(first.config_version, current.config_version);
    let fresh = domain
        .bot_capabilities(db, &actor, NOW, &current, &target, &["read".into()], |_| {
            Some(caps)
        })
        .unwrap();
    assert_eq!(fresh.allowed, ["read"]);
}
