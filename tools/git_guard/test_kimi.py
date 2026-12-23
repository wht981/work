"""Local worktrees, fake GitHub and synthetic host events only."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import guard
import kimi
import relay
import test_guard

K = 'kimi:' + '1' * 64


class Boundaries(unittest.TestCase):
    def test_pending_before_old_receipts(self):
        old = dict(action='pass', level='block', thread=K, issue=64, id='old', token='read')
        rows = [old] * 12 + [dict(old, action='report', id='urgent')]
        with patch.object(relay, 'messages', return_value=rows):
            data = dict(cases={k:dict(target='test/64-api-chat-fixtures') for k in ('old','urgent')},
                        routes={}, sent={})
            inbox = relay.inbox(data, 'test/64-api-chat-fixtures', None)
            self.assertEqual(inbox[0]['id'], 'urgent')
            self.assertNotIn(K, str(inbox))

    def test_scope(self):
        for branch, scopes in guard.SCOPES.items():
            if 63 <= guard.number(branch) <= 74:
                guard.fixed_branch(branch)
                self.assertTrue(scopes)
                guard.check_path(branch, scopes[0] + 'inside.txt')
                with self.assertRaises(SystemExit):
                    guard.check_path(branch, 'ui/outside.ts')
                with self.assertRaises(SystemExit):
                    guard.fixed_branch('feature/' + str(guard.number(branch)) + '-other')
        self.assertEqual(guard.SCOPES['test/64-api-chat-fixtures'], ('tools/api-fixtures/chat/',))

    def test_wrong_identity_and_issue(self):
        for env in [dict(WORK_KIMI_ID='bad'), dict(WORK_KIMI_ID=K, CODEX_THREAD_ID='duplicate')]:
            with patch.dict(os.environ, env, clear=True), self.assertRaises(SystemExit):
                relay.identity()
        for n, key in [(13, K), (66, K), (63, ''), (64, 'other')]:
            with self.assertRaises(SystemExit):
                kimi.start(n, key)
        with self.assertRaises(SystemExit):
            relay.bind(dict(routes={}), 0, None, K)

    def test_blocked_and_existing_pr(self):
        item = dict(number=63, state='open', labels=[{'name':'status:ready'}],
                    issue_dependencies_summary={'blocked_by': 1})
        with patch.object(kimi, 'live', return_value=item), patch.object(kimi, 'api') as api:
            with self.assertRaises(SystemExit):
                kimi.preflight(63)
            api.assert_not_called()
            item['issue_dependencies_summary']['blocked_by'] = 0
            api.side_effect = [[{'head': {'ref': 'other'}}] * 100, [{'head': {'ref': 'integration/63-existing'}}]]
            with self.assertRaises(SystemExit):
                kimi.preflight(63)

    def test_kimi_to_codex(self):
        data = dict(routes={}, cases={}, sent={})
        src, dst = 'test/64-api-chat-fixtures', 'test/65-api-event-fixtures'
        relay.bind(data, 64, src, K)
        with self.assertRaises(SystemExit):
            relay.bind(data, 65, dst, K)
        relay.bind(data, 65, dst, '12345678-abcd-1234-5678-abcdef123456')
        relay.parties(data, src, dst)
        with self.assertRaises(SystemExit):
            relay.bind(data, 64, src, 'kimi:' + '2'*64)


class KimiFlow(unittest.TestCase):
    # Reuse the real hook fixture without inheriting the entire Git test suite.
    run_cmd = test_guard.GitPolicy.run_cmd
    git = test_guard.GitPolicy.git
    guard = test_guard.GitPolicy.guard

    def test_handoff_and_commit_require_original_chat(self):
        with patch.dict(os.environ):
            os.environ.pop('CODEX_THREAD_ID', None)
            os.environ.pop('WORK_KIMI_ID', None)
            test_guard.GitPolicy.setUp(self)
        branch = 'test/64-api-chat-fixtures'
        self.git('switch', '-c', branch)
        self.env['WORK_KIMI_ID'] = K
        self.git('work', 'lifecycle', 'start', '--offline', '--owner', 'author',
                 '--goal', 'mock', '--acceptance', 'sample')
        path = self.repo / 'engineering/tasks' / (branch + '.json')
        before = path.read_bytes()
        finish = ('work', 'lifecycle', 'finish', '--evidence', 'tested', '--risks', 'simulated', '--next', 'review')
        commit = ('commit', '-m', 'test: fixture')
        self.git('add', '--', str(path))
        for wrong in ('kimi:' + '2'*64, ''):
            self.env['WORK_KIMI_ID'] = wrong
            self.git(*finish, error='归属')
            self.assertEqual(path.read_bytes(), before)
            self.git(*commit, error='归属')
        self.env['WORK_KIMI_ID'] = K
        self.git(*finish)
        self.git('add', '--', str(path))
        self.git(*commit)
        self.assertIn('Refs #64', self.git('log', '-1', '--format=%B'))

    def test_claim_hook_and_receipt(self):
        with patch.dict(os.environ):
            for key in ('WORK_KIMI_ID', 'CODEX_THREAD_ID'):
                os.environ.pop(key, None)
            test_guard.GitPolicy.setUp(self)
        with tempfile.TemporaryDirectory() as outside:
            home = Path(outside)
            self.env.update(HOME=outside, PATH=outside + os.pathsep + self.env['PATH'])
            gh = home / 'gh'
            gh.write_text("""#!/usr/bin/env python3
import json,os,sys
from pathlib import Path
url=next(s for s in sys.argv if s.startswith('repos/'))
if '/pulls?' in url: print('[]')
else:
    n=int(url.split('/issues/')[1].split('/')[0])
    p=Path(os.environ['HOME'])/str(n)
    if '-X' in sys.argv and 'POST' in sys.argv: p.touch()
    print(json.dumps(dict(number=n, state='open',issue_dependencies_summary=dict(blocked_by=0),
                          labels=[dict(name='status:in-progress' if p.exists() else 'status:ready')])))
""")
            gh.chmod(0o700)
            (self.repo / '.git/info/exclude').write_text('/sink.git/')
            script = self.repo / '.git/work-policy/current/tools/git_guard/kimi.py'

            def prompt(cwd, session):
                data = json.dumps(dict(cwd=str(cwd), session_id=session,
                                       prompt='private contents', hook_event_name='UserPromptSubmit'))
                return subprocess.check_output([sys.executable, '-EsB', str(script)], cwd=cwd,
                                               env=self.env, input=data, text=True)

            self.assertEqual(prompt(home, 'other'), '')
            context = prompt(self.repo, 'synthetic_session_64')
            self.assertNotIn('private contents', context)
            self.assertNotIn('synthetic_session_64', context)
            self.assertRegex(context, relay.KIMI)
            key = relay.KIMI.search(context)[0]
            self.env['WORK_KIMI_ID'] = key
            self.git('work', 'relay', 'kimi-start', '64')
            self.git('work', 'relay', 'kimi-start', '64', error='已存在')
            self.git('work', 'relay', 'kimi-start', '65', error='其他工单')
            self.assertFalse((home / '65').exists())
            self.env['WORK_KIMI_ID'] = K
            self.git('work', 'relay', 'kimi-start', '65')
            src, dst = [str(home / '.codex/worktrees' / f'kimi-{i}/work') for i in (64, 65)]
            sha = self.git('rev-parse', 'HEAD')
            self.env['WORK_KIMI_ID'] = key
            name = self.git('-C', src, 'work', 'relay', 'report', '65', 'gap', 'block', sha, 'private note')
            self.assertEqual(self.git('work', 'relay', 'due'), '[]')
            self.git('-C', dst, 'work', 'relay', 'gate', error='未通过')
            reply = ('work', 'relay', 'reply', name)
            self.git('-C', dst, *reply, '1', 'fixed', sha, 'wrong user', error='归属')
            self.env['WORK_KIMI_ID'] = K
            self.git('-C', dst, *reply, '1', 'fixed', sha, 'retested')
            self.git('-C', dst, *reply, '2', 'pass', sha, 'myself', error='独立')
            self.env['WORK_KIMI_ID'] = key
            context = prompt(self.repo, 'synthetic_session_64')
            self.assertIn(name, context)
            self.assertNotIn('private note', context)
            self.git('-C', src, *reply, '2', 'pass', sha, 'checked independently')
            self.assertIn(' clear', self.git('-C', dst, 'work', 'relay', 'gate'))
            del self.env['WORK_KIMI_ID']
            self.env['CODEX_THREAD_ID'] = '12345678-abcd-1234-5678-abcdef123456'
            codex = str(home / 'codex')
            self.git('worktree', 'add', '-b', 'test/77-review', codex, 'main')
            self.git('-C', codex, 'work', 'lifecycle', 'start', '--offline',
                     '--goal', 'review', '--acceptance', 'replay', '--scope', 'checks/', '--owner', 'reviewer')
            name = self.git('-C', codex, 'work', 'relay', 'report', '64', 'late', 'block', sha, 'late event')
            self.assertIn(name, self.git('-C', src, 'work', 'relay', 'inbox'))
            self.git('-C', src, 'work', 'relay', 'reply', name, '1', 'fixed', sha, 'wrong user', error='归属')
            reviewer = self.env.pop('CODEX_THREAD_ID')
            self.env['WORK_KIMI_ID'] = key
            self.git('-C', src, 'work', 'relay', 'reply', name, '1', 'fixed', sha, 'added replay')
            self.assertIn(reviewer, self.git('work', 'relay', 'due'))
            del self.env['WORK_KIMI_ID']
            self.env['CODEX_THREAD_ID'] = reviewer
            self.git('-C', codex, 'work', 'relay', 'reply', name, '2', 'pass', sha, 'confirmed replay')
            self.assertIn(' clear', self.git('-C', src, 'work', 'relay', 'gate'))
