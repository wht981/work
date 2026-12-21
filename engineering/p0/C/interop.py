"""C2. Four synthetic history sources, no live session or model APIs."""
from contextlib import contextmanager
import json
from pathlib import Path
import signal
import subprocess
import sys
import tempfile

from blank import BINARY, SHA256, check_boundary, digest, sandbox, timeout
from probe import PARAMS, Stop, require

IDS = {'cli': '00000000-0000-4000-8000-000000000081',
       'exec': '00000000-0000-4000-8000-000000000082',
       'vscode': '00000000-0000-4000-8000-000000000083',
       'mcp': '00000000-0000-4000-8000-000000000084'}
CALLS = {
    'initialize': ('initialize', PARAMS['initialize']),
    'loaded': ('thread/loaded/list', {'limit': 5}),
    'default': ('thread/list', {'limit': 5}),
    'exec': ('thread/list', {'limit': 5, 'sourceKinds': ['exec']}),
    'app': ('thread/list', {'limit': 5, 'sourceKinds': ['appServer']}),
    'all': ('thread/list', {'limit': 5, 'sourceKinds': ['cli', 'exec', 'vscode', 'appServer']}),
    'read': ('thread/read', {'threadId': IDS['exec']}),
    'app_read': ('thread/read', {'threadId': IDS['mcp']}),
    **{source + '_turns': ('thread/turns/list', {'threadId': IDS[source],
                                                'itemsView': 'notLoaded', 'limit': 1})
       for source in ('exec', 'mcp')},
}


def fixtures(home):
    folder = home / 'sessions/2026/01/02'
    folder.mkdir(parents=True)
    for i, (source, tid) in enumerate(IDS.items()):
        stamp = f'2026-01-02T00:00:0{i}Z'
        preview = 'synthetic-' + source
        meta = dict(id=tid, session_id=tid, cwd=str(home.parent), timestamp=stamp,
                    originator='codex', cli_version='0.178.0', source=source, model_provider='openai')
        rows = [('session_meta', meta),
                ('response_item', dict(type='message', role='user',
                                       content=[dict(type='input_text', text=preview)])),
                ('event_msg', dict(type='user_message', message=preview, kind='plain'))]
        path = folder / f'rollout-2026-01-02T00-00-0{i}-{tid}.jsonl'
        path.write_text(''.join(json.dumps(dict(timestamp=stamp, type=t, payload=p)) + '\n'
                                for t, p in rows))


def records(home):
    return {p.relative_to(home): p.read_bytes() for p in home.rglob('rollout-*.jsonl')}


@contextmanager
def server(root, name):
    home = root / 'profile'
    work = root / name
    tmp = root / (name + '-tmp')
    work.mkdir()
    tmp.mkdir()
    env = dict(HOME=str(root), CODEX_HOME=str(home), TMPDIR=str(tmp), PATH='/usr/bin:/bin')
    cmd = sandbox(root) + ['app-server', '--listen', 'stdio://', '-c',
                           'cli_auth_credentials_store="file"', '-c', 'analytics.enabled=false']
    child = subprocess.Popen(cmd, cwd=work, env=env, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    sent = []
    notices = set()

    def receive():
        while True:
            line = child.stdout.readline(1024 * 1024)
            if not line:
                return None
            require(line.endswith(b'\n'))
            frame = json.loads(line)
            if 'method' not in frame:
                return frame
            require('id' not in frame and frame['method'] in
                    ('configWarning', 'remoteControl/status/changed'))
            notices.add(frame['method'])

    def send(msg):
        require(msg['method'] in ('initialize', 'initialized', 'thread/list', 'thread/read',
                                  'thread/turns/list', 'thread/loaded/list'))
        sent.append(msg['method'])
        child.stdin.write(json.dumps(msg).encode() + b'\n')
        child.stdin.flush()

    def query(key):
        method, params = CALLS[key]
        number = len(sent) + 1
        send(dict(id=number, method=method, params=params))
        reply = receive()
        require(reply is not None and type(reply.get('id')) is int and reply['id'] == number)
        require(('result' in reply) != ('error' in reply))
        if 'error' in reply:
            print(name, key, reply['error'].get('code'))
        return reply

    try:
        require(query('initialize')['result']['codexHome'] == str(home))
        send({'method': 'initialized'})
        yield query
        require(sent.count('initialize') == sent.count('initialized') == 1)
        child.stdin.close()
        require(receive() is None and child.wait(timeout=5) == 0)
        require(not any(work.iterdir()))
        print(name, 'closed | notifications', sorted(notices))
    finally:
        if child.poll() is None:
            child.kill()
            child.wait()
        child.stdout.close()
        if not child.stdin.closed:
            child.stdin.close()


def inspect(query, label, empty=False):
    kinds = {'cli': 'cli', 'vscode': 'vscode', 'exec': 'exec', 'mcp': 'appServer'}
    expected = {'default': ['cli', 'vscode'], 'exec': ['exec'], 'app': ['mcp'], 'all': list(IDS)}

    def check_empty_memory():
        page = query('loaded')['result']
        require(page['data'] == [] and page.get('nextCursor') is None)

    check_empty_memory()
    for key, sources in expected.items():
        page = query(key)['result']
        actual = [(row['id'], row['source']) for row in page['data']]
        wanted = [] if empty else [(IDS[s], kinds[s]) for s in sources]
        require(sorted(actual) == sorted(wanted) and page.get('nextCursor') is None)
    turn_ids = []
    for source, key in [('exec', 'read'), ('mcp', 'app_read')]:
        read = query(key)
        turns = query(source + '_turns')
        if empty:
            for response in (read, turns):
                require('result' not in response and response['error']['code'] == -32600)
            continue
        thread = read['result']['thread']
        require(thread['id'] == IDS[source] and thread['source'] == kinds[source])
        require(thread['preview'] == 'synthetic-' + source and thread['turns'] == [])
        require(thread['status']['type'] == 'notLoaded')
        turn, = turns['result']['data']
        require(turn['itemsView'] == 'notLoaded' and not turn['items'])
        # A projected terminal status is possible without any execution.
        require(turn['status'] == 'completed' and turn['id'])
        turn_ids.append(turn['id'])
    check_empty_memory()
    if empty:
        print(label, 'empty profile | lists 0, reads -32600, loaded 0 → 0')
    else:
        require(turn_ids[0] == turn_ids[1])
        print(label, 'default cli+vscode | explicit 4 | exec/appServer readable | loaded 0 → 0')
        print(label, 'two distinct threads report the same turn ID and completed | model calls 0')
    return turn_ids


def run():
    require(sys.platform == 'darwin' and len(sys.argv) == 1)
    require(BINARY.resolve(strict=True) == BINARY and digest() == SHA256)
    signal.signal(signal.SIGALRM, timeout)
    with tempfile.TemporaryDirectory(dir='/private/tmp', prefix='c2-shared-') as shared, \
            tempfile.TemporaryDirectory(dir='/private/tmp', prefix='c2-empty-') as empty:
        root, control = Path(shared), Path(empty)
        check_boundary(root)
        home = root / 'profile'
        (control / 'profile').mkdir()
        fixtures(home)
        before = records(home)
        signal.alarm(30)
        try:
            with server(root, 'A') as first:
                with server(root, 'B') as second, server(control, 'X') as other:
                    observed = inspect(first, 'A')
                    require(inspect(second, 'B') == observed)
                    inspect(other, 'X', empty=True)
                with server(root, 'B2') as reopened:
                    require(inspect(reopened, 'B2') == observed)
                    require(first('loaded')['result']['data'] == [])
        finally:
            signal.alarm(0)
        expected = {Path('profile') / k: v for k, v in before.items()}
        require(len(before) == 4 and records(root) == expected and not records(control))
    require(not root.exists() and not control.exists())


if __name__ == '__main__':
    try:
        run()
    except (Stop, OSError, subprocess.SubprocessError, TypeError, ValueError, KeyError):
        sys.exit('STOP | sandbox, version or evidence changed. Keep outcome unknown.')
    print('PASS | 4 records unchanged, all children exited, temporary roots removed')
