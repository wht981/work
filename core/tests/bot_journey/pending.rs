//! Observe consumption separately from the execution port.
use crate::{fixture::*, memory::remember, support::Lab};
use std::cell::Cell;

#[test]
fn b8_c07_memory_consumption_requires_current_selection_and_source() {
    for change in [
        "none",
        "withdraw",
        "switch",
        "deny",
        "expire",
        "grant-expired",
        "renewed",
    ] {
        let mut l = Lab::new();
        let b = l.bot();
        let (_, mem, revoke) = remember(&mut l, &b);
        let (route, _) = l.choose(Some(&b));
        let pending = l
            .core
            .compose_preview_bot_memory(
                &l.s,
                &l.inputs,
                NOW,
                &l.chat.id,
                &mem.id,
                revoke.expected_revision,
            )
            .unwrap();
        assert!(pending.memory().content_ref.is_none());
        assert_eq!(pending.target().route_id, route.id);
        if change == "withdraw" {
            l.core
                .compose_materials_revoke_source(&l.s, CLOCK, &revoke)
                .unwrap();
        }
        if change == "switch" {
            let other = l.config("another", None, "review").unwrap().bot;
            l.choose(Some(&other));
        }
        let l = l.reopen();
        let session = match change {
            "grant-expired" => l.s.clone().with_grant_expiry(1, CLOCK),
            "renewed" => l.s.clone().with_grant_expiry(2, CLOCK + 60),
            _ => l.s.clone(),
        };
        let calls = Cell::new(0);
        let result = l.core.compose_with_bot_memory(
            &session,
            &l.inputs,
            if change == "expire" { EXP } else { NOW },
            pending,
            |p| {
                assert!(!matches!(change, "grant-expired" | "renewed"));
                change != "deny"
                    && p.memory().id == mem.id
                    && p.source_revision() == revoke.expected_revision
                    && p.target().bot_id.as_ref() == Some(&b.id)
                    && p.target().bot_config_version == Some(b.config_version)
                    && p.target().route_id == route.id
            },
            |content| {
                calls.set(calls.get() + 1);
                assert_eq!(Some(content), mem.content_ref.as_deref());
            },
        );
        assert_eq!(
            calls.get(),
            usize::from(change == "none"),
            "{change}: {result:?}"
        );
        assert_eq!(result.is_ok(), change == "none", "{change}");
        l.quiet();
    }
}
