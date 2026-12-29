use super::{fixture::*, ports::Wire};
use handoff::api::execution::ReadRun;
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
        handoff::api::execution::ExecutionScope {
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
    for _ in 0..2 {
        assert_eq!(
            send(&core, &s, &mut wire, &retry).unwrap(),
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
