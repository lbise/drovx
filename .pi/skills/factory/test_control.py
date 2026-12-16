"""Exercise the ledger and real Git worktrees, without an agent or tracker."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


CONTROL = Path(__file__).resolve().with_name('control.py')


class Factory(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.git('init', '-q', '-b', 'main')
        self.git('config', 'user.email', 'factory@example.invalid')
        self.git('config', 'user.name', 'Test')
        self.git('config', 'commit.gpgsign', 'false')
        (self.root / '.gitignore').write_text('/.factory/\n')
        self.git('add', '.gitignore')
        self.git('commit', '-qm', 'base')

    def git(self, *args, cwd=None):
        subprocess.run(['git', *args], cwd=cwd or self.root, check=True)

    def ctl(self, *args, owner='control', fails=False):
        p = subprocess.run([sys.executable, CONTROL, *args], cwd=self.root,
                           env=dict(os.environ, PI_SESSION_ID=owner), capture_output=True, text=True)
        self.assertEqual(p.returncode != 0, fails, p.stderr or p.stdout)
        return p.stdout

    def hook(self, policy='manual', verify='true'):
        script = self.root / 'scripts/factory-integration'
        script.parent.mkdir(exist_ok=True)
        script.write_text(f'''#!/bin/sh
case "$1" in
    policy) echo {policy} ;;
    verify) cd "$2" && {verify} ;;
    *) exit 1 ;;
esac
''')
        script.chmod(0o755)
        self.git('add', 'scripts/factory-integration')
        self.git('commit', '-qm', 'set project policy')

    def tip(self, key='1'):
        return json.loads(self.ctl('status'))['tickets'][key]['tip']

    def reviewed(self, key='1', disposition='auto'):
        tree = self.ready(key)
        self.ctl('review', key, 'ready')
        self.ctl('task', key, 'independent-' + key)
        self.ctl('reviewed', key, 'passed', disposition)
        return tree

    def ready(self, key):
        state = json.loads(self.ctl('reserve', key, 'pilot-standard'))
        tree = Path(state['tickets'][key]['tree'])
        self.ctl('pilot', key, 'change one file')
        self.ctl('task', key, 'task-' + key)
        (tree / key).write_text('change\n')
        self.git('add', key, cwd=tree)
        self.git('commit', '-qm', 'change', cwd=tree)
        self.ctl('ready', key, 'checks passed')
        return tree

    def test_holds_capacity_until_verified_merge(self):
        self.ctl('status')
        self.assertFalse((self.root / '.factory').exists())
        self.hook()
        self.ctl('init', '1', '2', 'P1')
        self.ctl('reserve', '../escape', 'pilot-fast', fails=True)
        self.ctl('reserve', '1', 'pilot-fast', owner='other', fails=True)
        self.ready('1')
        self.ctl('init', '2', '2', 'P1', fails=True)
        self.ctl('integrate', '1', self.tip(), 'manual', 'skip review', fails=True)
        state = json.loads(self.ctl('review', '1', 'ready'))
        self.assertIn('+change', Path(state['tickets']['1']['patch']).read_text())
        self.ctl('reviewed', '1', 'no reviewer', fails=True)
        self.ctl('task', '1', 'task-1', fails=True)
        self.ctl('task', '1', 'independent')
        self.ctl('reviewed', '1', 'ok')
        self.ctl('reserve', '2', 'pilot-fast', fails=True)
        self.ctl('integrate', '1', self.tip(), 'auto', 'not authorized', fails=True)
        self.ctl('integrate', '1', 'stale', 'manual', 'approved', fails=True)
        self.assertFalse((self.root / '1').exists())
        self.ctl('integrate', '1', self.tip(), 'manual', 'operator approved')
        self.assertTrue((self.root / '1').exists())
        self.ctl('reserve', '1', 'pilot-fast', fails=True)
        self.ctl('reserve', '2', 'pilot-fast')
        self.ctl('abandoned', '2', 'operator stopped')
        self.ctl('reserve', '3', 'pilot-fast', fails=True)

    def test_auto_verifies_combined_tree_before_landing(self):
        self.hook('auto', 'test -f 1 && test -f newer')
        self.ctl('init', '1', '1', 'P1', 'auto-only')
        self.reviewed()
        (self.root / 'newer').touch()
        self.git('add', 'newer')
        self.git('commit', '-qm', 'other ticket')
        self.ctl('integrate', '1', self.tip(), 'auto', 'all criteria met')
        self.assertTrue((self.root / '1').exists())
        self.git('merge-base', '--is-ancestor', self.tip(), 'HEAD')
        self.assertEqual(json.loads(self.ctl('status'))['merged'], ['1'])

    def test_failed_verification_escalates_and_holds_slot(self):
        self.hook('auto', 'false')
        self.ctl('init', '1', '2', 'P1')
        self.reviewed()
        self.ctl('integrate', '1', self.tip(), 'auto', 'ok', fails=True)
        self.assertFalse((self.root / '1').exists())
        self.ctl('reserve', '2', 'pilot-fast', fails=True)
        self.hook('auto')
        self.ctl('integrate', '1', self.tip(), 'auto', 'retry', fails=True)
        self.ctl('integrate', '1', self.tip(), 'manual', 'operator approved')

    def test_policy_cannot_be_upgraded(self):
        self.hook('auto')
        self.ctl('init', '3', '3', 'all')
        self.reviewed('1', 'manual')
        self.ctl('integrate', '1', self.tip(), 'auto', 'pending desktop', fails=True)
        self.reviewed('2')
        self.hook('manual')
        self.ctl('integrate', '2', self.tip('2'), 'auto', 'revoked', fails=True)
        self.reviewed('3')
        self.hook('auto')
        for key in ('2', '3'):
            self.ctl('integrate', key, self.tip(key), 'auto', 'late opt-in', fails=True)
            self.assertFalse((self.root / key).exists())

    def test_recheck_before_landing(self):
        self.hook('auto', 'touch ../../.factory/revoked')
        hook = self.root / 'scripts/factory-integration'
        hook.write_text(hook.read_text().replace('echo auto', 'test ! -f .factory/revoked && echo auto'))
        self.git('commit', '-qam', 'revoke permission during verification')
        self.ctl('init', '1', '1', 'P1')
        self.reviewed()
        self.ctl('integrate', '1', self.tip(), 'auto', 'complete', fails=True)
        ticket = json.loads(self.ctl('status'))['tickets']['1']
        self.assertIn('policy changed', ticket['escalation'])
        self.assertEqual(ticket['policy'], 'manual')
        self.assertFalse((self.root / '1').exists())

    def test_run_restrictions(self):
        self.ctl('init', '1', '1', 'P1', 'auto-only')
        self.ctl('reserve', '1', 'pilot-fast', fails=True)
        self.hook('auto')
        self.ctl('init', '1', '1', 'P1', 'manual')
        self.reviewed()
        self.ctl('integrate', '1', self.tip(), 'auto', 'not allowed', fails=True)

    def test_review_is_exclusive_and_bound_to_commit(self):
        self.ctl('init', '2', '2', 'all')
        tree = self.ready('1')
        self.ready('2')
        self.ctl('review', '1', 'ready')
        self.ctl('review', '2', 'ready', fails=True)
        self.ctl('task', '1', 'independent')
        self.git('commit', '-qm', 'unexpected', '--allow-empty', cwd=tree)
        self.ctl('reviewed', '1', 'stale', fails=True)
        self.ctl('blocked', '1', 'changed')
        self.ctl('review', '2', 'ready')
        self.ctl('task', '2', 'reviewer-2')
        self.ctl('takeover', 'wrong', owner='next', fails=True)
        self.ctl('takeover', 'control', owner='next')
        self.ctl('reviewed', '2', 'wrong owner', fails=True)
        self.ctl('reviewed', '2', 'approved', owner='next')


if __name__ == '__main__':
    unittest.main()
