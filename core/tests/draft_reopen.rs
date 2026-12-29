//! #233 · Two Core connections to one temporary profile. Only the external ports are synthetic.
use handoff::api::{
    chat::{Checkpoint, CreateChat, Draft, ReadChat, RelocateCheckpoint, SaveCheckpoint},
    code,
    files::RegisterMaterial,
};
use records::{
    chat::{ChatAuth, ReadChatResult, RestoreView, SaveCheckpointResult},
    compose::{ComposedChat, SessionPrincipal},
    dispatch::*,
    materials::{RegisterOutcome, SelectionPort, SelectionSnapshot},
    Core,
};
use std::{fs, path::PathBuf};

const NOW: i64 = 1_798_156_800;
type Chat<'a> = ComposedChat<'a, (), ()>;

struct Profile(PathBuf);

impl Profile {
    fn new(case: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("work-w1-{case}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn open(&self) -> Core {
        Core::open(&self.0.join("draft.sqlite")).unwrap()
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn session() -> SessionPrincipal {
    SessionPrincipal::for_user(
        "owner",
        "source",
        "account",
        "profile",
        "archive",
        "local",
        &["read", "write", "external_read", "execute"],
    )
}

#[derive(Default, Debug, PartialEq)]
struct Outbound {
    acquire: usize,
    start: usize,
    send: usize,
}

impl ExecutionPort for Outbound {
    fn acquire(&mut self, req: &AcquireRequest) -> Option<Lease> {
        self.acquire += 1;
        Some(Lease {
            id: "lease".into(),
            source_id: req.source_id.clone(),
            account_id: req.account_id.clone(),
            profile_id: req.profile_id.clone(),
            route_id: req.route_ref.clone(),
            generation: req.generation,
        })
    }
    fn start(&mut self, _: &Lease, _: &StartRequest) -> StartAck {
        self.start += 1;
        StartAck::Started
    }
    fn send(&mut self, _: &Lease, _: &SendRequest) -> SendAck {
        self.send += 1;
        SendAck::Unknown
    }
    fn release(&mut self, _: &Lease) {}
    fn answer_approval(&mut self, _: &ApprovalAnswerRequest) -> AnswerAck {
        panic!("unexpected approval")
    }
    fn stop(&mut self, _: &StopRequest) -> StopAck {
        panic!("unexpected stop")
    }
    fn return_result(&mut self, _: &ToolReturnRequest) -> ReturnAck {
        panic!("unexpected tool return")
    }
}

struct Lookups(usize);

impl ReconcilePort for Lookups {
    fn supports_reconcile(&self, _: &ReconcileRequest) -> bool {
        true
    }
    fn lookup(&mut self, _: &ReconcileRequest) -> Option<ReceiptObservation> {
        self.0 += 1;
        None
    }
    fn supports_return(&self, _: &ReturnReconcileRequest) -> bool {
        true
    }
    fn lookup_return(&mut self, _: &ReturnReconcileRequest) -> Option<ReturnProof> {
        self.0 += 1;
        None
    }
}

fn local<T>(core: &Core, run: impl FnOnce(&mut Chat<'_>, &ChatAuth) -> T) -> T {
    let user = session();
    let mut outbound = Outbound::default();
    let mut lookups = Lookups(0);
    let result = core.with_chat(&user, NOW, Some(&mut outbound), Some(&mut lookups), |c| {
        run(c, &user.chat_auth())
    });
    assert_eq!(lookups.0, 0);
    assert_eq!(outbound, Outbound::default());
    result
}

fn create(c: &mut Chat<'_>, auth: &ChatAuth, name: &str) -> String {
    c.create_chat(
        auth,
        &CreateChat {
            request_id: format!("create-{name}"),
            title: name.into(),
            source_chat_id: None,
            expected_revision: None,
            cutoff_message_id: None,
            cutoff_revision: None,
            reference_ids: vec![],
        },
    )
    .unwrap()
    .chat
    .id
}

fn save(id: &str, draft: &Draft, text: &str) -> SaveCheckpoint {
    SaveCheckpoint {
        request_id: id.into(),
        chat_id: draft.chat_id.clone(),
        draft_id: draft.id.clone(),
        expected_revision: draft.revision,
        text: text.into(),
        reference_ids: vec!["ref-b".into(), "ref-a".into()],
        anchor: text.encode_utf16().count() as i64,
        focus: 1,
        scroll_top: 63.25,
        focus_area: "draft".into(),
        material_id: None,
        material_version_id: None,
        position_id: None,
    }
}

fn read(chat: &str, view: &str) -> ReadChat {
    ReadChat {
        view: view.into(),
        chat_id: Some(chat.into()),
        checkpoint_id: None,
        message_id: None,
        cursor_id: None,
        limit: None,
        route_id: None,
        options_id: None,
        bot_id: None,
        bot_config_version: None,
        location_id: None,
    }
}

fn points(c: &Chat<'_>, auth: &ChatAuth, chat: &str) -> Vec<Checkpoint> {
    match c.read_chat(auth, &read(chat, "checkpoints")).unwrap() {
        ReadChatResult::Checkpoints(points) => points,
        other => panic!("unexpected {other:?}"),
    }
}

fn restore(c: &Chat<'_>, auth: &ChatAuth, point: &Checkpoint) -> RestoreView {
    let req = ReadChat {
        checkpoint_id: Some(point.id.clone()),
        ..read(&point.chat_id, "restore")
    };
    match c.read_chat(auth, &req).unwrap() {
        ReadChatResult::Restore(view) => *view,
        other => panic!("unexpected {other:?}"),
    }
}

fn assert_current(c: &mut Chat<'_>, auth: &ChatAuth, saved: &SaveCheckpointResult) {
    let draft = c.open_draft(auth, &saved.draft.chat_id).unwrap();
    assert_eq!(draft, saved.draft);
    let point = points(c, auth, &draft.chat_id).pop().unwrap();
    assert_eq!(point, saved.checkpoint);
    assert_eq!(point.draft_id, draft.id);
    assert_eq!(point.draft_revision, draft.revision);
    let view = restore(c, auth, &point);
    assert_eq!(view.mode, "restore");
    assert_eq!(view.checkpoint, point);
    assert_eq!(view.text, draft.text);
    assert_eq!(view.reference_ids, draft.reference_ids);
    assert_eq!((view.anchor, view.focus), (point.anchor, point.focus));
    assert_eq!(view.scroll_top, point.scroll_top);
    assert_eq!(view.focus_area, point.focus_area);
    assert_eq!(view.position_id, point.position_id);
    assert_eq!(view.notice, None);
}

#[test]
fn w1_s01_normal() {
    let profile = Profile::new("reopen");
    let (a, b, req, events) = local(&profile.open(), |c, auth| {
        let chat_a = create(c, auth, "A");
        let chat_b = create(c, auth, "B");
        let draft = c.open_draft(auth, &chat_a).unwrap();
        let req = save("a1", &draft, "甲🪴\ne\u{301}乙");
        let a = c.save_checkpoint(auth, &req).unwrap();
        assert_eq!(a.draft.revision, 1);
        assert_eq!(a.draft.text, req.text);
        assert_eq!(a.draft.reference_ids, ["ref-b", "ref-a"]);
        assert_eq!((a.checkpoint.anchor, a.checkpoint.focus), (7, 1));
        assert_eq!(a.checkpoint.scroll_top, 63.25);
        assert_eq!(a.checkpoint.focus_area, "draft");
        let other = c.open_draft(auth, &chat_b).unwrap();
        assert_ne!(draft.id, other.id);
        assert_eq!(other.revision, 0);
        assert!(other.text.is_empty());
        let b = c
            .save_checkpoint(auth, &save("b1", &other, "乙稿"))
            .unwrap();
        let events = c.events(0).unwrap();
        assert_eq!(events.len(), 4);
        (a, b, req, events)
    });
    local(&profile.open(), |c, auth| {
        assert_current(c, auth, &a);
        assert_current(c, auth, &b);
        assert_eq!(c.save_checkpoint(auth, &req).unwrap(), a);
        let wrong = ReadChat {
            checkpoint_id: Some(a.checkpoint.id),
            ..read(&b.draft.chat_id, "restore")
        };
        assert_eq!(
            c.read_chat(auth, &wrong).unwrap_err().code,
            code::TARGET_MISMATCH
        );
        assert_eq!(c.events(0).unwrap(), events);
    });
}

struct Selection(i64);

impl SelectionPort for Selection {
    fn resolve(&self, _: &str, id: &str) -> Option<SelectionSnapshot> {
        Some(SelectionSnapshot {
            selection_id: id.into(),
            origin_id: "paper".into(),
            account_id: session().account_id().into(),
            root_id: "root".into(),
            host_id: None,
            object_id: "document".into(),
            content_id: format!("content-{}", self.0),
            kind: "text".into(),
            content: Some(format!("第 {} 版", self.0)),
            seq: self.0,
            observed_at: "2026-12-25T00:00:00Z".into(),
        })
    }
}

fn register(core: &Core, seq: i64) -> RegisterOutcome {
    core.compose_materials_register_material(
        &session(),
        NOW,
        &RegisterMaterial {
            request_id: format!("register-{seq}"),
            selection_id: format!("selection-{seq}"),
            source_id: None,
            expected_revision: None,
        },
        &Selection(seq),
    )
    .unwrap()
}

fn on_paper(c: &mut Chat<'_>, auth: &ChatAuth, paper: &RegisterOutcome) -> SaveCheckpoint {
    let id = create(c, auth, "A");
    let draft = c.open_draft(auth, &id).unwrap();
    SaveCheckpoint {
        focus_area: "material".into(),
        material_id: Some(paper.material.id.clone()),
        material_version_id: Some(paper.version.id.clone()),
        position_id: Some("p1".into()),
        ..save("first", &draft, "甲🪴乙")
    }
}

fn relocate(point: &Checkpoint, revision: i64, paper: &RegisterOutcome) -> RelocateCheckpoint {
    RelocateCheckpoint {
        request_id: "move".into(),
        chat_id: point.chat_id.clone(),
        checkpoint_id: point.id.clone(),
        expected_revision: revision,
        material_id: paper.material.id.clone(),
        material_version_id: paper.version.id.clone(),
        position_id: "confirmed".into(),
    }
}

#[test]
fn w1_s01_reject() {
    let profile = Profile::new("conflict");
    let new = profile.open();
    let old = profile.open();
    let paper = register(&new, 1);
    let first = local(&new, |c, auth| on_paper(c, auth, &paper));
    let before = local(&new, |c, auth| c.save_checkpoint(auth, &first).unwrap());
    let base = local(&old, |c, auth| c.open_draft(auth, &first.chat_id).unwrap());
    assert_eq!(base, before.draft);
    let winner = local(&new, |c, auth| {
        let current = c.open_draft(auth, &first.chat_id).unwrap();
        assert_eq!(current, base);
        c.save_checkpoint(auth, &save("new", &current, "新🪴稿"))
            .unwrap()
    });
    let events = local(&new, |c, _| c.events(0).unwrap());
    assert_eq!(winner.draft.revision, 2);
    assert_eq!(events.len(), 3);
    let conflict = local(&old, |c, auth| {
        let stale = save("old", &base, "另一窗口的未存草稿");
        let error = c.save_checkpoint(auth, &stale).unwrap_err();
        assert_eq!(error.code, code::REVISION_MISMATCH);
        // A current expectedRevision cannot make a historic checkpoint current.
        let req = relocate(&before.checkpoint, winner.draft.revision, &paper);
        assert_eq!(
            c.relocate_checkpoint(auth, &req).unwrap_err().code,
            code::REVISION_MISMATCH
        );
        let preview = restore(c, auth, &before.checkpoint);
        assert_eq!(preview.mode, "preview");
        assert_eq!(preview.text, first.text);
        // Replaying an acknowledged save returns its original result, never reapplies it.
        assert_eq!(c.save_checkpoint(auth, &first).unwrap(), before);
        for (anchor, focus) in [(5, 1), (4, 5), (-1, 1), (4, -1), (2, 1), (4, 2)] {
            let bad = SaveCheckpoint {
                anchor,
                focus,
                ..save("invalid", &winner.draft, "甲🪴乙")
            };
            assert_eq!(
                c.save_checkpoint(auth, &bad).unwrap_err().code,
                code::INVALID
            );
        }
        assert_eq!(c.events(0).unwrap(), events);
        assert_current(c, auth, &winner);
        error
    });
    drop((old, new));
    local(&profile.open(), |c, auth| {
        assert_current(c, auth, &winner);
        assert_eq!(
            points(c, auth, &first.chat_id),
            [before.checkpoint, winner.checkpoint.clone()]
        );
        assert_eq!(c.events(0).unwrap(), events);
    });
    assert!(
        conflict.reason.contains(&winner.draft.revision.to_string()),
        "{conflict:?}"
    );
    assert!(!conflict.reason.contains(&winner.draft.text));
}

#[test]
fn relocation_rechecks_version_even_when_history_remains_readable() {
    let profile = Profile::new("relocate");
    let core = profile.open();
    let paper = register(&core, 1);
    let initial = local(&core, |c, auth| {
        let req = on_paper(c, auth, &paper);
        let blank = SaveCheckpoint {
            position_id: Some("  ".into()),
            ..req.clone()
        };
        assert_eq!(
            c.save_checkpoint(auth, &blank).unwrap_err().code,
            code::INVALID
        );
        c.save_checkpoint(auth, &req).unwrap()
    });
    let point = &initial.checkpoint;
    let shown = register(&core, 2);
    let pending = relocate(point, 1, &shown);
    let changed = register(&core, 3);
    assert_eq!(changed.material.id, shown.material.id);
    assert_ne!(changed.version.id, shown.version.id);
    let moved = local(&core, |c, auth| {
        let view = restore(c, auth, point);
        assert_eq!(view.mode, "relocate");
        assert_eq!(view.position_id, None);
        assert_eq!(view.text, initial.draft.text);
        let events = c.events(0).unwrap();
        assert_eq!(
            c.relocate_checkpoint(auth, &pending).unwrap_err().code,
            code::REVISION_MISMATCH
        );
        assert_eq!(c.events(0).unwrap(), events);
        assert_eq!(c.open_draft(auth, &point.chat_id).unwrap(), initial.draft);
        let req = relocate(point, 1, &changed);
        let saved = c.relocate_checkpoint(auth, &req).unwrap();
        assert_eq!(saved, c.relocate_checkpoint(auth, &req).unwrap());
        assert_eq!(saved.draft.revision, 2);
        assert_eq!(saved.draft.text, initial.draft.text);
        assert_eq!(saved.draft.reference_ids, initial.draft.reference_ids);
        assert_eq!(saved.checkpoint.anchor, point.anchor);
        assert_eq!(saved.checkpoint.focus, point.focus);
        assert_eq!(saved.checkpoint.position_id.as_deref(), Some("confirmed"));
        assert_eq!(
            saved.checkpoint.material_version_id,
            Some(changed.version.id)
        );
        assert_eq!(c.events(0).unwrap().len(), events.len() + 1);
        saved
    });
    drop(core);
    local(&profile.open(), |c, auth| {
        assert_current(c, auth, &moved);
        assert_eq!(
            points(c, auth, &point.chat_id),
            [point.clone(), moved.checkpoint]
        );
    });
}

#[test]
fn simultaneous_initial_saves_commit_one_revision_and_one_event() {
    let profile = Profile::new("race");
    let left = profile.open();
    let right = profile.open();
    let id = local(&left, |c, auth| create(c, auth, "A"));
    let barrier = std::sync::Barrier::new(2);
    let race = |core: Core, text: &str| {
        barrier.wait();
        let opened = local(&core, |c, auth| c.open_draft(auth, &id));
        // Both opens must finish before either connection saves.
        barrier.wait();
        let draft = opened.unwrap();
        let result = local(&core, |c, auth| {
            c.save_checkpoint(auth, &save(text, &draft, text))
        });
        (draft, result)
    };
    let ((first, a), (second, b)) = std::thread::scope(|scope| {
        let a = scope.spawn(|| race(left, "左稿"));
        let b = race(right, "右稿");
        (a.join().unwrap(), b)
    });
    assert_eq!(first, second);
    assert_eq!(first.revision, 0);
    let (saved, error) = match (a, b) {
        (Ok(saved), Err(error)) | (Err(error), Ok(saved)) => (saved, error),
        result => panic!("expected one winner, got {result:?}"),
    };
    assert_eq!(error.code, code::REVISION_MISMATCH);
    assert_eq!(saved.draft.revision, 1);
    local(&profile.open(), |c, auth| {
        assert_current(c, auth, &saved);
        assert_eq!(points(c, auth, &id).len(), 1);
        let events = c.events(0).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].kind, "CheckpointSaved");
        assert_eq!(events[1].checkpoint_id.as_ref(), Some(&saved.checkpoint.id));
        assert_eq!(events[1].draft_revision, Some(1));
    });
}

#[test]
fn failed_request_record_rolls_back_draft_checkpoint_and_event() {
    let profile = Profile::new("rollback");
    let (initial, req, events) = local(&profile.open(), |c, auth| {
        let id = create(c, auth, "A");
        let draft = c.open_draft(auth, &id).unwrap();
        let initial = c
            .save_checkpoint(auth, &save("first", &draft, "旧稿"))
            .unwrap();
        let req = save("next", &initial.draft, "新稿");
        (initial, req, c.events(0).unwrap())
    });
    // Fail only the last write in the transaction, after the event was inserted.
    let fault = rusqlite::Connection::open(profile.0.join("draft.sqlite")).unwrap();
    fault
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON chat_requests
        BEGIN SELECT RAISE(ABORT, 'injected request failure'); END;",
        )
        .unwrap();
    let error = local(&profile.open(), |c, auth| {
        c.save_checkpoint(auth, &req).unwrap_err()
    });
    assert_eq!(error.code, code::TEMPORARILY_UNAVAILABLE);
    assert!(error.reason.contains("injected request failure"));
    fault.execute_batch("DROP TRIGGER refuse").unwrap();
    drop(fault);
    local(&profile.open(), |c, auth| {
        assert_current(c, auth, &initial);
        assert_eq!(points(c, auth, &req.chat_id).len(), 1);
        assert_eq!(c.events(0).unwrap(), events);
        assert_eq!(c.save_checkpoint(auth, &req).unwrap().draft.revision, 2);
        assert_eq!(c.events(0).unwrap().len(), events.len() + 1);
    });
}
