"""Local ticket slots and verified local integration for one Control session."""
import fcntl
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


STATE = Path('.factory/state.json')
HOOK = Path('scripts/factory-integration')
FINAL = {'merged', 'abandoned'}
FROM = {
    'pilot': {'reserved', 'review', 'blocked', 'reviewed'},
    'ready': {'pilot'},
    'review': {'ready'},
    'reviewed': {'review'},
    'integrate': {'reviewed'},
}


def require(ok, reason):
    if not ok:
        raise SystemExit(reason)


def git(*args, cwd='.'):
    return subprocess.check_output(['git', *args], cwd=cwd, text=True).strip()


def save(state):
    tmp = STATE.with_suffix('.tmp')
    tmp.write_text(json.dumps(state, indent=2) + '\n')
    tmp.replace(STATE)


def allows_auto(key, *revisions):
    # No adapter, a tracker outage or an unknown answer is never permission.
    try:
        return subprocess.check_output([HOOK, 'policy', key, *revisions], text=True).strip() == 'auto'
    except (OSError, subprocess.CalledProcessError):
        return False


def clean_head(branch, cwd='.'):
    require(git('symbolic-ref', '--short', 'HEAD', cwd=cwd) == branch, 'Wrong branch')
    require(not git('status', '--porcelain', cwd=cwd), 'Dirty checkout')
    return git('rev-parse', 'HEAD', cwd=cwd)


def integrate(state, key, ticket, tip, mode, evidence):
    require(mode in {'auto', 'manual'} and evidence.strip(), 'Need approval or automatic verification evidence')
    require(mode == 'manual' or ticket.get('policy') == 'auto', 'Operator approval required')
    base = clean_head(state['branch'])
    # Latch manual before any external action. A crash, conflict, failed check
    # or revoked label must not silently retry an automatic merge on resume.
    ticket.update(policy='manual', integration_mode=mode, integration_note=evidence,
                  integration_base=base, stage='integrating')
    save(state)
    try:
        if mode == 'auto':
            require(allows_auto(key, ticket['base'], tip), 'Automatic policy no longer confirmed')
        candidate = Path(tempfile.mkdtemp(prefix='verify-', dir=STATE.parent)).absolute()
        ticket['candidate'] = str(candidate)
        save(state)
        git('worktree', 'add', '--detach', str(candidate), base)
        git('merge', '--no-edit', tip, cwd=candidate)
        tested = git('rev-parse', 'HEAD', cwd=candidate)
        git('merge-base', '--is-ancestor', tip, tested)
        try:
            subprocess.run([HOOK, 'verify', candidate], check=True, stdout=sys.stderr)
            require(git('rev-parse', 'HEAD', cwd=candidate) == tested, 'Verification changed the candidate')
        finally:
            # Never force-remove a dirty verification tree.
            git('worktree', 'remove', str(candidate))
            ticket.pop('candidate')
        if mode == 'auto':
            require(allows_auto(key, ticket['base'], tip), 'Automatic policy changed during verification')
        require(clean_head(ticket['branch'], ticket['tree']) == tip, 'Pilot changed during verification')
        require(clean_head(state['branch']) == base, 'Integration base changed; verify again')
        git('merge', '--ff-only', tested)
        require(clean_head(state['branch']) == tested, 'Check integration result before continuing')
    except (SystemExit, OSError, subprocess.CalledProcessError) as error:
        ticket.update(stage='reviewed', escalation=str(error))
        save(state)
        raise SystemExit(f'Integration stopped; manual attention required: {error}') from error
    ticket.update(stage='merged', merged_sha=tested, policy=mode)
    state['merged'].append(key)


def update(state, command, args):
    owner = os.environ.get('PI_SESSION_ID')
    require(owner, 'Run from a saved Pi session')
    tickets = state.get('tickets', {})
    active = [t['stage'] for t in tickets.values() if t['stage'] not in FINAL]
    if command == 'init':
        slots, total, scope, *options = args
        mode = options[0] if options else 'ticket'
        require(len(options) <= 1 and mode in {'ticket', 'manual', 'auto-only'}, 'Invalid merge mode')
        slots, total = int(slots), int(total)
        require(0 < slots <= total and not active, 'Invalid limits or unfinished run')
        branch = git('symbolic-ref', '--short', 'HEAD')
        require(not git('status', '--porcelain'), 'Start with a clean checkout')
        return dict(owner=owner, branch=branch, slots=slots, total=total, scope=scope, mode=mode,
                    tickets={}, merged=state.get('merged', []))

    require(state, 'No run to resume')
    if command == 'takeover':
        require(args == (state['owner'],), 'Previous owner changed')
        state['owner'] = owner
        return state
    require(owner == state['owner'], 'Another Control session owns this run')
    key, detail, *options = args
    require(not options or command in {'integrate', 'reviewed'}, 'Unexpected options')
    require(re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_-]*', key), 'Invalid ticket ID')
    require(detail.strip(), 'Missing task ID or evidence')
    tree = (STATE.parent / 'trees' / key).absolute()
    branch = 'factory/' + key
    if command == 'reserve':
        require(detail in {'pilot-fast', 'pilot-standard', 'pilot-reasoning'}, 'Unknown Pilot profile')
        require(key not in tickets and key not in state['merged'], 'Already scheduled')
        require(len(active) < state['slots'] and len(tickets) < state['total'], 'No free slot or start budget')
        base = clean_head(state['branch'])
        mode = state.get('mode', 'manual')
        auto = mode != 'manual' and allows_auto(key)
        require(mode != 'auto-only' or auto, 'Not eligible for an automatic-only run')
        git('worktree', 'add', '-b', branch, str(tree), base)
        tickets[key] = dict(stage='reserved', profile=detail, base=base, tree=str(tree),
                            branch=branch, policy='auto' if auto else 'manual')
        return state

    t = tickets.get(key)
    require(t and t['stage'] not in FINAL, 'No active assignment')
    if command == 'manual':
        t.update(policy='manual', escalation=detail)
        return state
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
    if command == 'review':
        require('review' not in active, 'Review already occupied')
    if command in {'ready', 'review', 'reviewed', 'integrate'}:
        tip = clean_head(branch, tree)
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
        if command == 'reviewed' and (options != ['auto'] or t.get('policy') != 'auto'
                                      or not allows_auto(key, t['base'], tip)):
            t['policy'] = 'manual'
        if command == 'integrate':
            require(detail == tip and len(options) == 2, 'Expected exact reviewed SHA, mode and evidence')
            require('integrating' not in active, 'Reconcile interrupted integration first')
            integrate(state, key, t, tip, *options)
            return state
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
        save(result)
        print(STATE.read_text())


if __name__ == '__main__':
    main(*sys.argv[1:])
