"""Delivery checks run in a disposable clone with a local bare destination."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import delivery as d


class Delivery(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(tmp.name)
        env = {k: v for k, v in os.environ.items() if not k.startswith('GIT_')}
        env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        override = patch.dict(os.environ, env, clear=True)
        override.start()
        self.addCleanup(override.stop)
        d.value('init', '-q', '-b', 'main')
        d.value('config', 'user.name', 'Fixture')
        d.value('config', 'user.email', 'fixture@example.invalid')
        d.value('init', '-q', '--bare', '.git/upstream')
        d.value('remote', 'add', 'origin', os.path.abspath('.git/upstream'))
        Path(d.PATH).mkdir(parents=True)
        self.source = Path(d.PATH) / 'file'
        self.source.write_text('one')
        sha = self.commit()
        d.value('branch', d.SOURCE)
        self.pin = dict(base=sha, reviewed=sha, preview=sha, workspace=d.value('rev-parse', 'HEAD:' + d.PATH))
        Path('ui').mkdir()
        Path(d.PIN).write_text(json.dumps(self.pin))
        self.base = self.commit()
        d.value('update-ref', 'refs/remotes/origin/main', self.base)

    def commit(self):
        d.value('add', '.')
        d.value('commit', '-qm', 'fixture')
        return d.value('rev-parse', 'HEAD')

    def test_missing_wrong_and_changed(self):
        self.assertEqual(d.compare('HEAD'), '')
        self.source.write_text('two')
        latest = self.commit()
        d.value('update-ref', 'refs/remotes/origin/' + d.SOURCE, latest)
        self.assertIn('有更新', d.prompt())
        self.pin['workspace'] = '0' * 40
        Path(d.PIN).write_text(json.dumps(self.pin))
        self.commit()
        with self.assertRaisesRegex(SystemExit, '不一致'):
            d.compare('HEAD')
        self.pin['reviewed'] = '1' * 40
        Path(d.PIN).write_text(json.dumps(self.pin))
        self.assertIn('缺少', d.compare(self.commit()))

    def test_authorized_head_only(self):
        b = 'docs/78-stub'
        with self.assertRaises(SystemExit):
            d.backup('main', self.base)
        d.value('switch', '-qc', b)
        task = Path('engineering/tasks/' + b + '.json')
        task.parent.mkdir(parents=True)
        data = dict(branch=b, issue=78, owner='fixture', status='active', goal='doc',
                    acceptance='read', base=self.base, scope=['ui/'], depends=[])
        task.write_text(json.dumps(data))
        with self.assertRaisesRegex(SystemExit, 'finish'):
            d.validate(b, self.commit())
        data.update(status='ready', evidence='checks', risks='none', next='review')
        task.write_text(json.dumps(data))
        h = self.commit()
        with self.assertRaisesRegex(SystemExit, '版本'):
            d.backup(b, self.base)
        Path('pending').touch()
        with self.assertRaisesRegex(SystemExit, '工作树'):
            d.backup(b, h)
        Path('pending').unlink()
        d.value('config', 'remote.origin.pushurl', 'wrong')
        with self.assertRaisesRegex(SystemExit, '地址'):
            d.backup(b, h)
        d.value('config', '--unset', 'remote.origin.pushurl')
        self.assertEqual(d.value('ls-remote', 'origin'), '')
        # Substitute the suite to avoid recursively launching these tests.
        real = subprocess.run
        def run(command, **kw):
            if command[:2] != ['git', 'work']:
                return real(command, **kw)
        with patch.object(d, 'check_range') as check, patch.object(subprocess, 'run', side_effect=run):
            d.backup(b, h)
            check.assert_called_once_with(b, 'refs/remotes/origin/main', h)
        self.assertEqual(d.value('ls-remote', 'origin'), h + '\trefs/heads/' + b)
