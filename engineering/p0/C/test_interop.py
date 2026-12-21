"""Executable examples for 00. An in-memory fake, never connected to a transport."""
import threading
import unittest
from concurrent.futures import ThreadPoolExecutor

SCOPE = ('codex', 'host', 'account', 'profile', 'thread-A')
ATTEMPT = ('attempt-3', 'C')
TURN = 'rollout-2'


class Example:
    """One pre-authorized synthetic attempt. Count decisions at its fake outbound edge."""
    def __init__(self):
        self.lock = threading.Lock()
        self.owner = None
        self.epoch = 0
        self.sent = []
        self.confirmed = None
        self.state = 'ready'
        self.waiting = set()

    def claim(self, writer):
        with self.lock:
            if self.owner is not None or self.state != 'ready':
                return None
            self.epoch += 1
            self.owner = (writer, self.epoch)
            return self.owner

    def dispatch(self, lease, scope=SCOPE, attempt=ATTEMPT):
        with self.lock:
            if not lease or lease != self.owner or scope != SCOPE or attempt != ATTEMPT:
                return
            if self.state != 'ready':
                return
            self.state = 'unknown'  # record before the simulated send, including lost receipts
            self.sent.append((scope, attempt, 'turn/start'))

    def observe(self, source, scope, turn, status):
        if scope != SCOPE or turn != self.confirmed or not turn:
            return
        if source == 'live' and self.owner and self.state != 'terminal':
            if status in ('waitingOnApproval', 'waitingOnUserInput'):
                self.waiting.add(status)
            elif status == 'completed':
                self.state = 'terminal'
                self.waiting.clear()
        elif source == 'snapshot' and self.state == 'unknown' and status == 'completed':
            self.state = 'reported'  # verify external effects separately

    def disconnect(self):
        self.owner = None
        self.waiting.clear()
        if self.state not in ('ready', 'terminal', 'reported'):
            self.state = 'unknown'


class InteropTests(unittest.TestCase):
    def setUp(self):
        self.fake = Example()

    def test_concurrent_claim_one_write(self):
        barrier = threading.Barrier(2)

        def race(writer):
            barrier.wait(timeout=3)
            self.fake.dispatch(self.fake.claim(writer))

        with ThreadPoolExecutor(max_workers=2) as workers:
            list(workers.map(race, ['left', 'right']))
        self.assertEqual(self.fake.sent, [(SCOPE, ATTEMPT, 'turn/start')])

    def test_old_window_after_reclaim_wrong_scope_or_revision(self):
        old = self.fake.claim('window')
        self.fake.disconnect()
        new = self.fake.claim('window')
        self.fake.dispatch(old)
        self.fake.dispatch(new, attempt=('attempt-3', 'B'))
        self.fake.dispatch(new, scope=(*SCOPE[:-1], 'thread-B'))
        self.assertEqual(self.fake.sent, [])
        self.fake.dispatch(new)
        self.assertEqual(len(self.fake.sent), 1)

    def test_lost_receipt_no_new_writer_no_resend(self):
        lease = self.fake.claim('first')
        self.fake.dispatch(lease)
        self.fake.disconnect()
        self.fake.observe('snapshot', SCOPE, TURN, 'completed')
        self.fake.dispatch(lease)
        self.assertIsNone(self.fake.claim('second'))
        self.assertEqual((self.fake.state, len(self.fake.sent)), ('unknown', 1))

    def test_replay_is_not_live_or_a_recovery_instruction(self):
        self.fake.confirmed = TURN
        for status in ('waitingOnApproval', 'completed', 'missing', 'archived', 'unsupported'):
            self.fake.observe('replay', SCOPE, TURN, status)
        self.assertEqual((self.fake.state, self.fake.sent, self.fake.waiting), ('ready', [], set()))
        self.assertIsNone(self.fake.owner)

    def test_readback_needs_scope_and_turn(self):
        self.fake.dispatch(self.fake.claim('first'))
        self.fake.confirmed = TURN
        self.fake.disconnect()
        for i in range(len(SCOPE)):
            other = (*SCOPE[:i], 'other', *SCOPE[i + 1:])
            self.fake.observe('snapshot', other, TURN, 'completed')
        self.fake.observe('snapshot', SCOPE, 'late-B', 'completed')
        self.fake.observe('live', SCOPE, TURN, 'completed')
        self.assertEqual(self.fake.state, 'unknown')
        self.fake.observe('snapshot', SCOPE, TURN, 'completed')
        self.assertEqual((self.fake.state, len(self.fake.sent)), ('reported', 1))

    def test_live_flags_once_and_no_implicit_approval(self):
        self.fake.dispatch(self.fake.claim('first'))
        self.fake.confirmed = TURN
        for flag in ['waitingOnApproval', 'waitingOnUserInput', 'waitingOnApproval']:
            self.fake.observe('live', SCOPE, TURN, flag)
        self.assertEqual(len(self.fake.waiting), 2)
        self.fake.observe('live', SCOPE, TURN, 'completed')
        self.fake.observe('live', SCOPE, TURN, 'waitingOnApproval')
        self.fake.disconnect()
        self.assertEqual((self.fake.state, self.fake.waiting, len(self.fake.sent)),
                         ('terminal', set(), 1))


if __name__ == '__main__':
    unittest.main(verbosity=2)
