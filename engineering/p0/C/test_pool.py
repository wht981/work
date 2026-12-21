"""C3 pool acceptance examples. Synthetic IDs and in-memory effects only."""
from dataclasses import dataclass, replace
import unittest


@dataclass(frozen=True)
class Instance:
    slot: str
    generation: int
    profile: str = 'fixture'  # opaque source + identity + profile in these examples


@dataclass(frozen=True)
class Run:
    service: Instance
    thread: str
    chat: str
    attempt: str  # one pre-authorized attempt, bound to one revision


@dataclass(frozen=True)
class Approval:
    run: Run
    turn: str
    request: int
    item: str
    action: str


FIRST = Instance('one', 1)
OTHER = Instance('two', 1)
A = Run(FIRST, 'thread-a', 'chat-a', 'attempt-a')
B = Run(FIRST, 'thread-b', 'chat-b', 'attempt-b')
C = Run(OTHER, 'thread-c', 'chat-c', 'attempt-c')
ASK = Approval(A, 'turn-a', 7, 'item-a', 'synthetic command')


class Example:
    """A serialized trace, not a pool or a JSON-RPC implementation."""
    def __init__(self):
        self.owners = {}
        self.sent = set()
        self.receipts = {}
        self.pending = {}
        self.seen = set()
        self.out = []
        self.inbox = []
        self.stopping = set()
        self.terminal = set()
        self.lost = set()
        self.focus = None

    def send_once(self, run):
        key = run.service.profile, run.thread
        if key in self.owners or run.attempt in self.sent or run.service in self.lost:
            return
        self.owners[key] = run
        self.sent.add(run.attempt)
        self.out.append(('turn/start', run))

    def active(self, run, turn):
        return (bool(turn) and run not in self.terminal and self.receipts.get(run) == turn
                and self.owners.get((run.service.profile, run.thread)) == run
                and run.service not in self.lost)

    def event(self, service, thread, turn, kind, request=None, item=None, action=None):
        run = self.owners.get((service.profile, thread))
        if not run or run.service != service or not self.active(run, turn):
            return
        if kind == 'approval':
            key = service, request
            if (type(request) is not int or not item or not action
                    or key in self.seen or run in self.stopping):
                return
            self.seen.add(key)
            self.pending[key] = Approval(run, turn, request, item, action)
        elif kind in ('completed', 'interrupted'):
            self.terminal.add(run)
            self.clear(run)
        elif kind != 'delta':
            return
        self.inbox.append((run.chat, kind))

    def decide(self, chat, ask):
        key = ask.run.service, ask.request
        if (chat == ask.run.chat and self.active(ask.run, ask.turn)
                and ask.run not in self.stopping and self.pending.get(key) == ask):
            del self.pending[key]
            self.out.append(('reply', ask, 'decline'))  # explicit synthetic human decision

    def stop(self, chat, run, turn):
        if chat == run.chat and self.active(run, turn) and run not in self.stopping:
            self.stopping.add(run)
            self.out.append(('turn/interrupt', run.service, run.thread, turn))

    def clear(self, run):
        self.stopping.discard(run)
        self.pending = {k: a for k, a in self.pending.items() if a.run != run}

    def lost_instance(self, service):
        self.lost.add(service)
        for run in self.owners.values():
            if run.service == service:
                self.clear(run)
        # Keep reservations, including attempts that never received an acknowledgement.

    def reconcile(self, run, new, observed_thread, observed_turn, status):
        if (run.service not in self.lost or run not in self.receipts
                or new.slot != run.service.slot or new.profile != run.service.profile
                or new.generation <= run.service.generation or new in self.lost):
            return 'unknown'
        self.out.append(('thread/read', new, run.thread))
        if observed_thread != run.thread:
            return 'unknown'
        self.out.append(('thread/turns/list', new, run.thread))
        if observed_turn != self.receipts[run] or status not in ('interrupted', 'completed'):
            return 'unknown'
        return 'reported-' + status


class PoolBoundaryTests(unittest.TestCase):
    def setUp(self):
        self.core = Example()

    def open_pair(self):
        for run, turn in [(A, 'turn-a'), (B, 'turn-b')]:
            self.core.send_once(run)
            self.core.receipts[run] = turn

    def ask(self, a=ASK):
        self.core.event(a.run.service, a.run.thread, a.turn, 'approval',
                        a.request, a.item, a.action)

    def test_unbound_event_does_not_claim_or_send(self):
        c = self.core
        c.focus = B.chat
        self.ask()
        self.assertEqual((c.owners, c.inbox, c.out), ({}, [], []))

    def test_focus_switch_then_stop_b_keeps_a_and_its_approval(self):
        c = self.core
        self.open_pair()
        c.focus = A.chat
        c.event(FIRST, A.thread, 'turn-a', 'delta')
        c.focus = B.chat
        c.event(FIRST, B.thread, 'turn-b', 'delta')
        self.ask()
        c.decide(B.chat, ASK)
        c.stop(B.chat, A, 'turn-a')
        c.stop(B.chat, B, 'turn-a')
        c.stop(B.chat, B, '')
        c.stop(B.chat, B, 'turn-b')
        c.stop(B.chat, B, 'turn-b')
        self.assertTrue(c.active(B, 'turn-b'))  # interrupt request is not final
        c.event(FIRST, B.thread, 'turn-b', 'interrupted')
        self.assertFalse(c.active(B, 'turn-b'))
        c.event(FIRST, B.thread, 'turn-b', 'delta')
        c.event(FIRST, B.thread, 'turn-b', 'approval', 8, 'item-b', 'late')
        c.stop(B.chat, B, 'turn-b')
        self.assertTrue(c.active(A, 'turn-a'))
        self.assertEqual(list(c.pending.values()), [ASK])
        c.decide(A.chat, ASK)
        c.event(FIRST, A.thread, 'turn-a', 'delta')
        c.event(FIRST, A.thread, 'turn-a', 'completed')
        self.assertEqual(c.inbox, [(A.chat, 'delta'), (B.chat, 'delta'), (A.chat, 'approval'),
                                   (B.chat, 'interrupted'), (A.chat, 'delta'), (A.chat, 'completed')])
        self.assertEqual(c.out, [('turn/start', A), ('turn/start', B),
                                 ('turn/interrupt', FIRST, B.thread, 'turn-b'),
                                 ('reply', ASK, 'decline')])

    def test_same_request_id_on_two_instances_never_crosses(self):
        c = self.core
        self.open_pair()
        c.send_once(C)
        c.receipts[C] = 'turn-c'
        other = replace(ASK, run=C, turn='turn-c')
        self.ask()
        self.ask(other)
        c.decide(C.chat, ASK)
        c.decide(A.chat, replace(ASK, action='changed'))
        c.decide(A.chat, replace(ASK, item='foreign'))
        c.decide(A.chat, ASK)
        c.decide(A.chat, ASK)
        self.ask()
        self.assertEqual(list(c.pending.values()), [other])
        self.assertEqual(c.out[3:], [('reply', ASK, 'decline')])
        self.assertEqual(c.inbox, [(A.chat, 'approval'), (C.chat, 'approval')])

    def test_reused_request_number_after_restart_cannot_take_old_decision(self):
        c = self.core
        self.open_pair()
        self.ask()
        c.lost_instance(FIRST)
        new = replace(FIRST, generation=2)
        fresh = replace(C, service=new)  # separately authorized, unrelated thread
        c.send_once(fresh)
        c.receipts[fresh] = 'turn-c'
        current = replace(ASK, run=fresh, turn='turn-c')
        self.ask(current)
        c.decide(A.chat, ASK)
        self.assertEqual(list(c.pending.values()), [current])
        c.decide(C.chat, current)
        self.assertEqual(c.out[2:], [('turn/start', fresh), ('reply', current, 'decline')])

    def test_unknown_wrong_source_or_stale_event_never_reaches_focus(self):
        c = self.core
        self.open_pair()
        c.focus = B.chat
        for service in (OTHER, replace(FIRST, generation=0), replace(FIRST, profile='foreign')):
            self.ask(replace(ASK, run=replace(A, service=service)))
        self.ask(replace(ASK, turn='wrong'))
        self.ask(replace(ASK, item=''))
        c.event(FIRST, A.thread, 'turn-a', 'unknown')
        c.event(FIRST, 'missing', 'turn-a', 'delta')
        self.assertEqual((c.inbox, c.pending, c.out), ([], {}, [('turn/start', A), ('turn/start', B)]))

    def test_other_instance_cannot_bypass_owner_or_lost_receipt(self):
        c = self.core
        c.send_once(A)
        c.send_once(A)
        c.send_once(replace(C, thread=A.thread))
        c.lost_instance(FIRST)
        new = replace(FIRST, generation=2)
        c.send_once(replace(A, service=new, attempt='retry'))
        self.assertEqual(c.reconcile(A, new, A.thread, 'guess', 'completed'), 'unknown')
        self.assertEqual(c.out, [('turn/start', A)])

    def test_replacement_only_reads_no_old_reply_interrupt_or_resend(self):
        c = self.core
        self.open_pair()
        self.ask()
        c.lost_instance(FIRST)
        new = replace(FIRST, generation=2)
        c.decide(A.chat, ASK)
        self.ask()
        c.stop(A.chat, A, 'turn-a')
        c.send_once(replace(A, service=new))
        self.assertFalse(c.pending)
        self.assertEqual(c.inbox, [(A.chat, 'approval')])
        self.assertEqual(c.reconcile(A, OTHER, A.thread, 'turn-a', 'completed'), 'unknown')
        self.assertEqual(c.reconcile(A, new, B.thread, 'turn-a', 'completed'), 'unknown')
        for turn, status, expected in [('other', 'completed', 'unknown'),
                                       ('turn-a', 'inProgress', 'unknown'),
                                       ('turn-a', 'interrupted', 'reported-interrupted')]:
            self.assertEqual(c.reconcile(A, new, A.thread, turn, status), expected)
        self.assertEqual(c.reconcile(B, new, B.thread, 'turn-b', 'completed'), 'reported-completed')

        def reads(run):
            return [('thread/read', new, run.thread), ('thread/turns/list', new, run.thread)]

        self.assertEqual(c.out, [('turn/start', A), ('turn/start', B), ('thread/read', new, A.thread)]
                         + reads(A) * 3 + reads(B))


if __name__ == '__main__':
    unittest.main(verbosity=2)
