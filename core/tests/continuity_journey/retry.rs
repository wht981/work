use super::{fixture::*, ports::Wire};
use handoff::api::{
    code,
    execution::{ExecutionScope, ReadRun},
};
use records::{chat::ChatResult, compose::ComposedChat};

// This branch starts before W7. An inherent retry_message takes precedence
// once W7 is present. A missing API must fail, never simulate approval.
trait RequiresManualRetry {
    fn retry_message(
        &mut self,
        _: &SendRequest,
        _: &str,
        _: &str,
        _: bool,
    ) -> ChatResult<SendVerdict> {
        panic!("W7 manual retry entry unavailable")
    }
}
impl RequiresManualRetry for ComposedChat<'_, (), ()> {}
use records::chat::{AttemptState, SendRequest, SendVerdict};

#[test]
fn w8_s09_normal() {
    let db = Scratch::new();
    let s = user("first");
    let mut wire = Wire {
        refuse_lease: true,
        ..Default::default()
    };
    let mut core = db.open();
    let t = ready(&mut core, &s, &mut wire);
    assert_eq!(
        send(&core, &s, &mut wire, &t.req).unwrap(),
        SendVerdict::Attempt(AttemptState::NotSent)
    );
    let old = run(&core, &s, &t);
    assert_eq!(old.state, "not_sent");
    let saved = checkpoint(&core, &s, &t.req.chat_id, "保留这份新草稿");
    drop(core);

    let core = db.open();
    wire.refuse_lease = false;
    assert_eq!(wire.counts(), [1, 0, 0, 0]);
    assert_eq!(run(&core, &s, &t), old);
    let fresh = approve(
        &core,
        &s,
        &t,
        ExecutionScope {
            id: "new-approval".into(),
            ..scope(&s, &t)
        },
    )
    .unwrap();
    assert_ne!(fresh, old.grant_id);
    let retry = SendRequest {
        request_id: "manual".into(),
        ..t.req.clone()
    };
    assert!(
        send(&core, &s, &mut wire, &retry).is_err(),
        "ordinary send bypassed explicit confirmation"
    );
    assert_eq!(wire.counts(), [1, 0, 0, 0]);
    for _ in 0..2 {
        assert_eq!(
            core.with_chat(&s, CLOCK, Some(&mut wire), None, |chat| {
                chat.retry_message(&retry, &t.req.request_id, &fresh, true)
            })
            .unwrap(),
            SendVerdict::Attempt(AttemptState::Unknown)
        );
    }
    assert_eq!(wire.counts(), [2, 1, 1, 1]);
    drop(core);
    let core = db.open();
    assert_eq!(draft(&core, &s, &retry.chat_id), saved);
    let runs = core
        .execution_read_run(
            &caller(&s),
            &ReadRun {
                message_id: Some(retry.message_id),
                run_id: None,
                request_id: None,
            },
        )
        .unwrap()
        .runs;
    assert_eq!(runs.len(), 2);
    assert!(runs.contains(&old));
    let new = runs.iter().find(|r| r.id == wire.sends[0].run_id).unwrap();
    assert_eq!(new.grant_id, fresh);
    assert_eq!(new.retry_of.as_ref(), Some(&old.id));
}

#[test]
fn w8_s09_reject() {
    for state in ["unknown", "accepted", "not_sent"] {
        let db = Scratch::new();
        let s = user("retry");
        let mut core = db.open();
        let mut wire = Wire {
            refuse_lease: state == "not_sent",
            acknowledge: state == "accepted",
            ..Default::default()
        };
        let t = ready(&mut core, &s, &mut wire);
        send(&core, &s, &mut wire, &t.req).unwrap();
        let original = run(&core, &s, &t);
        assert_eq!(original.state, state);
        let counts = wire.counts();
        let saved = checkpoint(&core, &s, &t.req.chat_id, "重开后也保留");
        drop(core);
        wire.refuse_lease = false;
        let core = db.open();
        let conflict = SendRequest {
            thread: "other".into(),
            ..t.req.clone()
        };
        assert_eq!(
            send(&core, &s, &mut wire, &conflict).unwrap_err().code,
            code::REQUEST_MISMATCH
        );
        let new = SendRequest {
            request_id: "retry".into(),
            ..t.req.clone()
        };
        assert!(send(&core, &s, &mut wire, &new).is_err());
        let fresh = approve(
            &core,
            &s,
            &t,
            ExecutionScope {
                id: "another".into(),
                ..scope(&s, &t)
            },
        )
        .unwrap();
        core.with_chat(&s, CLOCK, Some(&mut wire), None, |chat| {
            let old = &t.req.request_id;
            assert!(chat
                .retry_message(&new, old, &original.grant_id, true)
                .is_err());
            assert!(chat.retry_message(&new, old, &fresh, false).is_err());
            assert!(chat
                .retry_message(&new, "not-the-parent", &fresh, true)
                .is_err());
            if state != "not_sent" {
                assert!(chat.retry_message(&new, old, &fresh, true).is_err());
            }
            assert!(chat.attempt(&new.request_id).unwrap().is_none());
        });
        assert_eq!(run(&core, &s, &t), original);
        assert_eq!(
            db.count("SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL"),
            1
        );
        assert_eq!(draft(&core, &s, &new.chat_id), saved);
        assert_eq!(wire.counts(), counts);
    }
}
