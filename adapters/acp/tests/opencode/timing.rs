use super::*;
use mock_acp::opencode::timing::{
    AttemptRef, Outcome, Snapshot, Stage, Terminal, Timing, Unresolved, WriteEvidence,
};
use std::time::Duration;

// Virtual monotonic ticks, deliberately starting away from zero.
fn tick(ms: u64) -> Duration {
    Duration::from_millis(10_000 + ms)
}

fn attempt(s: &Scope) -> AttemptRef {
    AttemptRef {
        scope: s.clone(),
        session: ROOT.into(),
        config: "fixture-config".into(),
        attempt: "fixture-attempt".into(),
        request: json!(3),
    }
}

fn ready(s: &Scope, budget: Duration) -> (Client, Timing) {
    let mut c = new(s, Open::New);
    let mut t = Timing::new(&c, tick(0), budget).unwrap();
    t.setup(tick(5), &c.receive(s, &raw(init())).unwrap())
        .unwrap();
    c.open().unwrap();
    t.setup(tick(12), &c.receive(s, &raw(opened())).unwrap())
        .unwrap();
    (c, t)
}

fn message() -> Value {
    update(json!({"sessionUpdate":"agent_message_chunk",
        "content":{"type":"text","text":"private fixture"}}))
}

// The common baseline can only write setup and permission frames. Keep the
// synthetic business write separate and count both outputs in every check.
#[derive(Default)]
struct Prompts(Vec<Value>);

impl Prompts {
    fn submit(&mut self, t: &mut Timing, key: &AttemptRef, ms: u64) {
        self.0.push(
            json!({"jsonrpc":"2.0","id":key.request,"method":"session/prompt",
            "params":{"sessionId":key.session,"prompt":[{"type":"text","text":"synthetic"}]}}),
        );
        t.record_write(tick(ms), key, WriteEvidence::Written)
            .unwrap();
    }

    fn assert_one(&self, c: &Client, key: &AttemptRef) {
        let prompts: Vec<_> = self
            .0
            .iter()
            .chain(c.sent())
            .filter(|f| f["method"] == "session/prompt")
            .collect();
        assert_eq!(prompts.len(), 1, "exactly one prompt including any resends");
        assert_eq!(prompts[0]["id"], key.request);
        assert_eq!(prompts[0]["params"]["sessionId"], key.session);
    }
}

#[test]
fn silence_for_85_seconds_and_a_late_first_update_never_resend_or_prove_success() {
    let s = scope("opencode");
    let (mut c, mut t) = ready(&s, Duration::from_secs(30));
    let key = attempt(&s);
    let mut writes = Prompts::default();
    writes.submit(&mut t, &key, 20);
    let silent = t.snapshot(tick(85_020)).unwrap();
    assert_eq!(silent.last_stage(), Stage::Submitted);
    assert_eq!(silent.since_last(), Duration::from_secs(85));
    assert!(silent.first_update_timed_out);
    assert_eq!(silent.unresolved(), Some(Unresolved::FirstUpdateTimeout));
    assert_eq!(silent.outcome, Outcome::Unknown);
    assert_eq!(silent.terminal, None);
    writes.assert_one(&c, &key);
    assert_eq!(
        t.record_write(tick(85_021), &key, WriteEvidence::Written),
        Err(Error::Duplicate)
    );
    let mut foreign = key.clone();
    foreign.scope = scope("kimi-code");
    assert_eq!(
        t.terminal(tick(85_022), &foreign, Terminal::EndTurn),
        Err(Error::Origin)
    );
    let late = c.receive(&s, &raw(message())).unwrap();
    t.update(tick(85_023), &key, &late).unwrap();
    let waiting = t.snapshot(tick(85_024)).unwrap();
    assert_eq!(waiting.first_update, Some(Duration::from_millis(85_023)));
    assert!(waiting.first_update_timed_out);
    assert_eq!(waiting.unresolved(), Some(Unresolved::AwaitingTerminal));
    assert_eq!(waiting.outcome, Outcome::Unknown);
    assert_eq!(waiting.terminal, None);
    writes.assert_one(&c, &key);
    assert_eq!(c.sent().len(), 2);
    t.terminal(tick(85_025), &key, Terminal::EndTurn).unwrap();
    let done = t.snapshot(tick(85_026)).unwrap();
    assert_eq!(done.outcome, Outcome::Candidate(Terminal::EndTurn));
    assert!(done.first_update_timed_out);
    writes.assert_one(&c, &key);
}

// Frozen #151 dbb4928 tests/protocol/shared.jsonl input only. This worktree
// remains independently runnable on 600d0da without the transport branch.
const TRANSCRIPT: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}
{"jsonrpc":"2.0","id":2,"result":{"sessionId":"thread-7"}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"thread-7","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"甲🌱"}}}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"thread-7","update":{"sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Bash","kind":"execute","status":"pending"}}}
{"jsonrpc":"2.0","method":"session/request_permission","id":7,"params":{"sessionId":"thread-7","toolCall":{"title":"Bash","toolCallId":"tool-1","kind":"execute","status":"pending","content":[{"type":"content","content":{"type":"text","text":"Requesting approval to list fixture files"}}]},"options":[{"optionId":"affirm","name":"Allow once","kind":"allow_once"},{"optionId":"deny","name":"Reject once","kind":"reject_once"}]}}
{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}
"#;

#[test]
fn shared_transcript_times_first_output_and_end_and_rejects_only_once() {
    let s = scope("opencode");
    let mut c = new(&s, Open::New);
    let mut t = Timing::new(&c, tick(0), Duration::from_millis(40)).unwrap();
    let mut frames = TRANSCRIPT.lines().map(str::as_bytes);
    t.setup(tick(2), &c.receive(&s, frames.next().unwrap()).unwrap())
        .unwrap();
    c.open().unwrap();
    let opened = c.receive(&s, frames.next().unwrap()).unwrap();
    t.setup(tick(8), &opened).unwrap();
    let mut key = attempt(&s);
    key.session = opened.session.unwrap();
    assert!(c.models(&s, CWD).is_none());
    let mut writes = Prompts::default();
    writes.submit(&mut t, &key, 11);
    for ms in [14, 33] {
        let n = c.receive(&s, frames.next().unwrap()).unwrap();
        t.update(tick(ms), &key, &n).unwrap();
    }
    let n = c.receive(&s, frames.next().unwrap()).unwrap();
    assert_eq!(t.update(tick(34), &key, &n), Err(Error::State));
    let Event::Permission(ticket) = n.event else {
        panic!()
    };
    c.reject(&s, &key.session, &ticket).unwrap();
    assert_eq!(c.reject(&s, &key.session, &ticket), Err(Error::Duplicate));
    assert_eq!(c.sent().len(), 3);
    assert_eq!(c.sent()[2]["id"], 7);
    assert_eq!(c.sent()[2]["result"]["outcome"]["optionId"], "deny");

    // No last frame yet, even after the first-update budget. A wrong
    // connection with an identical session and request cannot finish it.
    let pending = t.snapshot(tick(60)).unwrap();
    assert_eq!(pending.outcome, Outcome::Unknown);
    assert_eq!(pending.last_stage(), Stage::FirstUpdate);
    assert!(!pending.first_update_timed_out);
    assert_eq!(pending.terminal, None);
    let last = frames.next().unwrap();
    assert!(frames.next().is_none());
    // The original ACP fallback knows no outstanding prompt 3. Supply its
    // already-bound result via the fixture only, without parsing RPC in A5.
    assert_eq!(c.receive(&s, last), Err(Error::State));
    let result: Value = serde_json::from_slice(last).unwrap();
    assert_eq!(
        result,
        json!({"jsonrpc":"2.0","id":key.request,"result":{"stopReason":"end_turn"}})
    );
    let mut wrong = key.clone();
    wrong.scope.connection += 1;
    assert_eq!(
        t.terminal(tick(61), &wrong, Terminal::EndTurn),
        Err(Error::Origin)
    );
    assert_eq!(t.snapshot(tick(61)).unwrap().outcome, Outcome::Unknown);
    t.terminal(tick(63), &key, Terminal::EndTurn).unwrap();
    writes.assert_one(&c, &key);
    assert_redacted_timeline(t.snapshot(tick(70)).unwrap());
}

fn assert_redacted_timeline(done: Snapshot) {
    assert_eq!(done.last_stage(), Stage::Terminal);
    assert_eq!(done.since_last(), Duration::from_millis(7));
    assert_eq!(done.unresolved(), None);
    assert_eq!(
        done.durations().collect::<Vec<_>>(),
        [
            (Stage::Handshake, Duration::from_millis(2)),
            (Stage::Opened, Duration::from_millis(6)),
            (Stage::Submitted, Duration::from_millis(3)),
            (Stage::FirstUpdate, Duration::from_millis(3)),
            (Stage::Terminal, Duration::from_millis(49)),
        ]
    );
    assert_eq!(done.outcome, Outcome::Candidate(Terminal::EndTurn));
    assert_eq!(
        [
            done.handshake,
            done.opened,
            done.submitted,
            done.first_update,
            done.terminal
        ],
        [2, 8, 11, 14, 63].map(|ms| Some(Duration::from_millis(ms)))
    );
    assert!(!done.first_update_timed_out);
    let exported = format!("{done:?}");
    for private in [
        "thread-7",
        "alice",
        "work",
        CWD,
        "甲🌱",
        "tool-1",
        "deny",
        "fixture-config",
        "fixture-attempt",
        "opencode",
        "synthetic",
    ] {
        assert!(!exported.contains(private));
    }
}

#[test]
fn child_approval_and_retry_notice_cannot_advance_or_reconfigure_the_parent() {
    let s = scope("opencode2");
    let (mut c, mut t) = ready(&s, Duration::from_millis(15));
    let key = attempt(&s);
    let mut writes = Prompts::default();
    writes.submit(&mut t, &key, 20);
    let mut approval = routing::permission();
    approval["params"]["toolCall"] = json!({"toolCallId":"ses_child:call","_meta":child()});
    let n = c.receive(&s, &raw(approval)).unwrap();
    assert_eq!(t.update(tick(21), &key, &n), Err(Error::Mismatch));
    let Event::Permission(ticket) = n.event else {
        panic!()
    };
    assert_eq!(c.reject(&s, ROOT, &ticket), Err(Error::Mismatch));
    c.reject(&s, "ses_child", &ticket).unwrap();
    let mut child_message = message();
    child_message["params"]["update"]["_meta"] = child();
    let other = c.receive(&s, &raw(child_message.clone())).unwrap();
    assert_eq!(t.update(tick(22), &key, &other), Err(Error::Mismatch));
    child_message["params"]["update"]["_meta"]["opencode/child-session"]["parentID"] =
        json!("wrong");
    assert_eq!(c.receive(&s, &raw(child_message)), Err(Error::Mismatch));
    let retry = update(json!({"sessionUpdate":"session_info_update","_meta":{
        "opencode/retry":{"attempt":2,"error":{"type":"provider.rate-limit"}}}}));
    let hint = c.receive(&s, &raw(retry)).unwrap();
    assert!(matches!(hint.retry, Some(Retry::Scheduled { .. })));
    assert_eq!(t.update(tick(23), &key, &hint), Err(Error::Unsupported));
    let mut wrong = key.clone();
    wrong.session = "ses_child".into();
    assert_eq!(
        t.terminal(tick(24), &wrong, Terminal::EndTurn),
        Err(Error::Mismatch)
    );
    let parent = t.snapshot(tick(35)).unwrap();
    assert_eq!(parent.last_stage(), Stage::Submitted);
    assert!(parent.first_update_timed_out);
    assert_eq!(parent.outcome, Outcome::Unknown);
    assert_eq!(c.models(&s, CWD).unwrap().selected, "mock/one");
    assert_eq!(c.sent().len(), 3);
    assert_eq!(c.sent()[2]["id"], 17);
    writes.assert_one(&c, &key);
}

#[test]
fn budget_starts_at_submission_and_is_not_a_fixed_85_second_threshold() {
    let s = scope("opencode");
    for (budget, first, expired) in [
        (90_000, 85_000, false),
        (10, 9, false),
        (10, 10, true),
        (10, 11, true),
    ] {
        let (mut c, mut t) = ready(&s, Duration::from_millis(budget));
        let key = attempt(&s);
        let mut writes = Prompts::default();
        writes.submit(&mut t, &key, 100);
        assert_eq!(
            t.snapshot(tick(100)).unwrap().unresolved(),
            Some(Unresolved::AwaitingFirstUpdate)
        );
        let n = c.receive(&s, &raw(message())).unwrap();
        // There is no timer poll between submission and the first update.
        t.update(tick(100 + first), &key, &n).unwrap();
        let still_unknown = t.snapshot(tick(100_000)).unwrap();
        assert_eq!(still_unknown.first_update_timed_out, expired);
        assert_eq!(still_unknown.outcome, Outcome::Unknown);
        assert_eq!(
            still_unknown.unresolved(),
            Some(Unresolved::AwaitingTerminal)
        );
        writes.assert_one(&c, &key);
    }
}

#[test]
fn only_the_frozen_attempt_can_finish_and_terminal_is_immutable() {
    let s = scope("opencode");
    let (mut c, mut t) = ready(&s, Duration::from_millis(10));
    let key = attempt(&s);
    let mut writes = Prompts::default();
    writes.submit(&mut t, &key, 20);
    let n = c.receive(&s, &raw(message())).unwrap();
    for change in [
        |k: &mut AttemptRef| k.request = json!("3"),
        |k: &mut AttemptRef| k.request = json!(4),
        |k: &mut AttemptRef| k.session = "other".into(),
        |k: &mut AttemptRef| k.attempt = "other".into(),
        |k: &mut AttemptRef| k.config = "other".into(),
        |k: &mut AttemptRef| k.scope.client = "opencode2".into(),
        |k: &mut AttemptRef| k.scope.account = "bob".into(),
        |k: &mut AttemptRef| k.scope.profile = "other".into(),
        |k: &mut AttemptRef| k.scope.instance = "other".into(),
        |k: &mut AttemptRef| k.scope.generation += 1,
        |k: &mut AttemptRef| k.scope.connection += 1,
        |k: &mut AttemptRef| k.scope.chat = "other".into(),
    ] {
        let mut other = key.clone();
        change(&mut other);
        assert!(t.update(tick(21), &other, &n).is_err());
        assert!(t.terminal(tick(22), &other, Terminal::EndTurn).is_err());
    }
    let pending = t.snapshot(tick(23)).unwrap();
    assert_eq!(pending.last_stage(), Stage::Submitted);
    assert_eq!(pending.outcome, Outcome::Unknown);
    t.terminal(tick(24), &key, Terminal::Cancelled).unwrap();
    assert_eq!(
        t.terminal(tick(25), &key, Terminal::EndTurn),
        Err(Error::State)
    );
    assert_eq!(t.update(tick(26), &key, &n), Err(Error::State));
    let done = t.snapshot(tick(85_020)).unwrap();
    assert_eq!(done.outcome, Outcome::Candidate(Terminal::Cancelled));
    assert_eq!(done.first_update, None);
    assert_eq!(done.terminal, Some(Duration::from_millis(24)));
    assert!(!done.first_update_timed_out);
    writes.assert_one(&c, &key);
}

#[test]
fn setup_order_and_clock_regressions_cannot_manufacture_or_overwrite_a_stage() {
    let s = scope("opencode");
    let mut c = new(&s, Open::New);
    assert!(matches!(
        Timing::new(&c, tick(0), Duration::ZERO),
        Err(Error::Malformed)
    ));
    let mut t = Timing::new(&c, tick(0), Duration::from_secs(1)).unwrap();
    assert_eq!(
        t.snapshot(tick(0)).unwrap().unresolved(),
        Some(Unresolved::AwaitingHandshake)
    );
    let init = c.receive(&s, &raw(init())).unwrap();
    c.open().unwrap();
    let opened = c.receive(&s, &raw(opened())).unwrap();
    assert_eq!(t.setup(tick(5), &opened), Err(Error::State));
    assert_eq!(t.setup(Duration::ZERO, &init), Err(Error::State));
    t.setup(tick(10), &init).unwrap();
    assert_eq!(t.setup(tick(9), &opened), Err(Error::State));
    let key = attempt(&s);
    assert!(t
        .record_write(tick(11), &key, WriteEvidence::Written)
        .is_err());
    let handshake_only = t.snapshot(tick(85_010)).unwrap();
    assert_eq!(
        handshake_only.unresolved(),
        Some(Unresolved::AwaitingSession)
    );
    assert_eq!(handshake_only.outcome, Outcome::Pending);
    assert!(!handshake_only.first_update_timed_out);
    t.setup(tick(85_011), &opened).unwrap();
    for invalid in [json!(1), json!(2), json!(""), json!(null), json!([3])] {
        let wrong = AttemptRef {
            request: invalid,
            ..key.clone()
        };
        assert_eq!(
            t.record_write(tick(85_012), &wrong, WriteEvidence::Written),
            Err(Error::Malformed)
        );
    }
    assert_eq!(
        t.snapshot(tick(85_012)).unwrap().unresolved(),
        Some(Unresolved::AwaitingWrite)
    );
    let mut writes = Prompts::default();
    writes.submit(&mut t, &key, 85_020);
    let n = c.receive(&s, &raw(message())).unwrap();
    assert_eq!(t.update(tick(85_019), &key, &n), Err(Error::State));
    let timeout = t.snapshot(tick(86_020)).unwrap();
    assert_eq!(
        t.terminal(tick(86_019), &key, Terminal::EndTurn),
        Err(Error::State)
    );
    assert_eq!(t.snapshot(tick(86_020)).unwrap(), timeout);
    assert_eq!(timeout.unresolved(), Some(Unresolved::FirstUpdateTimeout));
    writes.assert_one(&c, &key);
}

#[test]
fn only_positive_zero_write_evidence_proves_not_sent() {
    let s = scope("opencode");
    let key = attempt(&s);
    for evidence in [WriteEvidence::NoBytesWritten, WriteEvidence::Uncertain] {
        let (c, mut t) = ready(&s, Duration::from_millis(10));
        t.record_write(tick(15), &key, evidence).unwrap();
        let p = t.snapshot(tick(85_015)).unwrap();
        assert_eq!(p.last_stage(), Stage::Opened);
        assert!(!p.first_update_timed_out);
        assert_eq!(p.submitted, None);
        assert_eq!(
            t.record_write(tick(85_016), &key, WriteEvidence::Written),
            Err(Error::Duplicate)
        );
        if evidence == WriteEvidence::NoBytesWritten {
            assert_eq!(p.outcome, Outcome::NotSent);
            assert_eq!(p.unresolved(), None);
            assert_eq!(
                t.terminal(tick(85_017), &key, Terminal::EndTurn),
                Err(Error::State)
            );
        } else {
            assert_eq!(p.outcome, Outcome::Unknown);
            assert_eq!(p.unresolved(), Some(Unresolved::UncertainWrite));
            t.terminal(tick(85_017), &key, Terminal::Failed).unwrap();
            assert_eq!(
                t.snapshot(tick(85_018)).unwrap().outcome,
                Outcome::Candidate(Terminal::Failed)
            );
        }
        assert_eq!(c.sent().len(), 2);
    }
}

#[test]
fn replay_other_connections_and_model_updates_do_not_resolve_silence() {
    let s = scope("opencode");
    let mut c = new(&s, load());
    let mut t = Timing::new(&c, tick(0), Duration::from_millis(10)).unwrap();
    t.setup(tick(2), &c.receive(&s, &raw(init())).unwrap())
        .unwrap();
    c.open().unwrap();
    let history = c.receive(&s, &raw(message())).unwrap();
    t.setup(tick(4), &c.receive(&s, &raw(opened())).unwrap())
        .unwrap();
    let key = attempt(&s);
    let mut writes = Prompts::default();
    writes.submit(&mut t, &key, 5);
    assert_eq!(t.update(tick(6), &key, &history), Err(Error::State));
    let other = Scope {
        connection: 2,
        ..s.clone()
    };
    let foreign = live(&other).receive(&other, &raw(message())).unwrap();
    assert_eq!(t.update(tick(7), &key, &foreign), Err(Error::Origin));
    let change =
        update(json!({"sessionUpdate":"config_option_update","configOptions":config("mock/two")}));
    let config_event = c.receive(&s, &raw(change)).unwrap();
    assert_eq!(
        t.update(tick(8), &key, &config_event),
        Err(Error::Unsupported)
    );
    assert_eq!(c.models(&s, CWD).unwrap().selected, "mock/two");
    assert_eq!(c.disconnect(), Error::Unknown);
    assert_eq!(c.receive(&s, &raw(message())), Err(Error::Unknown));
    let lost = t.snapshot(tick(15)).unwrap();
    assert_eq!(lost.outcome, Outcome::Unknown);
    assert_eq!(lost.unresolved(), Some(Unresolved::FirstUpdateTimeout));
    assert_eq!(lost.first_update, None);
    assert_eq!(c.sent().len(), 2);
    writes.assert_one(&c, &key);
}
