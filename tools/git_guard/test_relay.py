import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import relay
from issues import verify_pr


class Relay(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(('GIT_', 'CODEX_'))}
        self.env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM='1')
        self.src, self.dst = 'test/77-check', 'feature/13-app'
        self.a, self.b = 'a'*40, 'b'*40
        self.thread = '12345678-abcd-1234-5678-abcdef123456'

    def call(self, path, *args, bad=False, thread=None):
        env = self.env if not thread else dict(self.env, CODEX_THREAD_ID=thread)
        p = subprocess.run(args, cwd=path, env=env, text=True, capture_output=True)
        self.assertEqual(p.returncode != 0, bad, p.stderr + p.stdout)
        return (p.stderr if bad else p.stdout).strip()

    def test_linked_worktrees_and_main_hook(self):
        root = self.root
        self.call(root, 'git', 'init', '-qb', 'main')
        self.call(root, 'git', '-c', 'user.name=x', '-c', 'user.email=x@example.org',
                  'commit', '-qm', 'base', '--allow-empty')
        sha = self.call(root, 'git', 'rev-parse', 'HEAD')
        paths = [root / 'tester', root / 'owner']
        tool = Path(relay.__file__)
        for path, branch, owner in zip(paths, (self.src, self.dst), ('tester', 'owner')):
            self.call(root, 'git', 'worktree', 'add', '-qb', branch, str(path))
            self.call(path, sys.executable, '-EsB', str(tool.with_name('lifecycle.py')), 'start',
                      '--offline', '--owner', owner, '--goal', 'test', '--acceptance', 'test',
                      '--scope', owner + '/', thread=self.thread if owner == 'owner' else None)
        def cli(path, *args, **kwargs):
            return self.call(path, sys.executable, '-EsB', str(tool), *args, **kwargs)
        src, dst = paths
        args = ('report', '13', 'lost', 'block', sha, 'untrusted payload')
        key = cli(src, *args)
        self.assertEqual(cli(src, *args), key)
        self.assertIn('同名', cli(src, *args[:-1], 'another note', bad=True))
        pending = json.loads(cli(root, 'due'))
        self.assertEqual(len(pending), 1)
        m = pending[0]
        self.assertEqual(m['thread'], self.thread)
        self.assertNotIn('payload', str(pending))
        self.assertIn(key, cli(root, 'inbox', thread=self.thread))
        self.assertIn('不匹配', cli(root, 'sent', m['token'], 'wrong', bad=True))
        cli(root, 'sent', m['token'], self.thread)
        self.assertEqual(json.loads(cli(root, 'due')), [])
        self.assertIn(key, cli(dst, 'inbox'))
        self.assertIn('未通过', cli(dst, 'gate', bad=True))
        self.assertIn('归属', cli(dst, 'reply', key, '1', 'fixed', sha, 'tests', bad=True, thread=self.thread[::-1]))
        cli(dst, 'reply', key, '1', 'fixed', sha, 'tests')
        self.assertIn(key, cli(src, 'inbox'))
        self.assertIn('独立', cli(dst, 'reply', key, '2', 'pass', sha, 'self', bad=True))
        cli(src, 'reply', key, '2', 'fail', sha, 'still fails')
        self.assertIn('未通过', cli(dst, 'gate', bad=True))
        cli(dst, 'reply', key, '3', 'fixed', sha, 'new evidence')
        cli(src, 'reply', key, '4', 'pass', sha, 'independently tested')
        self.assertEqual(cli(dst, 'gate'), 'Work-Relay: #13 ' + sha + ' clear')
        self.assertEqual(len(json.loads(cli(root, 'show', key))['events']), 5)

    @patch('relay.head')
    def test_stale_duplicate_and_dispute(self, head):
        head.return_value = self.a
        item = dict(source=self.src, target=self.dst, level='block', events=[dict(action='report', sha=self.a)])
        relay.update(item, self.dst, 1, 'reject', self.a, 'reason')
        with self.assertRaises(SystemExit):
            relay.update(item, self.src, 2, 'agree', self.a, 'agree')
        relay.update(item, self.dst, 2, 'fixed', self.a, 'done')
        relay.update(item, self.dst, 2, 'fixed', self.a, 'done')
        with self.assertRaises(SystemExit):
            relay.update(item, self.dst, 2, 'reject', self.a, 'oops')
        relay.update(item, self.src, 3, 'pass', self.a, 'verified')
        head.return_value = self.b
        self.assertEqual(relay.state(item, self.b), 'stale')
        with self.assertRaises(SystemExit):
            relay.gate({'cases': {'x': item}}, self.dst, self.b)
        with self.assertRaises(SystemExit):
            relay.update(item, self.src, 4, 'pass', self.a, 'stale')
        relay.update(item, self.dst, 4, 'fixed', self.b, 'updated')
        with self.assertRaises(SystemExit):
            relay.update(item, self.src, 5, 'pass', self.a, 'stale')

    def test_atomic_abort_and_missing_ledger(self):
        with patch('relay.location', return_value=self.root):
            with relay.ledger(True) as data:
                relay.bind(data, 77, self.src, self.thread)
            with self.assertRaises(ValueError), relay.ledger(True) as data:
                data['routes'].clear()
                raise ValueError('interrupted')
            with relay.ledger() as data:
                self.assertIn('77', data['routes'])
            (self.root / 'ledger.json').unlink()
            with self.assertRaises(SystemExit), relay.ledger():
                pass

    @patch('issues.live')
    def test_ci_receipt(self, live):
        live.return_value = dict(state='open', number=13, labels=[dict(name='status:in-review')],
                                 issue_dependencies_summary=dict(blocked_by=0))
        pr = dict(title='deliver', draft=False, base=dict(ref='main'), head=dict(ref=self.dst, sha=self.a))
        task = dict(issue=13)
        line = f'Work-Relay: #13 {self.a} clear'
        for receipt in ['', line.replace('13', '14'), line.replace(self.a, self.b), line+'\n'+line]:
            with self.assertRaises(SystemExit):
                verify_pr(dict(pr, body='Refs #13\n'+receipt), task)
        pr['body'] = 'Refs #13\n'+line
        verify_pr(pr, task)
        live.return_value['labels'][0]['name'] = 'status:changes-requested'
        with self.assertRaises(SystemExit):
            verify_pr(pr, task)
        verify_pr(dict(pr, draft=True), task)
