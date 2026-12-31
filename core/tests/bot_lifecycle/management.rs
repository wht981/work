//! A session can outlive its management grant. Exercise the public Core
//! entry points, keeping a second connection open to observe committed writes.
use super::*;
use fixture::CLOCK;
use records::compose::SessionPrincipal;

const LAST_MS: &str = "2026-12-25T00:00:00.999Z";
const DEADLINE: &str = "2026-12-25T00:00:01Z";

fn denied_without_writes(
    observer: &Connection,
    owner: &SessionPrincipal,
    operation: impl Fn(&SessionPrincipal, &str) -> Result<(), handoff::api::ApiError>,
) {
    let version = || {
        observer
            .query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    let before = version();
    for (revision, expiry) in [
        (1, CLOCK + 1),
        (1, 1),
        (0, 4_000_000_000),
        (-1, 4_000_000_000),
    ] {
        let inactive = owner.clone().with_grant_expiry(revision, expiry);
        let result = operation(&inactive, DEADLINE);
        assert_eq!(
            result.unwrap_err().code,
            code::NOT_PERMITTED,
            "revision {revision}, expiry {expiry}"
        );
        assert_eq!(version(), before);
    }
}

#[test]
fn invalid_grant_cannot_issue_an_impact_preview() {
    let scratch = Scratch::new();
    let core = scratch.open();
    let observer = Connection::open(&scratch.0).unwrap();
    let session = user("management");
    let inputs = inputs();
    let bot = core
        .compose_save_bot(&session, &inputs, NOW, &save())
        .unwrap()
        .bot;
    let req = state(&bot, "pause", BOT_DISABLED, None);
    core.compose_change_bot_state(&session, &inputs, NOW, &req)
        .unwrap();
    let impact = view("impact", &bot.id);
    denied_without_writes(&observer, &session, |actor, at| {
        core.compose_read_coordination(actor, &inputs, at, &impact)
            .map(|_| ())
    });
    assert_eq!(
        scratch.count("SELECT count(*) FROM coordination_impact_preview"),
        0
    );
}

#[test]
fn pause_checks_grant_before_writing() {
    check_transition(BOT_DISABLED);
}

#[test]
fn resume_checks_grant_before_writing() {
    check_transition(BOT_ENABLED);
}

#[test]
fn rejected_delete_does_not_consume_the_preview() {
    check_transition(BOT_DELETED);
}

fn check_transition(target: &str) {
    let scratch = Scratch::new();
    let core = scratch.open();
    let observer = Connection::open(&scratch.0).unwrap();
    let owner = user("management");
    let inputs = inputs();
    let mut bot = core
        .compose_save_bot(&owner, &inputs, NOW, &save())
        .unwrap()
        .bot;
    if target != BOT_DISABLED {
        bot = core
            .compose_change_bot_state(
                &owner,
                &inputs,
                NOW,
                &state(&bot, "pause", BOT_DISABLED, None),
            )
            .unwrap()
            .bot;
    }
    let impact = (target == BOT_DELETED).then(|| {
        let session = owner.clone().with_grant_expiry(1, CLOCK + 1);
        let Some(ImpactView::Bot(preview)) = core
            .compose_read_coordination(&session, &inputs, LAST_MS, &view("impact", &bot.id))
            .unwrap()
            .impact
        else {
            panic!("expected Bot preview")
        };
        assert!(preview.can_delete);
        preview.impact_ref
    });
    let req = state(&bot, "transition", target, impact);
    let change = |session: &SessionPrincipal, now: &str| {
        core.compose_change_bot_state(session, &inputs, now, &req)
    };
    denied_without_writes(&observer, &owner, |session, at| {
        change(session, at).map(|_| ())
    });
    // A still-authorized session can use the unchanged request, including
    // the original deletion preview. A denied request cannot reserve the ID.
    let first = change(&owner, DEADLINE).unwrap();
    assert!(!first.replayed);
    assert_eq!(first.bot.state, target);
    assert_eq!(first.bot.revision, bot.revision + 1);
    denied_without_writes(&observer, &owner, |session, at| {
        change(session, at).map(|_| ())
    });
    assert!(change(&owner, DEADLINE).unwrap().replayed);
}

#[test]
fn management_grant_expires_before_same_request_replay() {
    let scratch = Scratch::new();
    let core = scratch.open();
    let observer = Connection::open(&scratch.0).unwrap();
    let session = user("management").with_grant_expiry(1, CLOCK + 1);
    let inputs = inputs();
    let bot = core
        .compose_save_bot(&session, &inputs, NOW, &save())
        .unwrap()
        .bot;
    let req = state(&bot, "pause", BOT_DISABLED, None);
    let change = |actor: &SessionPrincipal, now: &str| {
        core.compose_change_bot_state(actor, &inputs, now, &req)
    };
    assert!(!change(&session, LAST_MS).unwrap().replayed);
    assert!(change(&session, LAST_MS).unwrap().replayed);
    denied_without_writes(&observer, &session, |actor, at| {
        change(actor, at).map(|_| ())
    });
}
