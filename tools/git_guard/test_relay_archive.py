"""No system Git changes, shared ledger access or real GitHub requests."""
import copy
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import relay
import relay_archive as archive


class Deferred(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.addCleanup(patch.stopall)
        patch.object(relay, 'location', return_value=Path(tmp.name) / 'relay').start()
        self.ids = [str(i) * 8 + '-abcd-1234-5678-abcdef123456' for i in range(7)]
        self.actor = patch.object(relay, 'identity', return_value=self.ids[0]).start()
        source, target, fix = self.branches = ['fix/1-source', 'fix/2-target', 'fix/3-receipts']
        self.heads = dict(zip(self.branches, ['a'*40, 'b'*40, 'c'*40]))
        self.remote = dict(self.heads, main='e'*40)
        self.pulls = {b: [dict(state='closed')] for b in self.branches}
        self.main = patch.object(archive, 'main_head', return_value=self.remote['main']).start()
        patch.object(relay, 'head', side_effect=self.heads.__getitem__).start()
        self.ancestry = patch.object(archive, 'ancestor', return_value=True).start()
        self.online = patch.object(archive.preview, 'online_state', return_value=(self.remote, self.pulls)).start()
        self.rows = {b: dict(pr=i, landed=str(i)*40, delivery='squash')
                     for i, b in enumerate(self.branches, 1)}
        patch.object(archive.preview, 'inspect', side_effect=lambda b, *_: self.rows[b]).start()
        self.api = patch.object(archive.preview, 'api', side_effect=lambda route: dict(
            number=int(route.split('/')[1]), state='closed', state_reason='completed')).start()
        self.a = SimpleNamespace(cmd='archive-nominate', id='1-2-late', rev=3, sha='b'*40,
                                 fix=fix, landed='3'*40, reviewer=self.ids[4])
        with relay.ledger(True) as data:
            for i, b in enumerate([None] + self.branches):
                relay.bind(data, i, b, self.ids[i])
            data['cases'][self.a.id] = dict(source=source, target=target, level='note', events=[
                dict(action=action, sha='d'*40, note='延期至 #3')
                for action in ('report', 'defer', 'agree')])
        self.before = self.read()

    def read(self):
        with relay.ledger() as data:
            return data

    def verify(self, actor=4):
        self.actor.return_value = self.ids[actor]
        archive.execute(SimpleNamespace(cmd='archive-verify', id=self.a.id, rev=3, sha=self.a.sha,
                                        fix=self.a.fix, landed=self.a.landed, note='复跑错版零写，重放未增发'))

    def test_append_once(self):
        archive.execute(self.a)
        self.assertEqual(self.read()['cases'], self.before['cases'])
        self.verify()
        data = self.read()
        last = data['cases'][self.a.id]['events'].pop()
        self.assertEqual(data.pop('nominations'), {})
        self.assertEqual(data, self.before)
        self.assertEqual((last['sha'], last['action']), ('b'*40, 'agree'))
        self.assertEqual(last['archive']['plan']['reviewer'], self.ids[4])
        self.assertEqual(last['archive']['receipts'][self.a.fix]['landed'], '3'*40)
        with self.assertRaises(SystemExit):
            self.verify()

    def test_wrong_parties_or_missing_nomination(self):
        with self.assertRaises(SystemExit):
            self.verify()
        with relay.ledger(True) as data:
            data['handoffs'] = [dict(branch=self.a.fix, previous=self.ids[6], successor=self.ids[3])]
        for i in (0, 1, 2, 3, 6):
            self.a.reviewer = self.ids[i]
            self.actor.return_value = self.ids[0]
            with self.assertRaises(SystemExit):
                archive.execute(self.a)
        self.a.reviewer = self.ids[4]
        archive.execute(self.a)
        with self.assertRaises(SystemExit):
            self.verify(5)
        self.actor.return_value = self.ids[5]
        with self.assertRaises(SystemExit):
            archive.execute(self.a)

    def test_earlier_partial_participants_cannot_be_nominated_or_sign(self):
        for n in (1, 2, 3):
            for field in ('retired', 'handoffs'):
                with self.subTest(issue=n, history=field):
                    with relay.ledger(True) as data:
                        data.clear()
                        data.update(copy.deepcopy(self.before))
                    self.actor.return_value = self.ids[0]
                    archive.execute(self.a)
                    old = f'fix/{n}-partial'
                    with relay.ledger(True) as data:
                        if field == 'retired':
                            data[field] = {old: self.ids[4]}
                        else:
                            data[field] = [dict(branch=old, previous=self.ids[4], successor=self.ids[5])]
                    with self.assertRaises(SystemExit):
                        self.verify()
                    self.actor.return_value = self.ids[0]
                    with self.assertRaises(SystemExit):
                        archive.execute(self.a)
                    self.assertEqual(self.read()['cases'], self.before['cases'])

    def test_only_stale_agreed_deferral(self):
        for field, changes in ((None, dict(level='block')), (-1, dict(action='pass')),
                               (-2, dict(action='reject')), (-1, dict(note='延期至 #30')),
                               (-2, dict(sha='0'*40))):
            data = copy.deepcopy(self.before)
            item = data['cases'][self.a.id]
            (item if field is None else item['events'][field]).update(changes)
            with self.assertRaises(SystemExit):
                archive.scope(data, self.a)
        self.a.sha = 'd'*40
        with self.assertRaises(SystemExit):
            archive.scope(self.before, self.a)

    def test_live_evidence(self):
        for field, obj, bad in [('main', self.remote, 'd'*40), (self.a.fix, self.remote, None),
                                ('landed', self.rows[self.a.fix], '4'*40),
                                ('state', self.pulls[self.a.fix][0], 'open'),
                                ('delivery', self.rows[self.branches[0]], 'partial')]:
            with patch.dict(obj, {field: bad}), self.assertRaises(SystemExit):
                archive.execute(self.a)
        self.api.side_effect = OSError('offline')
        with self.assertRaises(SystemExit):
            archive.execute(self.a)
        self.assertEqual(self.read(), self.before)

    def test_receipt_and_version_drift(self):
        archive.execute(self.a)
        with patch.dict(self.rows[self.a.fix], pr=8), self.assertRaises(SystemExit):
            self.verify()
        self.main.return_value = 'f'*40
        with self.assertRaises(SystemExit):
            self.verify()
        self.assertEqual(self.read()['cases'], self.before['cases'])

    def test_concurrent_change(self):
        archive.execute(self.a)

        def change():
            with relay.ledger(True) as data:
                data['cases'][self.a.id]['events'][0]['note'] = '并发变化'
            return self.remote, self.pulls

        self.online.side_effect = change
        with self.assertRaises(SystemExit):
            self.verify()
        self.assertEqual(len(self.read()['cases'][self.a.id]['events']), 3)
