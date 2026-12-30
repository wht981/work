//! B1-only entry on candidate commits. No substitute copying on the baseline.
use crate::{fixture::*, memory::remember, support::Lab};
use handoff::api::coordination::SaveBot;

#[test]
fn copy_only_readable_configuration() {
    let mut l = Lab::new();
    let b = l
        .core
        .compose_save_bot(
            &l.s,
            &l.inputs,
            NOW,
            &SaveBot {
                request_id: "initial".into(),
                name: "peer".into(),
                bot_id: None,
                expected_revision: 0,
                config_ref: "review".into(),
            },
        )
        .unwrap()
        .bot;
    let edited = l.config("edit", Some(&b), "explain").unwrap().bot;
    let (_, mem, _) = remember(&mut l, &edited);
    let t = l.prepare(Some(&edited));
    l.grant(&t);
    let copy = |s| {
        l.core
            .compose_copy_bot(s, &l.inputs, NOW, (&b.id, 2), "copy", "peer")
    };
    let result = copy(&l.s).unwrap();
    assert_ne!(result.bot.id, b.id);
    assert_eq!(result.bot.config_version, 1);
    assert_eq!(result.config.bot_id, result.bot.id);
    assert_eq!(result.config.version, 1);
    assert_eq!(result.config.duty, "explain");
    assert_eq!(copy(&l.s).unwrap().bot, result.bot);
    assert!(copy(&l.s.clone().without_permission("read")).is_err());
    let mut l = l.reopen();
    assert!(l.view(&result.bot, "memory", NOW).memories.is_empty());
    assert_eq!(l.view(&b, "memory", NOW).memories, [mem]);
    let next = l.prepare(Some(&result.bot));
    l.blocked(&next);
    assert_eq!(l.db.count("SELECT count(*) FROM dispatch_grant"), 1);
    l.quiet();
}
