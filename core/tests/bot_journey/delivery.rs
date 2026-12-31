use crate::{fixture::*, support::Lab};
use handoff::api::{coordination::Bot, execution::Run};
use records::chat::{AttemptState, SendVerdict};
use rusqlite::{Connection, OpenFlags};

impl Lab {
    pub(super) fn submit(&mut self, t: &Turn, bot: Option<&Bot>) -> Run {
        let before = self.wire.sends.len();
        let result = send(&self.core, &self.s, &mut self.wire, &t.req);
        let after = before + 1;
        assert_eq!(
            self.wire.counts(),
            [after; 4],
            "send={result:?}, ledger={:?}",
            self.ledger()
        );
        assert!(matches!(result, Ok(SendVerdict::Attempt(_))));
        assert_eq!(self.ledger(), [after as i64; 3]);
        let r = run(&self.core, &self.s, t);
        let a = &self.wire.acquisitions[before];
        let w = &self.wire.sends[before];
        assert_eq!(r.bot_id.as_ref(), bot.map(|b| &b.id));
        assert_eq!((&a.run_id, &w.run_id), (&r.id, &r.id));
        assert_eq!(a.account_id, self.s.account_id());
        assert_eq!(a.profile_id, self.s.profile_id());
        assert_eq!(a.source_id, self.s.source_id());
        assert_eq!(a.grant_id, r.grant_id);
        assert_eq!(w.generation, t.obs.generation);
        assert_eq!(w.route_ref, t.route.id);
        assert_eq!(w.target_id, t.message.id);
        assert_eq!(w.target_version, t.message.revision.to_string());
        assert_eq!(w.content_ref, scope(&self.s, t).content_ref);
        if let Some(b) = bot {
            self.frozen(t, b);
        }
        r
    }

    pub(super) fn frozen(&self, t: &Turn, b: &Bot) {
        let db = Connection::open_with_flags(&self.db.0, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let input: String = db
            .query_row(
                "SELECT frozen FROM chat_attempts WHERE request_id=?",
                [&t.req.request_id],
                |r| r.get(0),
            )
            .unwrap();
        let f: serde_json::Value = serde_json::from_str(&input).unwrap();
        assert_eq!(f["targetId"], t.message.target_id.as_deref().unwrap());
        assert_eq!(f["botId"], b.id);
        assert_eq!(f["botConfigVersion"], b.config_version);
        assert_eq!(f["selection"], t.obs.selection);
        assert_eq!(f["routeId"], t.route.id);
        assert_eq!(f["text"], "synthetic");
        assert_eq!(f["referenceIds"], serde_json::json!([]));
    }

    pub(super) fn blocked(&mut self, t: &Turn) {
        let ledger = self.ledger();
        let counts = self.wire.counts();
        let result = send(&self.core, &self.s, &mut self.wire, &t.req);
        assert!(!matches!(result, Ok(SendVerdict::Attempt(_))), "{result:?}");
        assert_eq!(self.wire.counts(), counts);
        assert_eq!(self.ledger(), ledger);
    }
}

fn unknown(bot: bool) {
    let mut l = Lab::new();
    let b = bot.then(|| l.bot());
    let t = l.prepare(b.as_ref());
    l.grant(&t);
    if let Some(original) = &b {
        let edit = l
            .config("edit-between-grant-and-send", Some(original), "explain")
            .unwrap();
        assert_eq!(edit.bot.config_version, 2);
        assert_eq!(l.current().target_id, t.message.target_id);
    }
    let r = l.submit(&t, b.as_ref());
    assert_eq!(r.state, "unknown");
    let mut l = l.reopen();
    assert_eq!(
        send(&l.core, &l.s, &mut l.wire, &t.req).unwrap(),
        SendVerdict::Attempt(AttemptState::Unknown)
    );
    assert_eq!(run(&l.core, &l.s, &t), r);
    assert_eq!(l.ledger(), [1; 3]);
    assert_eq!(l.wire.counts(), [1; 4]);
    assert_eq!(
        l.db.count("SELECT count(*) FROM dispatch_run WHERE writer_held=1"),
        1
    );
}

#[test]
fn b8_c04_normal() {
    unknown(false);
    unknown(true);
}

#[test]
fn b8_c04_reject() {
    let mut l = Lab::new();
    let b = l.bot();
    let t = l.prepare(Some(&b));
    l.blocked(&t);
    l.grant(&t);
    let s = l.s.clone().without_permission("execute");
    assert!(send(&l.core, &s, &mut l.wire, &t.req).is_err());
    assert!(l.core.execution_revoke_read_grant("read-one").unwrap());
    l.blocked(&t);
    l.quiet();
}

#[test]
fn resume_does_not_reactivate_old_approval() {
    let mut l = Lab::new();
    let b = l.bot();
    let t = l.prepare(Some(&b));
    l.grant(&t);
    let off = l.change(&b, "disabled", None).unwrap();
    l.blocked(&t);
    l.change(&off, "enabled", None).unwrap();
    let mut l = l.reopen();
    l.blocked(&t);
    l.quiet();
}

#[test]
fn ordinary_chat_keeps_unknown_after_reopen() {
    unknown(false);
}

#[test]
fn mismatched_configuration_cannot_spend_permission() {
    let mut l = Lab::new();
    let mut b = l.bot();
    b.config_version += 1;
    let route = l.route();
    if let Ok(Some(target)) = l.target(&route, Some(&b)) {
        if let Ok(obs) = l.select(&target, l.chat.revision) {
            assert!(observe(&l.core, &l.s, &obs));
            let t = l.message((route, obs));
            if approve(&l.core, &l.s, &t, scope(&l.s, &t)).is_ok() {
                l.blocked(&t);
            }
        }
    }
    l.quiet();
}
