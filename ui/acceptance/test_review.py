import unittest
from unittest.mock import patch

import check


class Catalog(unittest.TestCase):
    def setUp(self):
        self.rows, self.pins, self.history = map(check.read, ('registry', 'sources', 'decisions'))

    def verify(self):
        check.validate(self.rows, self.pins, self.history)

    def test_clean_ci(self):
        with patch.object(check, 'git', side_effect=AssertionError('unexpected Git access')):
            self.verify()
            self.assertEqual(check.render(self.rows, self.pins, self.history),
                             (check.HERE / 'INDEX.md').read_text())

    def test_duplicate(self):
        self.rows.append(self.rows[0])
        self.assertRaises(ValueError, self.verify)

    def test_missing_proof_and_version(self):
        for field in ('check', 'scope', 'except', 'negative', 'review'):
            with patch.dict(self.rows[0], {field: ''}):
                self.assertRaises(ValueError, self.verify)
        self.pins['9']['sha'] = 'HEAD'
        self.assertRaises(ValueError, self.verify)

    def test_invalid_reference(self):
        for change in (dict(entry='unknown'), dict(uses=['missing']), dict(uses=['ChatSwitch'])):
            with patch.dict(self.rows[0], change):
                self.assertRaises(ValueError, self.verify)

    def test_only_affected(self):
        self.assertEqual(check.affected(self.rows, ['TaskRow']), ['TaskBrowse', 'TaskRow'])
        self.assertEqual(check.affected(self.rows, ['ChatComposer']), ['ChatComposer', 'ChatSwitch'])
        self.assertEqual(check.affected(self.rows, ['ProjectRow']),
                         ['ChatSwitch', 'MaterialPicker', 'ProjectBrowse', 'ProjectRow', 'SidebarList'])
        self.assertEqual(len(check.affected(self.rows, ['SharedRules'])), len(self.rows))

    def test_changed_source_marks_only_its_consumers(self):
        pin = self.pins['23']
        def fake_git(*args):
            if args[0] == 'diff':
                return pin['root'] + 'task-row.js'
            if args[1] == '--verify':
                return 'b' * 40
            if args[1].endswith('^{commit}'):
                return pin['sha']
            return pin['files'][args[1].split(':')[1][len(pin['root']):]]

        with patch.object(check, 'git', side_effect=fake_git):
            self.assertEqual(check.inspect(self.rows, {'23': pin}), ['TaskBrowse', 'TaskRow'])
        with patch.object(check, 'git', return_value='b' * 40):
            self.assertRaises(ValueError, check.inspect, self.rows, {'23': pin})

    def test_prior_reviewer_must_match_new_commit(self):
        key = '9-23-escape-row'
        cases = {key: dict(target='research/23-task', events=[dict(action='pass', sha='a'*40)])}
        with patch.object(check, 'git', return_value='a'*40):
            self.assertEqual(check.pending(self.rows, cases), {})
        with patch.object(check, 'git', return_value='b'*40):
            self.assertEqual(check.pending(self.rows, cases)[key], ['TaskBrowse', 'TaskRow'])
        self.assertIn(key, check.pending(self.rows, {}))

    def test_no_implicit_approval(self):
        with patch.dict(self.history[0], scope='整条侧栏'):
            self.assertRaises(ValueError, self.verify)
        with patch.dict(self.history[1], version=self.pins['9']['sha']):
            self.assertRaises(ValueError, self.verify)
        with patch.dict(self.rows[0], state='本人通过'):
            self.assertRaises(ValueError, self.verify)
        self.history.append(dict(self.history[0], decision='本人通过'))
        self.assertRaises(ValueError, self.verify)
        self.history[-1].update(version='a'*40, evidence='synthetic prior version')
        self.verify()
        self.assertNotIn('见同版本局部决定', check.render(self.rows, self.pins, self.history))
