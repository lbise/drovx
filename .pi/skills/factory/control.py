"""Local ticket slots for one Control session. Never launches agents or merges."""
import fcntl
import json
import os
from pathlib import Path
import re
import subprocess
import sys


STATE = Path('.factory/state.json')
FINAL = {'merged', 'abandoned'}
FROM = {
    'pilot': {'reserved', 'review', 'blocked', 'reviewed'},
    'ready': {'pilot'},
    'review': {'ready'},
    'reviewed': {'review'},
    'integrating': {'reviewed'},
    'merged': {'integrating'},
}


def require(ok, reason):
    if not ok:
        raise SystemExit(reason)


def git(*args, cwd='.'):
    return subprocess.check_output(['git', *args], cwd=cwd, text=True).strip()


def update(state, command, args):
    owner = os.environ.get('PI_SESSION_ID')
    require(owner, 'Run from a saved Pi session')
    tickets = state.get('tickets', {})
    active = [t['stage'] for t in tickets.values() if t['stage'] not in FINAL]
    if command == 'init':
        slots, total, scope = args
        slots, total = int(slots), int(total)
        require(0 < slots <= total and not active, 'Invalid limits or unfinished run')
        branch = git('symbolic-ref', '--short', 'HEAD')
        require(not git('status', '--porcelain'), 'Start with a clean checkout')
        return dict(owner=owner, branch=branch, slots=slots, total=total, scope=scope,
                    tickets={}, merged=state.get('merged', []))

    require(state, 'No run to resume')
    if command == 'takeover':
        require(args == (state['owner'],), 'Previous owner changed')
        state['owner'] = owner
        return state
    require(owner == state['owner'], 'Another Control session owns this run')
    key, detail = args
    require(re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_-]*', key), 'Invalid ticket ID')
    require(detail.strip(), 'Missing task ID or evidence')
    tree = (STATE.parent / 'trees' / key).absolute()
    branch = 'factory/' + key
    if command == 'reserve':
        require(detail in {'pilot-fast', 'pilot-standard', 'pilot-reasoning'}, 'Unknown Pilot profile')
        require(key not in tickets and key not in state['merged'], 'Already scheduled')
        require(len(active) < state['slots'] and len(tickets) < state['total'], 'No free slot or start budget')
        require(git('symbolic-ref', '--short', 'HEAD') == state['branch'], 'Wrong base branch')
        require(not git('status', '--porcelain'), 'Dirty base checkout')
        base = git('rev-parse', 'HEAD')
        git('worktree', 'add', '-b', branch, str(tree), base)
        tickets[key] = dict(stage='reserved', profile=detail, base=base, tree=str(tree), branch=branch)
        return state

    t = tickets.get(key)
    require(t and t['stage'] not in FINAL, 'No active assignment')
    if command == 'task':
        require(t['stage'] in {'pilot', 'review'}, 'No dispatch pending')
        field = t['stage'] + '_id'
        require(not t.get(field), 'Task already recorded')
        require(detail != t.get('pilot_id'), 'Pilot cannot review its own work')
        t[field] = detail
        return state
    if command not in {'blocked', 'abandoned'}:
        require(t['stage'] in FROM.get(command, set()), 'Invalid transition')
    if command in {'ready', 'reviewed'}:
        require(t.get(t['stage'] + '_id'), 'No task recorded for this stage')
    if command in {'review', 'integrating'}:
        require(command not in active, f'{command} already occupied')
    if command in {'ready', 'review', 'reviewed', 'integrating', 'merged'}:
        require(git('symbolic-ref', '--short', 'HEAD', cwd=tree) == branch, 'Wrong worktree branch')
        require(not git('status', '--porcelain', cwd=tree), 'Uncommitted Pilot changes')
        tip = git('rev-parse', 'HEAD', cwd=tree)
        if command == 'ready':
            require(tip != t['base'], 'No Pilot commit')
            git('merge-base', '--is-ancestor', t['base'], tip)
            t['tip'] = tip
        require(tip == t['tip'], 'Pilot commit changed; repeat review')
        if command == 'review':
            patch = (STATE.parent / f'{key}-{tip}.patch').absolute()
            with patch.open('wb') as out:
                subprocess.run(['git', 'diff', '--no-ext-diff', '--no-textconv',
                                t['base'], tip], stdout=out, check=True)
            t['patch'] = str(patch)
        if command == 'merged':
            require(git('symbolic-ref', '--short', 'HEAD') == state['branch'], 'Wrong integration branch')
            require(not git('status', '--porcelain'), 'Dirty integration checkout')
            git('merge-base', '--is-ancestor', tip, 'HEAD')
            state['merged'].append(key)
    if command in {'pilot', 'review'}:
        previous = t.pop(command + '_id', None)
        if previous:
            t['previous_' + command + '_id'] = previous
    t['stage'] = command
    t[command + '_note'] = detail
    return state


def main(command='status', *args):
    require(Path(git('rev-parse', '--show-toplevel')) == Path.cwd(), 'Run at checkout root')
    directory = STATE.parent
    require(not directory.is_symlink(), 'Refusing linked state directory')
    if command == 'status':
        print(STATE.read_text() if STATE.exists() else 'No local run')
        return
    require(Path('.git').is_dir(), 'Control must run in the main checkout')
    require(subprocess.run(['git', 'check-ignore', '-q', str(STATE)]).returncode == 0,
            'Ignore /.factory/ before dispatch')
    os.umask(0o077)
    directory.mkdir(exist_ok=True)
    with (directory / 'control.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        state = json.loads(STATE.read_text()) if STATE.exists() else {}
        result = update(state, command, args)
        tmp = STATE.with_suffix('.tmp')
        tmp.write_text(json.dumps(result, indent=2) + '\n')
        tmp.replace(STATE)
        print(STATE.read_text())


if __name__ == '__main__':
    main(*sys.argv[1:])
