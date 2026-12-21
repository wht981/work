"""Synthetic protocol excerpts only. No subprocess or external service."""
import unittest

from probe import TARGET, Stop, observe, validate


class ReadTests(unittest.TestCase):
    def setUp(self):
        self.sent = []
        self.replies = {
            'initialize': {'userAgent': 'synthetic'},
            'thread/read': {'thread': {'id': TARGET, 'status': {'type': 'notLoaded'}}},
            'thread/turns/list': {'data': [{'id': 'turn-C', 'status': 'completed'}],
                                  'nextCursor': 'older-B'},
            'thread/items/list': {'data': [{'turnId': 'turn-C', 'item': {
                'type': 'agentMessage', 'id': 'item-C', 'text': '建议保留回车'}}]},
        }

    def exchange(self, msg):
        self.sent.append(msg)
        if 'id' not in msg:
            return None
        value = self.replies[msg['method']]
        if isinstance(value, Exception):
            raise value
        return {'id': msg['id'], 'result': value}

    def read(self, allowed=True):
        return observe(self.exchange, allowed, 'turn-C')

    def methods(self):
        return [m['method'] for m in self.sent]

    def test_selected_history_only(self):
        self.assertEqual(self.read(), 'completed')
        self.assertEqual(self.methods(), ['initialize', 'initialized', 'thread/read',
                                          'thread/turns/list', 'thread/items/list'])
        self.assertEqual(self.sent[2]['params'], {'threadId': TARGET})
        self.assertEqual(self.sent[3]['params']['itemsView'], 'notLoaded')
        self.assertEqual(self.sent[4]['params']['turnId'], 'turn-C')
        self.assertTrue(all(m['params']['threadId'] == TARGET for m in self.sent[2:]))

    def test_permission_before_handshake(self):
        with self.assertRaises(Stop):
            self.read(False)
        self.assertEqual(self.sent, [])

    def test_foreign_thread_or_late_turn(self):
        self.replies['thread/read']['thread']['id'] = 'other-project'
        with self.assertRaises(Stop):
            self.read()
        self.assertEqual(len(self.sent), 3)
        self.replies['thread/read']['thread']['id'] = TARGET
        self.replies['thread/turns/list']['data'][0]['id'] = 'turn-B'
        with self.assertRaises(Stop):
            self.read()
        self.assertNotIn('thread/items/list', self.methods())

    def test_item_from_another_turn(self):
        self.replies['thread/items/list']['data'][0]['turnId'] = 'turn-B'
        with self.assertRaises(Stop):
            self.read()
        self.assertEqual(len(self.sent), 5)

    def test_offline_no_replay(self):
        self.replies['thread/turns/list'] = EOFError()
        with self.assertRaises(EOFError):
            self.read()
        self.assertEqual(self.methods(), ['initialize', 'initialized', 'thread/read',
                                          'thread/turns/list'])

    def test_server_requests_errors_and_misordered_replies(self):
        for bad in [{'id': 2, 'method': 'item/commandExecution/requestApproval', 'params': {}},
                    {'id': 2, 'error': {'code': -32601}}, {'id': 9, 'result': {}},
                    {'method': 'turn/started', 'params': {}}]:
            def inject(msg):
                reply = self.exchange(msg)
                return bad if msg['method'] == 'thread/read' else reply
            self.sent.clear()
            with self.assertRaises(Stop):
                observe(inject, True, 'turn-C')
            self.assertEqual(self.methods(), ['initialize', 'initialized', 'thread/read'])

    def test_waiting_or_unconfirmed_turn_does_not_fetch_items(self):
        for state in ('inProgress', 'failed', 'interrupted', 'future'):
            self.sent.clear()
            self.replies['thread/read']['thread']['status'] = {
                'type': 'active', 'activeFlags': ['waitingOnApproval', 'waitingOnUserInput']}
            self.replies['thread/turns/list']['data'][0]['status'] = state
            with self.assertRaises(Stop):
                self.read()
            self.assertEqual(self.methods(), ['initialize', 'initialized', 'thread/read',
                                              'thread/turns/list'])

    def test_full_read_and_wrong_target_denied(self):
        for params in [{'threadId': TARGET, 'includeTurns': True}, {'threadId': 'other'}]:
            with self.assertRaises(Stop):
                validate({'method': 'thread/read', 'id': 2, 'params': params})

    def test_forbidden_frames(self):
        for method in ['thread/resume', 'thread/start', 'thread/fork', 'turn/start',
                       'turn/steer', 'turn/interrupt', 'command/exec', 'account/read',
                       'thread/readState/update', 'future/method']:
            with self.assertRaises(Stop):
                validate({'id': 1, 'method': method, 'params': {}})
        with self.assertRaises(Stop):
            validate({'id': 2, 'result': {'decision': 'accept'}})


if __name__ == '__main__':
    unittest.main(verbosity=2)
