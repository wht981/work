//! #323. Offline execution with a fresh DB and an allowlisted synthetic peer per case.
#[path = "conversation_journey/baseline.rs"]
pub mod baseline;
#[path = "wave_a8/discovery.rs"]
mod discovery;
#[path = "conversation_journey/fixture.rs"]
pub mod fixture;
#[path = "wave_a8/pipe.rs"]
mod pipe;
#[path = "conversation_journey/ports.rs"]
pub mod ports;
#[path = "wave_a8/protocol.rs"]
mod protocol;

use fixture::*;
use handoff::api::execution::RevokeExecutionGrant;
use pipe::Lab;
use records::{
    chat::{AttemptState, SendVerdict},
    Core,
};
use serde_json::json;

const CLIENTS: [&str; 3] = ["codex", "opencode", "kimi-code"];

#[derive(Debug, PartialEq, Clone, Copy)]
enum Case {
    Normal,
    Revoked,
    ReadRevoked,
    Lost,
}

#[test]
fn wave_a8_normal() {
    for client in CLIENTS {
        exercise(client, Case::Normal);
    }
}

#[test]
fn wave_a8_reject() {
    for client in CLIENTS {
        for case in [Case::Revoked, Case::ReadRevoked, Case::Lost] {
            exercise(client, case);
        }
    }
}

fn ledger(db: &Scratch, count: i64) {
    for query in [
        "SELECT count(*) FROM dispatch_run",
        "SELECT count(*) FROM chat_attempts",
        "SELECT count(*) FROM dispatch_grant WHERE spent_by IS NOT NULL",
    ] {
        assert_eq!(db.count(query), count, "{query}");
    }
}

// Inject synthetic observations separately from transport acceptance. The host
// alone supplies their association with a run. A text chunk is not a receipt.
fn receive(core: &Core, lab: &Lab<'_>, lost: bool) {
    let mut foreign = lab.observation("succeeded");
    foreign.generation += 1;
    assert!(
        !core
            .execution_observe_receipt(NOW, &foreign)
            .unwrap()
            .recorded
    );
    if lost {
        return;
    }
    for kind in ["progress", "succeeded"] {
        let obs = lab.observation(kind);
        let outcome = core.execution_observe_receipt(NOW, &obs).unwrap();
        assert!(outcome.recorded, "{:?}", outcome.reason);
        assert_eq!(
            outcome.run.unwrap().state,
            if kind == "progress" {
                "accepted"
            } else {
                "succeeded"
            }
        );
        assert!(!core.execution_observe_receipt(NOW, &obs).unwrap().recorded);
    }
}

fn exercise(client: &str, case: Case) {
    let db = Scratch::new();
    let mut core = db.open();
    let s = user(client);
    let lost = case == Case::Lost;
    let mut lab = Lab::new(&db, client, lost);
    let mut chat = create(&core, &s, &mut lab.calls, client);
    let dir = discovery::discover(&mut core, &s, &chat.id, client);
    let t = turn(&mut core, &s, &mut chat, &dir, "A");
    assert!(observe(&core, &s, &t.obs));
    let grant = approve(&core, &s, &t, scope(&s, &t)).unwrap();
    match case {
        Case::Revoked => {
            core.execution_revoke_grant(
                &caller(&s),
                NOW,
                &RevokeExecutionGrant {
                    request_id: "revoke".into(),
                    grant_id: grant.clone(),
                    expected_revision: 1,
                },
            )
            .unwrap();
        }
        Case::ReadRevoked => {
            core.harness_revoke_read_grant(&format!("read-{}", s.profile_id()))
                .unwrap();
        }
        _ => {}
    }
    lab.check(0);
    ledger(&db, 0);
    let submit = |c: &Core, lab: &mut Lab<'_>| {
        c.with_chat(&s, CLOCK, Some(lab), None, |chat| {
            chat.send_message(&s.chat_auth(), &t.req)
        })
    };
    let answer = submit(&core, &mut lab);
    if matches!(case, Case::Revoked | Case::ReadRevoked) {
        assert!(!matches!(answer, Ok(SendVerdict::Attempt(_))));
        drop(core);
        let reopened = db.open();
        assert!(!matches!(
            submit(&reopened, &mut lab),
            Ok(SendVerdict::Attempt(_))
        ));
        lab.check(0);
        ledger(&db, 0);
        println!("A8 {client} {case:?} sends=0 starts=0");
        return;
    }
    // Chat returns the saved submission verdict. Run and receipts are the
    // authority for any subsequent acceptance or terminal observation.
    assert_eq!(answer.unwrap(), SendVerdict::Attempt(AttemptState::Unknown));
    lab.check(1);
    let original = run(&core, &s, &t);
    assert_eq!(original.grant_id, grant);
    assert_eq!(original.state, if lost { "unknown" } else { "accepted" });
    let sent = lab.calls.sends[0].clone();
    assert_eq!(sent.run_id, original.id);
    assert_eq!(sent.route_ref, t.route.id);
    assert_eq!(sent.target_id, t.message.id);
    assert_eq!(sent.generation, t.obs.generation);
    receive(&core, &lab, lost);
    let before = core.execution_receipts(&original.id).unwrap();
    let kinds: Vec<_> = before.iter().map(|r| r.kind.as_str()).collect();
    if lost {
        assert!(kinds.is_empty());
        // EOF by itself is not a Core generation change. The test host
        // explicitly notifies both the selected harness and the route.
        let (harness, route) = core
            .compose_advance_harness_generation(&t.route.harness_id, &t.route.id, NOW)
            .unwrap();
        assert!(harness > sent.generation && route > sent.generation);
    } else {
        assert_eq!(kinds, ["accepted", "progress", "succeeded"]);
    }
    drop(core);
    let reopened = db.open();
    let current = run(&reopened, &s, &t);
    assert_eq!(current.id, original.id);
    assert_eq!(current.state, if lost { "unknown" } else { "succeeded" });
    // Deliberately replay the same request with a live, counted port.
    let replay = submit(&reopened, &mut lab);
    assert_eq!(replay.unwrap(), SendVerdict::Attempt(AttemptState::Unknown));
    assert_eq!(run(&reopened, &s, &t), current);
    assert_eq!(reopened.execution_receipts(&current.id).unwrap(), before);
    lab.check(1);
    ledger(&db, 1);
    println!(
        "A8 {client} {case:?} sends=1 starts=1 state={} receipts={}",
        current.state,
        before.len()
    );
    if client != "codex" && std::env::var_os("A8_SYNTHETIC_REPLAY").is_some() {
        let (instance, pool_generation) = lab.origin.unwrap();
        println!(
            "A8-REPLAY {}",
            json!({"client":client,"lost":lost,"writes":lab.frames(),"replies":lab.replies,
            "instance":format!("instance-{instance}"),"poolGeneration":pool_generation,"run":current.id,"generation":sent.generation,"account":s.account_id(),"profile":s.profile_id()})
        );
    }
}
