//! Exercise project confirmation and disclosure as an external consumer.
#[path = "bot.rs"]
mod bot;

use super::{
    disclosure::{permit, Recipient},
    fixture::{NOW, PIECE},
    journey::Journey,
};
use records::{
    compose::{
        context::project::{Authority, Choice, Error, Live, ProjectContext, Scope},
        SessionPrincipal,
    },
    materials::Failure,
};

struct HostChoice {
    current: Choice,
    allowed: Option<Scope>,
}
impl HostChoice {
    fn new(j: &Journey) -> Self {
        Self {
            current: Choice {
                request_id: "from-project".into(),
                chat_id: j.chat.id.clone(),
                project_id: j.first.id.clone(),
                reference: j.a.clone(),
                source_session: j.from.clone(),
                target_session: j.to.clone(),
                bot: Some(("red".into(), 1)),
                selection: 1,
                read_revision: 1,
            },
            allowed: None,
        }
    }
    fn live<'a>(&'a self, j: &'a Journey) -> Live<'a> {
        Live {
            core: &j.f.core,
            who: &j.f.user,
            now: NOW,
            authority: self,
        }
    }
}
impl Authority for HostChoice {
    fn current(&self, who: &SessionPrincipal, _: i64) -> Option<Choice> {
        (who.account_id() == "acct").then(|| self.current.clone())
    }
    fn approval(&self, who: &SessionPrincipal, s: &Scope, _: i64) -> Option<i64> {
        (who.actor_id() == "owner" && self.allowed.as_ref() == Some(s)).then_some(1)
    }
}
fn recipient(j: &Journey) -> Recipient {
    Recipient {
        permit: Some(permit(&j.a, &j.to)),
        ..Default::default()
    }
}

#[test]
fn p8_c07_normal() {
    let mut j = Journey::new();
    let mut choice = HostChoice::new(&j);
    let sink = recipient(&j);
    let mut slot = ProjectContext::default();
    let preview = slot.preview(&choice.live(&j)).unwrap();
    assert_eq!(
        slot.handoff(&choice.live(&j), &preview, &sink),
        Err(Error::Unconfirmed)
    );
    assert_eq!(j.f.count("SELECT count(*) FROM files_disclosures"), 0);
    let canceled = slot.preview(&choice.live(&j)).unwrap();
    slot.cancel(&canceled).unwrap();
    assert_eq!(
        slot.confirm(&choice.live(&j), &canceled, canceled.scope()),
        Err(Error::Stale)
    );
    j.local();
    let p = slot.preview(&choice.live(&j)).unwrap();
    let s = p.scope();
    assert_eq!(s.chat_id, j.chat.id);
    assert_eq!(s.project_id, j.first.id);
    assert_eq!(s.project_revision, j.first.revision);
    assert_eq!(s.reference, j.a);
    assert_eq!(s.bot, Some(("red".into(), 1)));
    assert_eq!(s.target.account_id, "other");
    assert_eq!(s.target_session, j.to);
    assert_eq!(s.text, PIECE);
    assert_eq!(s.purpose, "work");
    choice.allowed = Some(s.clone());
    slot.confirm(&choice.live(&j), &p, s).unwrap();
    assert_eq!(sink.checks.get(), 0);
    assert!(sink.seen.borrow().is_empty());
    let out = slot.handoff(&choice.live(&j), &p, &sink).unwrap();
    assert_eq!(out.destination_id, j.to);
    assert_eq!(sink.checks.get(), 1);
    assert_eq!(slot.handoff(&choice.live(&j), &p, &sink), Err(Error::Stale));
    j.f = j.f.reopen();
    sink.once(&j.f, &j.a, &j.to, "delivered");
    j.local();
}

#[test]
fn p8_c07_reject() {
    let j = Journey::new();
    let mut choice = HostChoice::new(&j);
    let sink = recipient(&j);
    let mut slot = ProjectContext::default();
    let preview = slot.preview(&choice.live(&j)).unwrap();
    choice.allowed = Some(preview.scope().clone());
    let mut changed = preview.scope().clone();
    changed.target_session = j.from.clone();
    assert_eq!(
        slot.confirm(&choice.live(&j), &preview, &changed),
        Err(Error::Stale)
    );

    let approved = slot.preview(&choice.live(&j)).unwrap();
    slot.confirm(&choice.live(&j), &approved, approved.scope())
        .unwrap();
    choice.allowed = None;
    assert_eq!(
        slot.handoff(&choice.live(&j), &approved, &sink),
        Err(Error::Denied)
    );

    let p = slot.preview(&choice.live(&j)).unwrap();
    choice.allowed = Some(p.scope().clone());
    slot.confirm(&choice.live(&j), &p, p.scope()).unwrap();
    // A new Bot version cannot reuse the old approval, even in the same chat.
    choice.current.bot = Some(("red".into(), 2));
    assert_eq!(slot.handoff(&choice.live(&j), &p, &sink), Err(Error::Stale));
    let next = slot.preview(&choice.live(&j)).unwrap();
    assert_eq!(next.scope().bot, Some(("red".into(), 2)));
    assert_eq!(
        slot.confirm(&choice.live(&j), &next, next.scope()),
        Err(Error::Denied)
    );

    let p = slot.preview(&choice.live(&j)).unwrap();
    choice.allowed = Some(p.scope().clone());
    slot.confirm(&choice.live(&j), &p, p.scope()).unwrap();
    choice.current.project_id = j.other.id.clone();
    choice.current.selection += 1;
    assert_eq!(
        slot.handoff(&choice.live(&j), &p, &sink),
        Err(Error::Denied)
    );
    assert!(matches!(slot.preview(&choice.live(&j)), Err(Error::Denied)));
    assert_eq!(sink.checks.get(), 0);
    assert!(sink.seen.borrow().is_empty());
    assert_eq!(j.f.count("SELECT count(*) FROM files_disclosures"), 0);
    j.local();
}

#[test]
fn p8_c08_reject() {
    let mut j = Journey::new();
    let mut choice = HostChoice::new(&j);
    let sink = recipient(&j);
    let mut slot = ProjectContext::default();
    let p = slot.preview(&choice.live(&j)).unwrap();
    choice.allowed = Some(p.scope().clone());
    slot.confirm(&choice.live(&j), &p, p.scope()).unwrap();
    choice.current.project_id = j.other.id.clone();
    choice.current.selection += 1;
    assert_eq!(j.first.name, j.other.name);
    assert_ne!(j.first.id, j.other.id);
    let mut other_window = ProjectContext::default();
    assert!(other_window.preview(&choice.live(&j)).is_err());
    j.f.revoke(&j.r);
    choice.current.project_id = j.first.id.clone();
    choice.current.selection += 1;
    assert!(slot.handoff(&choice.live(&j), &p, &sink).is_err());
    j.f = j.f.reopen();
    assert!(slot.preview(&choice.live(&j)).is_err());
    assert_eq!(sink.checks.get(), 0);
    assert!(sink.seen.borrow().is_empty());
    assert_eq!(j.f.count("SELECT count(*) FROM files_disclosures"), 0);
    j.local();
}

#[test]
fn unknown_before_withdrawal() {
    let mut j = Journey::new();
    let mut choice = HostChoice::new(&j);
    let sink = Recipient {
        lost: true,
        ..recipient(&j)
    };
    let mut slot = ProjectContext::default();
    let p = slot.preview(&choice.live(&j)).unwrap();
    choice.allowed = Some(p.scope().clone());
    slot.confirm(&choice.live(&j), &p, p.scope()).unwrap();
    assert_eq!(
        slot.handoff(&choice.live(&j), &p, &sink),
        Err(Error::Disclosure(Failure::Unknown))
    );
    assert_eq!(slot.handoff(&choice.live(&j), &p, &sink), Err(Error::Stale));
    let revoked = j.f.revoke(&j.r);
    assert!(revoked.retained.iter().any(|item| item.contains(&j.to)));
    j.f = j.f.reopen();
    assert!(ProjectContext::default().preview(&choice.live(&j)).is_err());
    j.local();
    sink.once(&j.f, &j.a, &j.to, "unknown");
}
