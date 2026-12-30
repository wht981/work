use super::{state, AttemptState, Example, SendVerdict, Wire, CLOCK};
use records::dispatch::*;

struct Pause<'a> {
    example: &'a Example,
    after_start: bool,
    wire: Wire,
}

impl Pause<'_> {
    fn pause(&self) {
        let ex = self.example;
        let paused = state(&ex.db, &ex.s, &ex.bot, "disabled");
        assert_eq!(paused.state, "disabled");
    }
}

impl ExecutionPort for Pause<'_> {
    fn acquire(&mut self, req: &AcquireRequest) -> Option<Lease> {
        let lease = self.wire.acquire(req);
        if !self.after_start {
            self.pause();
        }
        lease
    }
    fn start(&mut self, lease: &Lease, req: &StartRequest) -> StartAck {
        let result = self.wire.start(lease, req);
        if self.after_start {
            self.pause();
        }
        result
    }
    fn send(&mut self, _: &Lease, _: &SendRequest) -> SendAck {
        panic!("paused Bot sent a message")
    }
    fn release(&mut self, lease: &Lease) {
        self.wire.release(lease)
    }
    fn answer_approval(&mut self, _: &ApprovalAnswerRequest) -> AnswerAck {
        panic!("no approval")
    }
    fn stop(&mut self, _: &StopRequest) -> StopAck {
        panic!("no implicit stop")
    }
    fn return_result(&mut self, _: &ToolReturnRequest) -> ReturnAck {
        panic!("no tool")
    }
}

#[test]
fn pause_after_registration_releases_lease_without_sending() {
    for after_start in [false, true] {
        let mut ex = Example::new();
        let t = ex.turn(1, "A");
        let grant = ex.grant(&t);
        let mut port = Pause {
            example: &ex,
            after_start,
            wire: Wire::default(),
        };
        let result = ex
            .db
            .open()
            .with_chat(&ex.s, CLOCK, Some(&mut port), None, |c| {
                c.send_message(&ex.s.chat_auth(), &t.req).unwrap()
            });
        let expected = if after_start {
            AttemptState::Unknown
        } else {
            AttemptState::NotSent
        };
        assert_eq!(result, SendVerdict::Attempt(expected));
        assert_eq!(port.wire.counts(), [1, usize::from(after_start), 0, 1]);
        ex.assert_pin(&t, 1, &grant);
        assert_eq!(
            ex.db.count("SELECT writer_held FROM dispatch_run"),
            i64::from(after_start)
        );
        assert_eq!(
            ex.db.count("SELECT writer FROM chat_attempts"),
            i64::from(after_start)
        );
    }
}
