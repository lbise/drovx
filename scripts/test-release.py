#!/usr/bin/env python3
"""Run the workflow's shell steps on disposable data, without GitHub or release credentials."""
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import yaml

SCRIPTS = Path(__file__).resolve().parent
FIXTURE = SCRIPTS / 'fixtures/release'
WORKFLOWS = SCRIPTS.parent / '.github/workflows'
JOBS = yaml.safe_load((WORKFLOWS / 'release.yml').read_text())['jobs']
GATE, MANIFEST, SIGN, PUBLISH = [step['run'] for job in ('gate', 'sign', 'publish')
                                 for step in JOBS[job]['steps'] if 'run' in step]
ASSETS = ('drovx', 'drovx-agent-host', 'CHANGELOG.md')


def shell(script, cwd, **env):
    return subprocess.run(['/bin/bash', '-eo', 'pipefail', '-c', script], cwd=cwd,
                          env={'PATH': '/usr/bin:/bin', 'HOME': str(cwd), **env},
                          text=True, capture_output=True)


def verify(directory):
    result = shell('openssl pkeyutl -verify -rawin -pubin -inkey test-public.pem '
                   '-in release.json -sigfile release.sig', directory)
    if result.returncode:
        return False
    return json.loads((directory / 'release.json').read_bytes()) == {
        'version': '1.2.3', 'target': 'x86_64-unknown-linux-gnu',
        'host_target': 'x86_64-unknown-linux-musl',
        'sha256': {name: hashlib.sha256((directory / name).read_bytes()).hexdigest()
                   for name in ASSETS},
    }


class Release(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        shutil.copytree(FIXTURE, self.root, dirs_exist_ok=True)

    def test_gate(self):
        shell('git init -q && git -c user.name=test -c user.email=test@example.org '
              'commit -qm base --allow-empty && git update-ref refs/remotes/origin/main HEAD',
              self.root).check_returncode()

        def gate(version='1.2.3', *, event='push', kind='tag', protected='true', ref=None, **push):
            (self.root / 'Cargo.toml').write_text(f'[workspace.package]\nversion = "{version}"\n')
            (self.root / 'event').write_text(json.dumps(dict(
                {'created': True, 'deleted': False, 'forced': False}, **push)))
            return shell(GATE, self.root, GITHUB_EVENT_NAME=event, GITHUB_EVENT_PATH='event',
                         GITHUB_REF_TYPE=kind, GITHUB_REF_PROTECTED=protected,
                         GITHUB_REF=ref or f'refs/tags/v{version}').returncode

        self.assertEqual(gate(), 0)
        for case in (dict(event='workflow_dispatch'), dict(kind='branch', ref='refs/heads/v1.2.3'),
                     dict(protected='false'), dict(created=False), dict(deleted=True), dict(forced=True),
                     dict(ref='refs/tags/v1.2.4'), dict(version='1.2.3-rc.1'), dict(version='01.2.3'),
                     dict(version='1.2.3+meta'), dict(version='1.2.4')):
            with self.subTest(case=case):
                self.assertNotEqual(gate(**case), 0)
        shell('git -c user.name=test -c user.email=test@example.org commit -qm outside --allow-empty',
              self.root).check_returncode()
        self.assertNotEqual(gate(), 0)
        # The same release commit is eligible once a merge preserves it on main.
        shell('merged=$(git -c user.name=test -c user.email=test@example.org '
              'commit-tree HEAD^{tree} -p refs/remotes/origin/main -p HEAD -m merge)\n'
              'git update-ref refs/remotes/origin/main "$merged"', self.root).check_returncode()
        self.assertEqual(gate(), 0)

    def test_pair(self):
        def check():
            return shell('bash "$CHECK" . v1.2.3', self.root,
                         CHECK=str(SCRIPTS / 'check-release-pair.sh')).returncode

        source = '#include <stdio.h>\nint main(void){puts("drovx-agent-host 1.2.3 (v1.2.3)");}'
        (self.root / 'host.c').write_text(source)
        shell('cc -static host.c -o drovx-agent-host', self.root).check_returncode()
        self.assertEqual(check(), 0)
        app = self.root / 'drovx'
        app.write_text(app.read_text().replace('1.2.3', '1.2.2'))
        self.assertNotEqual(check(), 0)
        shutil.copy(FIXTURE / 'drovx', app)
        shell('cc host.c -o drovx-agent-host', self.root).check_returncode()
        self.assertNotEqual(check(), 0)
        (self.root / 'host.c').write_text(source.replace('1.2.3', '1.2.2'))
        shell('cc -static host.c -o drovx-agent-host', self.root).check_returncode()
        self.assertNotEqual(check(), 0)

    def test_fixture_and_signer(self):
        self.assertTrue(verify(self.root))
        private = shell('openssl genpkey -algorithm Ed25519', self.root).stdout
        shell('openssl pkey -pubout <<< "$KEY" > test-public.pem', self.root,
              KEY=private).check_returncode()
        shell(MANIFEST, self.root, GITHUB_REF_NAME='v1.2.3').check_returncode()
        shell(SIGN, self.root, PRIVATE_KEY=private,
              PUBLIC_KEY=(self.root / 'test-public.pem').read_text()).check_returncode()
        self.assertTrue(verify(self.root))
        for name in (*ASSETS, 'release.json', 'release.sig'):
            with self.subTest(name=name):
                path = self.root / name
                original = path.read_bytes()
                path.write_bytes(original + b' ')
                self.assertFalse(verify(self.root))
                path.write_bytes(original)
        self.assertNotEqual(shell(SIGN, self.root, PRIVATE_KEY=private,
                                  PUBLIC_KEY=(FIXTURE / 'test-public.pem').read_text()).returncode, 0)
        (self.root / 'drovx-agent-host').unlink()
        self.assertNotEqual(shell(MANIFEST, self.root, GITHUB_REF_NAME='v1.2.3').returncode, 0)

    def test_reject_matching_ed448_pair(self):
        private = shell('openssl genpkey -algorithm Ed448', self.root)
        private.check_returncode()
        public = shell('openssl pkey -pubout <<< "$KEY"', self.root, KEY=private.stdout)
        public.check_returncode()
        (self.root / 'release.sig').unlink()
        result = shell(SIGN, self.root, PRIVATE_KEY=private.stdout, PUBLIC_KEY=public.stdout)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.root / 'release.sig').exists())

    def test_failed_checks_block_publication(self):
        # GitHub's default success() guard must apply to every link in the chain.
        for job, needs in [('check', 'gate'), ('sign', 'check'), ('publish', 'sign')]:
            self.assertEqual(JOBS[job]['needs'], needs)
            self.assertNotIn('if', JOBS[job])
        self.assertEqual(JOBS['check']['uses'], './.github/workflows/ci.yml')
        ci = yaml.safe_load((WORKFLOWS / 'ci.yml').read_text())['jobs']['linux']
        self.assertFalse(ci.get('continue-on-error'))
        self.assertFalse(any(step.get('continue-on-error') for step in ci['steps']))
        # No executable on PATH: even a broken stub cannot reach the real gh.
        stub = 'gh() { echo "$*"; return "$STATUS"; }\n'
        for status in ('0', '1'):
            result = shell(stub + PUBLISH, self.root, PATH='', GITHUB_REF_NAME='v1.2.3', STATUS=status)
            commands = result.stdout.splitlines()
            self.assertEqual(result.returncode, int(status))
            self.assertEqual(len(commands), 2 if status == '0' else 1)
            self.assertIn('release create v1.2.3 --verify-tag --draft ', commands[0])
            self.assertTrue(commands[0].endswith('drovx drovx-agent-host CHANGELOG.md release.json release.sig'))
            if status == '0':
                self.assertIn('--draft=false', commands[1])


if __name__ == '__main__':
    unittest.main()
