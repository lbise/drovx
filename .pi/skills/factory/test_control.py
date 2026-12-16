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
        self.ctl('init', '1', '2', 'P1')
        self.ctl('reserve', '../escape', 'pilot-fast', fails=True)
        self.ctl('reserve', '1', 'pilot-fast', owner='other', fails=True)
        self.ready('1')
        self.ctl('init', '2', '2', 'P1', fails=True)
        self.ctl('integrating', '1', 'skip review', fails=True)
        state = json.loads(self.ctl('review', '1', 'ready'))
        self.assertIn('+change', Path(state['tickets']['1']['patch']).read_text())
        self.ctl('reviewed', '1', 'no reviewer', fails=True)
        self.ctl('task', '1', 'task-1', fails=True)
        self.ctl('task', '1', 'independent')
        self.ctl('reviewed', '1', 'ok')
        self.ctl('reserve', '2', 'pilot-fast', fails=True)
        self.ctl('integrating', '1', 'approved')
        self.ctl('merged', '1', 'not yet', fails=True)
        self.git('merge', '-q', '--ff-only', 'factory/1')
        self.ctl('merged', '1', 'checks passed')
        self.ctl('reserve', '1', 'pilot-fast', fails=True)
        self.ctl('reserve', '2', 'pilot-fast')
        self.ctl('abandoned', '2', 'operator stopped')
        self.ctl('reserve', '3', 'pilot-fast', fails=True)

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
