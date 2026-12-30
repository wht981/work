//! B1 exercises the trusted Core only, with a separate file per case.
#[path = "bot_config/fixture.rs"]
mod fixture;

use fixture::{Calls, Fixture};
use handoff::api::code;
use handoff::api::coordination::{Bot, BotConfig, ReadCoordination, SaveBot};
use records::compose::{CoordFactsAdapter, CoordHostInputs, SessionPrincipal};
use records::coordination::{BotConfigDraft, BotSaveResult, CoordinationDomain};
use records::Core;
use std::sync::Barrier;

const NOW: &str = "2026-12-30T00:00:00Z";

fn user(id: &str, permissions: &[&str]) -> SessionPrincipal {
    SessionPrincipal::for_user(
        id,
        "local",
        "account",
        "profile",
        "archive",
        "scope",
        permissions,
    )
}

fn owner() -> SessionPrincipal {
    user("owner", &["read", "write"])
}

fn drafts() -> CoordHostInputs {
    let mut inputs = CoordHostInputs::default();
    for (key, duty) in [
        ("review", "复核事实"),
        ("edit", "核对版本"),
        ("other", "整理材料"),
    ] {
        inputs.config_drafts.insert(
            key.into(),
            BotConfigDraft {
                duty: duty.into(),
                skill_refs: vec!["check-v1".into()],
                tools: vec!["read".into()],
                harness_id: None,
                model_ref: None,
            },
        );
    }
    inputs
}

fn request(key: &str, current: Option<&Bot>) -> SaveBot {
    SaveBot {
        request_id: key.into(),
        bot_id: current.map(|b| b.id.clone()),
        expected_revision: current.map_or(0, |b| b.revision),
        name: "核对员".into(),
        config_ref: key.into(),
    }
}

fn history(core: &Core<Calls, Calls>, who: &SessionPrincipal, bot: &Bot, versions: &[BotConfig]) {
    let view = core
        .compose_read_coordination(
            who,
            &CoordHostInputs::default(),
            NOW,
            &ReadCoordination {
                scope_ref: "scope".into(),
                view: "config".into(),
                target_ref: Some(bot.id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    assert_eq!(view.bots, [bot.clone()]);
    assert_eq!(view.configs, versions);
}

fn assert_copy(copy: &BotSaveResult, source: &BotConfig, owner: &str) {
    assert!(!copy.replayed);
    assert_ne!(copy.bot.id, source.bot_id);
    assert_eq!(copy.bot.owner_id, owner);
    assert_eq!((copy.bot.revision, copy.bot.config_version), (1, 1));
    assert_eq!(
        copy.config,
        BotConfig {
            bot_id: copy.bot.id.clone(),
            version: 1,
            ..source.clone()
        }
    );
}

#[test]
fn b1_c01_normal() {
    let db = Fixture::new("normal");
    let who = owner();
    let core = db.open();
    let first = core
        .compose_save_bot(&who, &drafts(), NOW, &request("review", None))
        .unwrap();
    assert_eq!(first.bot.owner_id, "owner");
    assert_eq!(first.config.duty, "复核事实");
    assert_eq!(first.config.version, 1);
    let second = core
        .compose_save_bot(&who, &drafts(), NOW, &request("edit", Some(&first.bot)))
        .unwrap();
    let id = &first.bot.id;
    assert_eq!(&second.bot.id, id);
    assert_eq!(second.config.duty, "核对版本");
    assert_eq!(
        (
            second.bot.revision,
            second.bot.config_version,
            second.config.version
        ),
        (2, 2, 2)
    );
    drop(core);

    let history_before = [first.config, second.config];
    let core = db.open();
    history(&core, &who, &second.bot, &history_before);
    let inputs = CoordHostInputs::default();
    let copy = core
        .compose_copy_bot(&who, &inputs, NOW, (id, 2), "copy", "核对员")
        .unwrap();
    assert_copy(&copy, &history_before[1], "owner");
    let old = core
        .compose_copy_bot(&who, &inputs, NOW, (id, 1), "old", "旧职责")
        .unwrap();
    assert_copy(&old, &history_before[0], "owner");
    drop(core);

    let core = db.open();
    let replay = core
        .compose_copy_bot(&who, &inputs, NOW, (id, 2), "copy", "核对员")
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.bot, copy.bot);
    assert_eq!(replay.config, copy.config);
    history(&core, &who, &copy.bot, &[copy.config]);
    history(&core, &who, &old.bot, &[old.config]);
    history(&core, &who, &second.bot, &history_before);
    db.check(&[(id, 1), (id, 2), (&copy.bot.id, 1), (&old.bot.id, 1)]);
}

fn race(db: &Fixture, bot: &Bot) -> BotSaveResult {
    let start = Barrier::new(2);
    let outcomes = std::thread::scope(|scope| {
        let start = &start;
        let workers = ["edit", "other"].map(|key| {
            let core = db.open();
            scope.spawn(move || {
                let req = request(key, Some(bot));
                start.wait();
                core.compose_save_bot(&owner(), &drafts(), NOW, &req)
            })
        });
        workers.map(|worker| worker.join().unwrap())
    });
    let (winner, loser) = match outcomes {
        [Ok(win), Err(err)] | [Err(err), Ok(win)] => (win, err),
        other => panic!("expected exactly one winner: {other:?}"),
    };
    assert_eq!(loser.code, code::REVISION_MISMATCH);
    assert_eq!(winner.bot.id, bot.id);
    assert_eq!((winner.bot.revision, winner.config.version), (2, 2));
    winner
}

#[test]
fn b1_c01_reject() {
    let db = Fixture::new("reject");
    let mut inputs = drafts();
    let mut req = request("review", None);
    // Opaque host-only handle. A copy must not carry it or consult its draft.
    req.config_ref = "credential-marker".into();
    let draft = inputs.config_drafts.remove("review").unwrap();
    inputs.config_drafts.insert(req.config_ref.clone(), draft);
    let first = db
        .open()
        .compose_save_bot(&owner(), &inputs, NOW, &req)
        .unwrap();
    let id = &first.bot.id;
    db.seed_private_state(id);
    let winner = race(&db, &first.bot);
    let core = db.open();
    let reader = user("reader", &["read", "write"]);
    let unauthorized = request("other", Some(&winner.bot));
    assert_eq!(
        core.compose_save_bot(&reader, &inputs, NOW, &unauthorized)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    for permissions in [["read"], ["write"]] {
        let denied = user("reader", &permissions);
        assert_eq!(
            core.compose_copy_bot(&denied, &inputs, NOW, (id, 1), "denied", "副本")
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
    }
    assert_eq!(
        core.compose_copy_bot(&reader, &inputs, NOW, ("missing", 1), "missing", "副本")
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    assert_eq!(
        core.compose_copy_bot(&reader, &inputs, NOW, (id, 3), "future", "副本")
            .unwrap_err()
            .code,
        code::REVISION_MISMATCH
    );
    db.check(&[(id, 1), (id, 2)]);

    inputs.config_drafts.clear();
    let copy = core
        .compose_copy_bot(&reader, &inputs, NOW, (id, 1), "copy", "副本")
        .unwrap();
    assert_copy(&copy, &first.config, "reader");
    assert_eq!(
        core.compose_copy_bot(&reader, &inputs, NOW, (id, 2), "copy", "副本")
            .unwrap_err()
            .code,
        code::REQUEST_MISMATCH
    );
    drop(core);

    let reopened = db.open();
    history(&reopened, &reader, &copy.bot, &[copy.config]);
    history(
        &reopened,
        &owner(),
        &winner.bot,
        &[first.config, winner.config],
    );
    db.check_private_state(id);
    db.check(&[(id, 1), (id, 2), (&copy.bot.id, 1)]);
}

#[test]
fn deleted_source_cannot_be_copied_or_replayed() {
    use handoff::api::coordination::ChangeBotState;
    use records::coordination::ImpactView;
    let db = Fixture::new("deleted");
    let core = db.open();
    let who = owner();
    let inputs = drafts();
    let req = request("review", None);
    let source = core.compose_save_bot(&who, &inputs, NOW, &req).unwrap();
    let id = &source.bot.id;
    let copy = core
        .compose_copy_bot(&who, &inputs, NOW, (id, 1), "copy", "副本")
        .unwrap();
    let mut change = ChangeBotState {
        request_id: "pause".into(),
        bot_id: id.clone(),
        expected_revision: source.bot.revision,
        state: "disabled".into(),
        impact_ref: None,
    };
    let paused = core
        .compose_change_bot_state(&who, &inputs, NOW, &change)
        .unwrap();
    let view = core
        .compose_read_coordination(
            &who,
            &inputs,
            NOW,
            &ReadCoordination {
                scope_ref: "scope".into(),
                view: "impact".into(),
                target_ref: Some(id.clone()),
                page_ref: None,
            },
        )
        .unwrap();
    let Some(ImpactView::Bot(preview)) = view.impact else {
        panic!("expected bot impact")
    };
    assert!(preview.can_delete);
    change.request_id = "delete".into();
    change.state = "deleted".into();
    change.expected_revision = paused.bot.revision;
    change.impact_ref = Some(preview.impact_ref);
    let deleted = core
        .compose_change_bot_state(&who, &inputs, NOW, &change)
        .unwrap();
    assert_eq!(deleted.bot.state, "deleted");
    drop(core);

    let core = db.open();
    for key in ["copy", "new-copy"] {
        assert_eq!(
            core.compose_copy_bot(&who, &inputs, NOW, (id, 1), key, "副本")
                .unwrap_err()
                .code,
            code::NOT_PERMITTED
        );
    }
    assert_eq!(
        core.compose_save_bot(&who, &inputs, NOW, &req)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    history(&core, &who, &copy.bot, &[copy.config]);
    db.check(&[(id, 1), (&copy.bot.id, 1), (id, 2), (id, 3)]);
}

#[test]
fn direct_domain_edit_rejects_bot_before_writing_or_replaying() {
    let db = Fixture::new("domain-edit");
    let core = db.open();
    let inputs = drafts();
    let original = core
        .compose_save_bot(&owner(), &inputs, NOW, &request("review", None))
        .unwrap();
    let agent = owner().as_bot_actor("other-bot");
    let facts = CoordFactsAdapter::for_core(&core, &agent, &inputs);
    let domain = CoordinationDomain::new(&facts);
    let connection = db.domain_connection();
    let edit = request("edit", Some(&original.bot));
    let attempt = || domain.save_bot(&connection, &agent.actor_context(), NOW, &edit);

    assert_eq!(attempt().unwrap_err().code, code::NOT_PERMITTED);
    db.check(&[(&original.bot.id, 1)]);
    let edited = core
        .compose_save_bot(&owner(), &inputs, NOW, &edit)
        .unwrap();
    assert!(!edited.replayed);
    assert_eq!(attempt().unwrap_err().code, code::NOT_PERMITTED);
    let replay = core
        .compose_save_bot(&owner(), &inputs, NOW, &edit)
        .unwrap();
    assert!(replay.replayed);
    assert_eq!(replay.config, edited.config);
    assert_eq!(connection.total_changes(), 0);
    history(
        &core,
        &owner(),
        &edited.bot,
        &[original.config, edited.config],
    );
    db.check(&[(&original.bot.id, 1), (&original.bot.id, 2)]);
}

#[test]
fn bot_actor_does_not_inherit_its_users_management_rights() {
    let db = Fixture::new("actor");
    let core = db.open();
    let inputs = drafts();
    let source = core
        .compose_save_bot(&owner(), &inputs, NOW, &request("review", None))
        .unwrap();
    let id = &source.bot.id;
    let delegate = owner().as_bot_actor("other-bot");
    let edit = request("edit", Some(&source.bot));
    assert_eq!(
        core.compose_save_bot(&delegate, &inputs, NOW, &edit)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    let pause = handoff::api::coordination::ChangeBotState {
        request_id: "pause".into(),
        bot_id: id.clone(),
        expected_revision: source.bot.revision,
        state: "disabled".into(),
        impact_ref: None,
    };
    assert_eq!(
        core.compose_change_bot_state(&delegate, &inputs, NOW, &pause)
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    assert_eq!(
        core.compose_copy_bot(&delegate, &inputs, NOW, (id, 1), "copy", "副本")
            .unwrap_err()
            .code,
        code::NOT_PERMITTED
    );
    db.check(&[(id, 1)]);
}

#[test]
fn current_management_grant_is_required_before_save_copy_or_replay() {
    const LAST: &str = "2026-12-29T23:59:59.999Z";
    let cutoff = 1_798_588_800; // 2026-12-30T00:00:00Z
    let db = Fixture::new("management-grant");
    let inputs = drafts();
    let core = db.open();
    let live = owner().with_grant_expiry(1, cutoff);
    let save = request("review", None);
    let source = core.compose_save_bot(&live, &inputs, LAST, &save).unwrap();
    let id = &source.bot.id;
    let copy = |session: &SessionPrincipal, time: &str, key: &str| {
        core.compose_copy_bot(session, &inputs, time, (id, 1), key, "副本")
    };
    let copied = copy(&live, LAST, "copy").unwrap();
    for session in [
        live,
        owner().with_grant_expiry(1, cutoff - 1),
        owner().with_grant_expiry(0, cutoff + 1),
        owner().with_grant_expiry(-1, cutoff + 1),
    ] {
        for req in [
            &save,
            &request("edit", Some(&source.bot)),
            &request("other", None),
        ] {
            assert_eq!(
                core.compose_save_bot(&session, &inputs, NOW, req)
                    .unwrap_err()
                    .code,
                code::NOT_PERMITTED
            );
        }
        for key in ["copy", "new-copy"] {
            assert_eq!(
                copy(&session, NOW, key).unwrap_err().code,
                code::NOT_PERMITTED
            );
        }
    }
    assert_eq!(copy(&owner(), NOW, "copy").unwrap().bot.id, copied.bot.id);
    db.check(&[(id, 1), (&copied.bot.id, 1)]);
}
