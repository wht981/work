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
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(('GIT_', 'CODEX_', 'WORK_KIMI_'))}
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
        reviewer, admin = 'a' + self.thread[1:], 'b' + self.thread[1:]
        paths = [root / 'tester', root / 'owner']
        tool = Path(relay.__file__)
        for path, branch, owner in zip(paths, (self.src, self.dst), ('tester', 'owner')):
            self.call(root, 'git', 'worktree', 'add', '-qb', branch, str(path))
            self.call(path, sys.executable, '-EsB', str(tool.with_name('lifecycle.py')), 'start',
                      '--offline', '--owner', owner, '--goal', 'test', '--acceptance', 'test',
                      '--scope', owner + '/', thread=self.thread if owner == 'owner' else None)
        def cli(path, *args, **kwargs):
            kwargs.setdefault('thread', {root: admin, paths[0]: reviewer, paths[1]: self.thread}[path])
            return self.call(path, sys.executable, '-EsB', str(tool), *args, **kwargs)
        src, dst = paths
        args = ('report', '13', 'lost', 'block', sha, 'untrusted payload')
        cli(root, 'bind', '0', admin)
        for command in [('bind', '77', reviewer), ('import', '77', *args[1:])]:
            self.assertIn('主规划', cli(root, *command, thread=self.thread, bad=True))
        self.assertIn('绑定', cli(src, *args, bad=True))
        cli(src, 'bind', '77', reviewer)
        self.assertIn('归属', cli(src, *args, thread=None, bad=True))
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
        self.assertIn('主规划', cli(root, 'sent', m['token'], self.thread, thread=reviewer, bad=True))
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

    def test_authorized_handoff_preserves_review_history(self):
        root = self.root
        admin, reviewer, successor = [c + self.thread[1:] for c in 'abc']
        self.call(root, 'git', 'init', '-qb', 'main')
        def commit(path):
            self.call(path, 'git', '-c', 'user.name=x', '-c', 'user.email=x@example.org',
                      'commit', '-qm', 'test', '--allow-empty')
            return self.call(path, 'git', 'rev-parse', 'HEAD')
        base = commit(root)
        src, dst = root / 'src', root / 'dst'
        tool = Path(relay.__file__)

        def cli(path, *args, **kw):
            kw.setdefault('thread', {root: admin, src: reviewer, dst: self.thread}[path])
            return self.call(path, sys.executable, '-EsB', str(tool), *args, **kw)

        cli(root, 'bind', '0', admin)
        for path, branch, actor in [(src, self.src, reviewer), (dst, self.dst, self.thread)]:
            self.call(root, 'git', 'worktree', 'add', '-qb', branch, str(path))
            self.call(path, sys.executable, '-EsB', str(tool.with_name('lifecycle.py')), 'start',
                      '--offline', '--owner', path.name, '--goal', 'test', '--acceptance', 'test',
                      '--scope', path.name + '/', thread=actor)
            self.call(path, 'git', 'add', '--', relay.record(branch))
            commit(path)
        sha = self.call(dst, 'git', 'rev-parse', 'HEAD')
        key = cli(src, 'report', '13', 'lost', 'block', sha, 'before takeover')
        msg = json.loads(cli(root, 'due'))[0]
        cli(root, 'sent', msg['token'], self.thread)
        snapshot = cli(root, 'show', key)
        self.assertIn('其他聊天', cli(root, 'bind', '13', successor, bad=True))
        args = ['handoff', '13', self.dst, sha, self.thread, successor, '0', 'approved by owner']
        ledger = root / '.git/work-relay/ledger.json'
        before = ledger.read_bytes()
        for index, value in [(1, '0'), (1, '77'), (2, self.src), (3, base), (3, sha[:8]),
                             (4, reviewer), (5, reviewer), (5, self.thread), (5, 'kimi:' + 'f'*64),
                             (6, '1'), (7, '  ')]:
            wrong = args.copy()
            wrong[index] = value
            cli(root, *wrong, bad=True)
        cli(root, *args, thread=successor, bad=True)
        cli(dst, *args, thread=admin, bad=True)
        cli(root, 'handoff-log', '13', thread=successor, bad=True)
        self.assertEqual(ledger.read_bytes(), before)
        path = dst / relay.record(self.dst)
        raw = path.read_bytes()
        path.write_text(path.read_text().replace('"owner": "dst"', '"owner": "other"'))
        self.assertNotEqual(raw, path.read_bytes())
        cli(root, *args, bad=True)
        path.write_bytes(raw)
        self.assertEqual(cli(root, *args), 'ok')
        self.assertEqual(cli(root, 'show', key), snapshot)
        forwarded = json.loads(cli(root, 'due'))[0]
        self.assertEqual(forwarded['thread'], successor)
        self.assertNotEqual(msg['token'], forwarded['token'])
        cli(root, 'sent', msg['token'], successor, bad=True)
        cli(root, 'sent', forwarded['token'], successor)
        sent = json.loads(ledger.read_text())['sent']
        self.assertEqual(sent[msg['token']], json.loads(before)['sent'][msg['token']])
        self.assertEqual(sent[forwarded['token']]['thread'], successor)
        self.assertIn('未通过', cli(dst, 'gate', bad=True))
        audit = json.loads(cli(root, 'handoff-log', '13'))
        self.assertEqual(len(audit), 1)
        self.assertEqual([audit[0][k] for k in ('issue', 'branch', 'sha', 'previous', 'successor',
                                                'operator', 'authorization', 'owner')],
                         [13, self.dst, sha, self.thread, successor, admin, args[-1], 'dst'])
        self.assertIn('归属', cli(dst, 'reply', key, '1', 'fixed', sha, 'new evidence', bad=True))
        cli(dst, 'reply', key, '1', 'fixed', sha, 'new evidence', thread=successor)
        self.assertIn('独立', cli(dst, 'reply', key, '2', 'pass', sha, 'bad role',
                                thread=successor, bad=True))
        # Do not let a previous implementer take the reviewer's side.
        other = self.call(src, 'git', 'rev-parse', 'HEAD')
        cli(root, 'handoff', '77', self.src, other, reviewer, self.thread, '0', 'swap', bad=True)
        cli(src, 'reply', key, '2', 'pass', sha, 'independent recheck')
        self.assertEqual(cli(dst, 'gate'), 'Work-Relay: #13 ' + sha + ' clear')
        cli(root, 'handoff', '13', self.dst, sha, successor, self.thread, '1', 'return authorized')
        cli(root, *args, bad=True)  # stale approval after a round trip
        self.assertEqual(len(json.loads(cli(root, 'handoff-log', '13'))), 2)

        # A completed case keeps its old target even after a new branch takes its number.
        self.call(root, 'git', 'merge', '--ff-only', self.dst)
        nxt = root / 'next'
        self.call(root, 'git', 'worktree', 'add', '-qb', 'feature/13-second', str(nxt))
        self.call(nxt, sys.executable, '-EsB', str(tool.with_name('lifecycle.py')), 'start',
                  '--offline', '--owner', 'next', '--goal', 'test', '--acceptance', 'test',
                  '--scope', 'next/', thread=successor)
        cli(root, 'handoff', '77', self.src, other, reviewer, 'd' + self.thread[1:],
            '0', 'authorized after rollover')
        self.assertEqual(json.loads(cli(root, 'show', key))['target'], self.dst)

    @patch('relay.archived', return_value=True)
    @patch('relay.head')
    def test_pending_followup_remembers_both_original_reviewers(self, head, archived):
        head.return_value = self.b
        former, current, next_owner = [c + self.thread[1:] for c in 'abc']
        data = dict(routes={}, cases={}, handoffs=[dict(branch=self.src, previous=former,
                                                        successor=current, issue=77)])
        relay.bind(data, 77, self.src, current)
        relay.bind(data, 13, self.dst, self.thread)
        item = dict(source=self.src, target=self.dst, level='block',
                    events=[dict(action='report', sha=self.a)])
        data['cases']['case'] = item
        relay.bind(data, 77, 'test/77-next', next_owner)
        for actor in (former, current, next_owner):
            with self.assertRaises(SystemExit):
                relay.check_other_side(data, item, 'target', actor)
        with self.assertRaises(SystemExit):
            relay.bind(data, 13, 'feature/13-next', former)
        self.assertEqual(data['routes']['13']['thread'], self.thread)
        self.assertNotIn(former, json.dumps(item))

    def test_atomic_abort_and_missing_ledger(self):
        root = self.root / 'work-relay'
        with patch('relay.location', return_value=root):
            with relay.ledger(True) as data:
                relay.bind(data, 77, self.src, self.thread)
            with self.assertRaises(ValueError), relay.ledger(True) as data:
                data['routes'].clear()
                raise ValueError('interrupted')
            with relay.ledger() as data:
                self.assertIn('77', data['routes'])
            backup = self.root / 'backup'
            root.rename(backup)
            with self.assertRaises(SystemExit), relay.ledger():
                pass
            (backup / 'ledger.json').rename(root / 'ledger.json')
            (root / 'ledger.json').unlink()
            with self.assertRaises(SystemExit), relay.ledger():
                pass

    @patch('relay.archived', return_value=True)
    @patch('relay.head')
    def test_followup_and_roles(self, head, archived):
        head.return_value = self.b
        data = dict(routes={}, cases={})
        relay.bind(data, 77, self.src, self.thread)
        relay.bind(data, 13, self.dst, self.thread)
        with self.assertRaises(SystemExit):
            relay.parties(data, self.src, self.dst)
        followup = 'feature/13-app-followup'
        for action in ('pass', 'fixed'):
            data['cases'][action] = dict(source=self.src, target=self.dst, level='block',
                                         events=[dict(action=action, sha=self.a)])
        with self.assertRaises(SystemExit):
            relay.gate(data, followup, self.b)
        relay.bind(data, 13, followup, 'a' + self.thread[1:])
        self.assertEqual(data['cases']['pass']['target'], self.dst)
        pending = data['cases']['fixed']
        self.assertEqual(pending['target'], followup)
        self.assertEqual(pending['events'][-1]['action'], 'report')
        with self.assertRaises(SystemExit):
            relay.gate(data, followup, self.b)
        relay.update(pending, followup, 2, 'fixed', self.b, 'new evidence')
        relay.update(pending, self.src, 3, 'pass', self.b, 'verified')
        self.assertIn('clear', relay.gate(data, followup, self.b))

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
