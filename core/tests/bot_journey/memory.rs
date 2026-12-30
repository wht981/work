use crate::{fixture::*, support::Lab};
use handoff::api::{
    coordination::*,
    files::{RegisterMaterial, RevokeSource},
};
use records::{
    coordination::MemoryDraft,
    materials::{SelectionPort, SelectionSnapshot},
};
use std::cell::Cell;

struct Selected(SelectionSnapshot, Cell<usize>);
impl SelectionPort for Selected {
    fn resolve(&self, _: &str, id: &str) -> Option<SelectionSnapshot> {
        self.1.set(self.1.get() + 1);
        assert_eq!(self.0.selection_id, id);
        Some(self.0.clone())
    }
}

pub(super) fn remember(l: &mut Lab, b: &Bot) -> (ChangeBotMemory, BotMemory, RevokeSource) {
    let selected = Selected(
        SelectionSnapshot {
            selection_id: "single".into(),
            origin_id: "source".into(),
            account_id: l.s.account_id().into(),
            root_id: "root".into(),
            host_id: Some("host".into()),
            object_id: "object".into(),
            content_id: "v1".into(),
            kind: "text".into(),
            content: Some("synthetic fragment".into()),
            seq: 1,
            observed_at: NOW.into(),
        },
        Cell::new(0),
    );
    let out = l
        .core
        .compose_materials_register_material(
            &l.s,
            CLOCK,
            &RegisterMaterial {
                request_id: "register".into(),
                selection_id: "single".into(),
                source_id: None,
                expected_revision: None,
            },
            &selected,
        )
        .unwrap();
    assert_eq!(selected.1.get(), 1);
    let source = out.source;
    l.inputs.memory_drafts.insert(
        "fragment".into(),
        MemoryDraft {
            bot_id: b.id.clone(),
            source_ref: source.id.clone(),
            scope_ref: l.s.scope().into(),
            content_ref: Some(out.version.id.clone()),
            expires_at: EXP.into(),
        },
    );
    let req = ChangeBotMemory {
        request_id: "remember".into(),
        operation: "save".into(),
        bot_id: b.id.clone(),
        memory_id: None,
        draft_ref: Some("fragment".into()),
        expected_revision: 0,
    };
    let mem = l.coord(|d, db| {
        d.change_bot_memory(db, &l.s.actor_context(), NOW, &req)
            .unwrap()
            .memory
    });
    assert_eq!(mem.content_ref.as_ref(), Some(&out.version.id));
    assert_eq!(mem.bot_id, b.id);
    assert_eq!(mem.source_ref, source.id);
    (
        req,
        mem,
        RevokeSource {
            request_id: "withdraw".into(),
            source_id: source.id,
            expected_revision: source.revision,
        },
    )
}

#[test]
fn b8_c07_normal() {
    let mut l = Lab::new();
    let b = l.bot();
    let other = l.config("other", None, "review").unwrap().bot;
    let (_, mem, _) = remember(&mut l, &b);
    let l = l.reopen();
    assert_eq!(l.view(&b, "memory", NOW).memories, [mem]);
    assert!(l.view(&other, "memory", NOW).memories.is_empty());
    assert!(l.view(&b, "memory", EXP).memories.is_empty());
    l.quiet();
}

#[test]
fn b8_c07_reject() {
    let mut l = Lab::new();
    let b = l.bot();
    let (req, mem, revoke) = remember(&mut l, &b);
    assert_eq!(l.view(&b, "memory", NOW).memories, [mem]);
    assert_eq!(
        l.coord(|d, db| d
            .populate_memory_cache(db, &l.s.actor_context(), NOW, &b.id)
            .unwrap()),
        1
    );
    let withdrawn = l
        .core
        .compose_materials_revoke_source(&l.s, CLOCK, &revoke)
        .unwrap();
    assert_eq!(withdrawn.source.state, "revoked");
    let l = l.reopen();
    assert!(l.view(&b, "memory", NOW).memories.is_empty());
    let cached = l.coord(|d, db| d.cached_memory_count(db, Some(&b.id)).unwrap());
    let exposed = l.coord(|d, db| {
        d.change_bot_memory(db, &l.s.actor_context(), NOW, &req)
            .is_ok_and(|r| r.memory.content_ref.is_some())
    });
    l.quiet();
    assert_eq!(
        (cached, exposed),
        (0, false),
        "withdrawn source survived in cache or replay"
    );
}
