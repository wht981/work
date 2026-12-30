use super::{
    fixture::*,
    ports::{Lookup, Wire},
};
use handoff::api::{
    chat::{Draft, ReadChat, RelocateCheckpoint, SaveCheckpoint},
    code,
};
use records::chat::*;

fn scene(d: &Draft, request: &str) -> SaveCheckpoint {
    SaveCheckpoint {
        request_id: request.into(),
        chat_id: d.chat_id.clone(),
        draft_id: d.id.clone(),
        expected_revision: d.revision,
        text: "甲🙂e\u{301}乙".into(),
        anchor: 5,
        focus: 1,
        scroll_top: 31.75,
        focus_area: "draft".into(),
        reference_ids: vec![],
        material_id: None,
        material_version_id: None,
        position_id: None,
    }
}

#[test]
fn w8_s01_normal() {
    let db = Scratch::new();
    let s = user("one");
    let mut wire = Wire::default();
    let mut lookup = Lookup::default();
    let core = db.open();
    let a = create(&core, &s, &mut wire, "A");
    let b = create(&core, &s, &mut wire, "B");
    let req = scene(&draft(&core, &s, &a.id), "window-a");
    let saved = core.with_chat(&s, CLOCK, Some(&mut wire), Some(&mut lookup), |chat| {
        chat.save_checkpoint(&s.chat_auth(), &req).unwrap()
    });
    let other = checkpoint(&core, &s, &b.id, "另一份稿件");
    drop(core);
    let core = db.open();
    core.with_chat(&s, CLOCK, Some(&mut wire), Some(&mut lookup), |chat| {
        let auth = s.chat_auth();
        assert_eq!(chat.open_draft(&auth, &b.id).unwrap(), other);
        assert_eq!(chat.open_draft(&auth, &a.id).unwrap(), saved.draft);
        let ReadChatResult::Checkpoints(list) =
            chat.read_chat(&auth, &read(&a.id, "checkpoints")).unwrap()
        else {
            panic!("checkpoint list")
        };
        assert_eq!(list, [saved.checkpoint.clone()]);
        let restore = ReadChat {
            checkpoint_id: Some(list[0].id.clone()),
            ..read(&a.id, "restore")
        };
        let ReadChatResult::Restore(view) = chat.read_chat(&auth, &restore).unwrap() else {
            panic!("restore")
        };
        assert_eq!(view.mode, "restore");
        assert_eq!(view.text, req.text);
        assert_eq!(view.checkpoint.draft_revision, saved.draft.revision);
        assert_eq!((view.anchor, view.focus, view.scroll_top), (5, 1, 31.75));
        assert_eq!(view.focus_area, "draft");
        assert_eq!(
            chat.read_chat(
                &auth,
                &ReadChat {
                    chat_id: Some(b.id),
                    ..restore
                }
            )
            .unwrap_err()
            .code,
            code::TARGET_MISMATCH
        );
    });
    assert_eq!(wire.counts(), [0; 4]);
    assert!(lookup.calls.is_empty());
}

#[test]
fn w8_s01_reject() {
    let db = Scratch::new();
    let s = user("one");
    let mut wire = Wire::default();
    let mut lookup = Lookup::default();
    let a = db.open();
    let b = db.open();
    let id = create(&a, &s, &mut wire, "shared").id;
    let old = draft(&b, &s, &id);
    assert_eq!(draft(&a, &s, &id), old);
    let first = a.with_chat(&s, CLOCK, Some(&mut wire), None, |chat| {
        chat.save_checkpoint(&s.chat_auth(), &scene(&old, "newer"))
            .unwrap()
    });
    let saved = checkpoint(&a, &s, &id, "不能被旧窗口覆盖");
    b.with_chat(&s, CLOCK, Some(&mut wire), Some(&mut lookup), |chat| {
        let auth = s.chat_auth();
        let before = chat.events(0).unwrap().len();
        assert_eq!(
            chat.save_checkpoint(&auth, &scene(&old, "stale"))
                .unwrap_err()
                .code,
            code::REVISION_MISMATCH
        );
        for offset in [-1, 2, 7] {
            let bad = SaveCheckpoint {
                focus: offset,
                ..scene(&saved, &format!("bad-{offset}"))
            };
            assert_eq!(
                chat.save_checkpoint(&auth, &bad).unwrap_err().code,
                code::INVALID
            );
        }
        let stale = RelocateCheckpoint {
            request_id: "relocate".into(),
            chat_id: id.clone(),
            expected_revision: saved.revision,
            checkpoint_id: first.checkpoint.id,
            material_id: "paper".into(),
            material_version_id: "v2".into(),
            position_id: "p".into(),
        };
        assert_eq!(
            chat.relocate_checkpoint(&auth, &stale).unwrap_err().code,
            code::REVISION_MISMATCH
        );
        assert_eq!(chat.events(0).unwrap().len(), before);
    });
    drop((a, b));
    assert_eq!(draft(&db.open(), &s, &id), saved);
    assert_eq!(wire.counts(), [0; 4]);
    assert!(lookup.calls.is_empty());
    stale_material();
}

// Both versions remain readable, so existence alone cannot validate a moved selection.
struct Paper(&'static str);
impl ChatHarnessPort for Paper {
    fn material(&self, id: &str) -> Option<MaterialInfo> {
        assert_eq!(id, "paper");
        Some(MaterialInfo {
            state: MaterialState::Available,
            current_version_id: Some(self.0.into()),
        })
    }
    fn material_version(&self, id: &str, version: &str) -> MaterialState {
        assert_eq!(id, "paper");
        assert!(matches!(version, "v1" | "v2" | "v3"));
        MaterialState::Available
    }
    fn now(&self) -> i64 {
        CLOCK
    }
    fn online(&self) -> bool {
        false
    }
    fn route(&self, _: &str) -> Option<RouteSnapshot> {
        panic!("route")
    }
    fn grant(&self, _: &GrantKey) -> Option<GrantState> {
        panic!("grant")
    }
    fn spend_grant(&self, _: &rusqlite::Transaction<'_>, _: &GrantKey) -> bool {
        panic!("spend")
    }
    fn read_live(&self, _: &GrantKey) -> bool {
        panic!("read")
    }
}
struct NoExecution;
impl ChatExecutionPort for NoExecution {
    fn submit(&mut self, _: &FrozenSend) -> DispatchResult {
        panic!("submit")
    }
    fn reconcile(&mut self, _: &FrozenSend, _: &str) -> Option<IncomingReceipt> {
        panic!("lookup")
    }
}

fn stale_material() {
    let db = Scratch::new();
    let s = user("reader");
    let id = create(&db.open(), &s, &mut Wire::default(), "material").id;
    let conn = rusqlite::Connection::open(&db.0).unwrap();
    let mut chat = Chat::new(&conn, Paper("v1"), NoExecution).unwrap();
    let auth = s.chat_auth();
    let d = chat.open_draft(&auth, &id).unwrap();
    let saved = chat
        .save_checkpoint(
            &auth,
            &SaveCheckpoint {
                focus_area: "material".into(),
                material_id: Some("paper".into()),
                material_version_id: Some("v1".into()),
                position_id: Some("old".into()),
                ..scene(&d, "reading")
            },
        )
        .unwrap();
    chat.harness_mut().0 = "v2";
    let confirm = RelocateCheckpoint {
        request_id: "move".into(),
        chat_id: id.clone(),
        expected_revision: saved.draft.revision,
        checkpoint_id: saved.checkpoint.id,
        material_id: "paper".into(),
        material_version_id: "v2".into(),
        position_id: "next".into(),
    };
    let before = chat.events(0).unwrap().len();
    chat.harness_mut().0 = "v3";
    assert!(
        chat.relocate_checkpoint(&auth, &confirm).is_err(),
        "stale v2 accepted after v3"
    );
    assert_eq!(chat.events(0).unwrap().len(), before);
    assert_eq!(chat.open_draft(&auth, &id).unwrap(), saved.draft);
    chat.relocate_checkpoint(
        &auth,
        &RelocateCheckpoint {
            request_id: "fresh".into(),
            material_version_id: "v3".into(),
            ..confirm
        },
    )
    .unwrap();
}
