use crate::{fixture::*, memory::remember, support::Lab};

#[test]
fn b8_c01_copy_only_readable_configuration() {
    let mut l = Lab::new();
    let b = l.bot();
    let edited = l.config("edit", Some(&b), "explain").unwrap().bot;
    let (_, mem, _) = remember(&mut l, &edited);
    let t = l.prepare(Some(&edited));
    l.grant(&t);
    let copy = |s: &records::compose::SessionPrincipal| {
        l.core
            .compose_copy_bot(s, &l.inputs, NOW, (&b.id, 2), "copy", "peer")
    };
    assert!(copy(&l.s.clone().with_grant_expiry(1, CLOCK)).is_err());
    assert!(copy(&l.s.clone().with_grant_expiry(0, CLOCK + 60)).is_err());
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
