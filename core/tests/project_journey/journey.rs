//! Shared local history and independent Materials checks. The named C07
//! cases go through ProjectContext in combined.rs.
use super::{
    disclosure::*,
    fixture::*,
    material_cases::{linked, Host},
};
use handoff::api::{
    chat::{Chat, Message, SaveCheckpoint},
    files::*,
    harness::{Harness, ReadHarness},
    project::Project,
};
use records::{
    chat::iso8601,
    harness::{ReadGrantInput, MODE_NEW},
    materials::*,
};

pub struct Journey {
    pub f: Case,
    pub first: Project,
    pub other: Project,
    pub r: RegisterOutcome,
    pub a: Reference,
    pub chat: Chat,
    pub msg: Message,
    pub from: String,
    pub to: String,
}
fn bind(f: &mut Case, chat: &Chat, source: &str, account: &str, now: i64) -> String {
    let env = f
        .core
        .harness_register(
            &Harness {
                id: format!("env-{source}"),
                revision: 1,
                display_name: "同名环境".into(),
                source_id: source.into(),
                account_id: account.into(),
                profile_id: "profile".into(),
                client_version: "offline".into(),
                protocol_version: "1".into(),
            },
            None,
        )
        .unwrap();
    f.core
        .harness_register_read_grant(&ReadGrantInput {
            id: format!("read-{source}"),
            source_id: source.into(),
            account_id: account.into(),
            profile_id: "profile".into(),
            expires_at: iso8601(now + 300),
        })
        .unwrap();
    let intent = f
        .core
        .harness_register_intent(&chat.id, &env.id, MODE_NEW, None, None, "local", None)
        .unwrap();
    let id = f
        .core
        .harness_bind_session(&intent, "native-local", &format!("run-{source}"), true)
        .unwrap()
        .id;
    let view = f
        .core
        .harness_read(
            &iso8601(now),
            &ReadHarness {
                chat_id: chat.id.clone(),
                session_id: Some(id.clone()),
                harness_id: None,
            },
        )
        .unwrap();
    assert_eq!(view.harnesses, [env]);
    assert_eq!(view.sessions[0].id, id);
    assert!(view.sessions[0].source_session_id.is_none());
    id
}
impl Journey {
    pub fn new() -> Self {
        Self::with_harness_time(NOW)
    }
    pub fn with_harness_time(now: i64) -> Self {
        let mut f = Case::new();
        let (mut first, r, a) = linked(&f);
        let mut other = f.create("second");
        let (chat, msg) = f.history();
        assert_eq!(msg.text.as_deref(), Some(PRIVATE));
        let from = bind(&mut f, &chat, "origin", "acct", now);
        let to = bind(&mut f, &chat, "remote", "other", now);
        assert_ne!(from, to);
        f.link(&mut first, "a-chat", "Chat", &chat.id, chat.revision, true);
        f.link(&mut other, "b-chat", "Chat", &chat.id, chat.revision, true);
        let b = f.register("other").unwrap();
        f.link(
            &mut other,
            "b-src",
            "Source",
            &b.source.id,
            b.source.revision,
            true,
        );
        f.core.with_chat(&f.user, NOW, None, None, |c| {
            let auth = f.user.chat_auth();
            let draft = c.open_draft(&auth, &chat.id).unwrap();
            c.save_checkpoint(
                &auth,
                &SaveCheckpoint {
                    request_id: "draft".into(),
                    chat_id: chat.id.clone(),
                    draft_id: draft.id,
                    expected_revision: draft.revision,
                    text: "未发草稿".into(),
                    reference_ids: vec![],
                    anchor: 1,
                    focus: 1,
                    scroll_top: 0.,
                    focus_area: "draft".into(),
                    material_id: None,
                    material_version_id: None,
                    position_id: None,
                },
            )
            .unwrap();
        });
        Self {
            f,
            first,
            other,
            r,
            a,
            chat,
            msg,
            from,
            to,
        }
    }
    pub fn local(&self) {
        self.f.assert_history(&self.chat, &self.msg);
        self.f.core.with_chat(&self.f.user, NOW, None, None, |c| {
            let draft = c
                .open_draft(&self.f.user.chat_auth(), &self.chat.id)
                .unwrap();
            assert_eq!(draft.text, "未发草稿");
        });
        assert_eq!(self.f.count("SELECT count(*) FROM harness_session"), 2);
        assert_eq!(
            self.f
                .count("SELECT count(*) FROM harness_session WHERE source_session_id IS NOT NULL"),
            0
        );
        assert_eq!(self.f.count("SELECT count(*) FROM dispatch_grant"), 0);
    }
    pub fn preview(&self) -> Excerpt {
        let PreviewOutcome::Excerpt(e) = self
            .f
            .core
            .compose_materials_preview_reference(
                &self.f.user,
                NOW,
                &PreviewReference {
                    reference_id: self.a.id.clone(),
                    destination_id: Some(self.to.clone()),
                },
            )
            .unwrap()
        else {
            panic!("expected preview")
        };
        assert_eq!(e.destination_id.as_ref(), Some(&self.to));
        assert_eq!(e.reference.reference, self.a);
        assert_eq!(e.text.as_deref(), Some(PIECE));
        e
    }
}

#[test]
fn materials_requires_exact_permit_before_disclosure() {
    let mut j = Journey::new();
    let mut sink = Recipient::default();
    let e = j.preview();
    let q = request(&j.a, &j.to);
    let unconfirmed = DiscloseReference {
        request_id: "no-confirmation".into(),
        ..q.clone()
    };
    assert_eq!(sink.send(&j.f, &unconfirmed), Err(Failure::Denied));
    assert!(sink.seen.borrow().is_empty());
    assert_eq!(j.f.count("SELECT count(*) FROM files_disclosures"), 0);
    j.local();
    sink.permit = Some(permit(&e.reference.reference, &j.to));
    let outcome = sink.send(&j.f, &q).unwrap();
    assert_eq!(outcome.destination_id, j.to);
    j.f = j.f.reopen();
    j.local();
    sink.once(&j.f, &j.a, &j.to, "delivered");
}

#[test]
fn materials_rejects_retarget_widening_and_stale_version() {
    let mut j = Journey::new();
    j.preview();
    let sink = Recipient {
        permit: Some(permit(&j.a, &j.to)),
        ..Default::default()
    };
    assert_eq!(
        sink.send(
            &j.f,
            &DiscloseReference {
                request_id: "retarget".into(),
                ..request(&j.a, &j.from)
            }
        ),
        Err(Failure::Denied)
    );
    let whole =
        j.f.core
            .compose_materials_select_reference(
                &j.f.user,
                NOW,
                &SelectReference {
                    request_id: "whole".into(),
                    start: None,
                    end: None,
                    ..j.f.selection(&j.r)
                },
            )
            .unwrap()
            .reference;
    assert_eq!(
        sink.send(
            &j.f,
            &DiscloseReference {
                request_id: "widen".into(),
                ..request(&whole, &j.to)
            }
        ),
        Err(Failure::Denied)
    );
    j.f.register("v2").unwrap();
    assert!(matches!(
        sink.send(&j.f, &request(&j.a, &j.to)),
        Err(Failure::Stale(_))
    ));
    j.f = j.f.reopen();
    assert_eq!(sink.checks.get(), 2);
    assert!(sink.seen.borrow().is_empty());
    assert_eq!(j.f.count("SELECT count(*) FROM files_disclosures"), 0);
    j.local();
}

#[test]
fn p8_c08_normal() {
    let mut j = Journey::new();
    let h = Host::default();
    let l = h.verified(&j.f, &j.first, &j.r);
    let ReadOutcome::Content(read) = h.read_at(&j.f, &l, &j.a, "read", "host").unwrap() else {
        panic!("no scoped content")
    };
    let e = j.preview();
    assert_eq!(e.text.as_deref(), Some(read.text.as_str()));
    let sink = Recipient {
        permit: Some(permit(&j.a, &j.to)),
        ..Default::default()
    };
    let q = request(&j.a, &j.to);
    let sent = sink.send(&j.f, &q).unwrap();
    let removed = j.f.revoke(&j.r);
    assert!(removed
        .retained
        .iter()
        .any(|s| s.contains(&sent.disclosure_id)));
    j.f = j.f.reopen();
    assert!(matches!(j.f.preview(&j.a), PreviewOutcome::Revoked(_)));
    assert_eq!(sink.send(&j.f, &q), Err(Failure::Revoked));
    assert!(matches!(
        h.read_at(&j.f, &l, &j.a, "read", "host"),
        Ok(ReadOutcome::Revoked(_)) | Err(Failure::Revoked)
    ));
    assert_eq!(h.calls(), (1, 1));
    sink.once(&j.f, &j.a, &j.to, "delivered");
    j.local();
}

#[test]
fn revoked_source_stays_unreadable_after_project_switch() {
    let mut j = Journey::new();
    j.preview();
    let sink = Recipient {
        permit: Some(permit(&j.a, &j.to)),
        ..Default::default()
    };
    let h = Host::default();
    assert_eq!(j.first.name, j.other.name);
    assert_ne!(j.first.id, j.other.id);
    assert!(matches!(
        h.locate(&j.f, &j.other, &j.r, "switch"),
        Err(Failure::Range(_) | Failure::Denied)
    ));
    assert_eq!(h.calls(), (0, 0));
    let revoked = j.f.revoke(&j.r);
    assert!(revoked.retained.is_empty());
    let old = request(&j.a, &j.to);
    assert_eq!(sink.send(&j.f, &old), Err(Failure::Revoked));
    j.f = j.f.reopen();
    assert_eq!(sink.send(&j.f, &old), Err(Failure::Revoked));
    assert_eq!(sink.checks.get(), 0);
    assert!(sink.seen.borrow().is_empty());
    assert_eq!(j.f.count("SELECT count(*) FROM files_disclosures"), 0);
    let b = j.f.register("other").unwrap();
    assert!(j
        .f
        .view(&j.other)
        .links
        .iter()
        .any(|l| l.target_id == b.source.id));
    assert_eq!(j.f.picks.get(), 2);
    j.local();
}
