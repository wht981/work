"""验证跨版本续聊和单进程并发。仅运行固定的 macOS 后台，模拟客户端请求与模型回复。"""
import hashlib
import json
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import select
import subprocess
import tempfile
import threading
import time

ORCA = 'orca_desktop'
DESK = 'Codex Desktop'
BUILDS = {
    ORCA: ('/opt/homebrew/lib/node_modules/@openai/codex/node_modules/@openai/'
           'codex-darwin-arm64/vendor/aarch64-apple-darwin/bin/codex',
           '0c74a23811249746933bfb63fa345d14486cd88f199701b600ea503466e27532'),
    DESK: ('/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex',
           'fc619f029971ada5ad68194b4fef0155f84d08d24378d8e07fde30ebf240ca30'),
}


def check(ok, reason):
    if not ok:
        raise RuntimeError(reason)


class Fixture(BaseHTTPRequestHandler):
    """Only record synthetic markers. Refuse authenticated calls and non-fixture routes."""

    def log_message(self, *args):
        pass

    def do_POST(self):
        n = int(self.headers.get('Content-Length', 0))
        if self.path != '/v1/responses' or not 0 < n < 2000000 or 'Authorization' in self.headers:
            self.send_error(400)
            return
        body = json.loads(self.rfile.read(n))
        check(body['model'] == 'offline-test', 'model mismatch')
        markers = [p.get('text') for item in body['input'] for p in item.get('content', [])
                   if isinstance(p, dict) and p.get('text', '').startswith('fixture-')]
        self.server.seen.append(markers)
        if self.server.overlap is not None:
            self.server.overlap.wait(timeout=10)
            check(self.server.release.wait(10), 'missing start confirmation')
            answer = 'fixture-reply-' + markers[-1][-1]
        else:
            answer = 'fixture-reply-' + str(len(self.server.seen))
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()

        def emit(kind, **fields):
            data = json.dumps({'type': kind, **fields})
            self.wfile.write(f'event: {kind}\ndata: {data}\n\n'.encode())

        item = dict(type='message', role='assistant', id='msg_' + answer, content=[])
        response = dict(id='resp_' + answer)
        emit('response.created', response=response)
        emit('response.output_item.added', output_index=0, item=item)
        emit('response.output_text.delta', output_index=0, content_index=0, item_id=item['id'], delta=answer)
        pause = getattr(self.server, 'pause', None)
        if pause is not None:
            check(pause.wait(15), 'missing stream release')
        item['content'] = [dict(type='output_text', text=answer, annotations=[])]
        emit('response.output_item.done', output_index=0, item=item)
        emit('response.completed', response=dict(response, status='completed', output=[item]))


def isolated(root, home, host, port):
    binary = BUILDS[host][0]
    env = dict(HOME=str(root), CFFIXED_USER_HOME=str(root), PATH='/usr/bin:/bin',
               TMPDIR=str(root), CODEX_HOME=str(home))
    rules = f"""(version 1)
(deny default)
(allow process-exec (literal "{binary}"))
(allow file-read* file-map-executable (literal "{binary}") (subpath "/usr/lib") (subpath "/System/Library"))
(allow file-read* (literal "/") (literal "/dev/random") (literal "/dev/urandom"))
(allow file-read-metadata (literal "/private") (literal "/private/tmp") (literal "/private/etc")
      (subpath "/private/etc/codex") (subpath "/etc"))
(allow file-read* file-write* (subpath "{root}") (literal "/dev/null"))
(allow sysctl-read)
(allow mach-lookup (global-name "com.apple.cfprefsd.daemon") (global-name "com.apple.cfprefsd.agent"))
(allow user-preference-read (preference-domain "com.openai.codex"))
(allow ipc-posix-shm-read* (ipc-posix-name-prefix "apple.cfprefs."))
(allow system-socket (socket-domain AF_INET))
(allow network-outbound (remote ip "localhost:{port}"))"""
    return ['/usr/bin/sandbox-exec', '-p', rules, binary], env


class RpcError(Exception):
    pass


class Rpc:
    def __init__(self, proc):
        self.proc = proc
        self.seq = 0

    def receive(self, until):
        while time.monotonic() < until:
            if not select.select([self.proc.stdout], [], [], max(0, until-time.monotonic()))[0]:
                break
            line = self.proc.stdout.readline()
            if not line:
                raise RuntimeError('server exited')
            msg = json.loads(line)
            check('id' not in msg or 'method' not in msg, 'unexpected server request')
            return msg
        raise TimeoutError('server response')

    def send(self, method, params, notify=False):
        msg = {'method': method, 'params': params}
        if not notify:
            self.seq += 1
            msg['id'] = self.seq
        self.proc.stdin.write((json.dumps(msg)+'\n').encode())
        if notify:
            return
        until = time.monotonic() + 20
        while True:
            response = self.receive(until)
            if response.get('id') == self.seq:
                if 'error' in response:
                    raise RpcError(response['error']['message'])
                return response['result']

    def start(self, work):
        return self.send('thread/start', dict(threadSource='user', cwd=str(work),
                         modelProvider='fixture', model='offline-test', sandbox='read-only',
                         approvalPolicy='never'))['thread']['id']

    def turn(self, tid, marker):
        turn = self.send('turn/start', dict(threadId=tid, input=[dict(type='text', text=marker)]))['turn']
        until = time.monotonic() + 20
        while True:
            event = self.receive(until)
            if event.get('method') == 'turn/completed':
                params = event['params']
                check(params['threadId'] == tid and params['turn']['id'] == turn['id'], 'turn mismatch')
                check(params['turn']['status'] == 'completed', 'turn failed')
                return

    def recent(self):
        return self.send('thread/list', dict(limit=50, sortKey='updated_at', modelProviders=[],
                         archived=False, sourceKinds=[], useStateDbOnly=True))['data']

    def resume(self, tid):
        result = self.send('thread/resume', dict(threadId=tid, excludeTurns=True))
        check(result['thread']['id'] == tid, 'resume changed identity')


def prepare_home(home, port):
    home.mkdir(exist_ok=True)
    url = f'http://127.0.0.1:{port}/v1'
    config = f'''
model = "offline-test"
model_provider = "fixture"
cli_auth_credentials_store = "file"
approval_policy = "never"
sandbox_mode = "read-only"
[analytics]
enabled = false
[model_providers.fixture]
name = "Local fixture"
base_url = "{url}"
wire_api = "responses"
requires_openai_auth = false
request_max_retries = 0
stream_max_retries = 0
'''
    if not (home / 'config.toml').exists():
        (home / 'config.toml').write_text(config)
    return url


@contextmanager
def server(root, host, port, folder='shared'):
    home = root / folder
    url = prepare_home(home, port)
    cmd, env = isolated(root, home, host, port)
    with subprocess.Popen(cmd+['app-server'], cwd=root/'work', env=env, bufsize=0,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as p:
        try:
            rpc = Rpc(p)
            caps = dict(experimentalApi=True)
            if host == ORCA:
                caps.update(requestAttestation=False, mcpServerOpenaiFormElicitation=False,
                            extensions={'openai/standard-form-input': {}})
            info = dict(name=host, title='Orca' if host == ORCA else host,
                        version='0.0.0' if host == ORCA else '26.1201.41126')
            meta = rpc.send('initialize', dict(clientInfo=info, capabilities=caps))
            check(Path(meta['codexHome']).resolve() == home, 'unexpected home')
            rpc.send('initialized', {}, notify=True)
            cfg = rpc.send('config/read', dict(includeLayers=False))['config']
            check(cfg['model_provider'] == 'fixture' and cfg['model_providers']['fixture']['base_url'] == url,
                  'provider mismatch')
            yield rpc
        finally:
            p.stdin.close()
            try:
                p.wait(timeout=6)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()
                raise


def history(rpc, tid, count):
    thread = rpc.send('thread/read', dict(threadId=tid, includeTurns=True))['thread']
    turns = thread['turns']
    check(thread['id'] == tid and len(turns) == count, 'wrong history')
    check(all(t['status'] == 'completed' for t in turns), 'unfinished turn')
    check(len({t['id'] for t in turns}) == count, 'turn IDs')
    for i, turn in enumerate(turns, 1):
        check(any(item.get('text') == f'fixture-reply-{i}' for item in turn['items']), 'lost answer')


def refused(rpc, tid, expected):
    try:
        rpc.resume(tid)
    except RpcError as exc:
        check(expected in str(exc), 'unexpected rejection')
    else:
        raise RuntimeError('unexpected write access')


def listed(rpc, tid, origin):
    row, = [row for row in rpc.recent() if row['id'] == tid]
    check(row['source'] == 'vscode' and row['originator'] == origin, 'source mismatch')
    check(not row['ephemeral'] and row.get('threadSource') != 'ambient_suggestions', 'recent filter')


def parallel(a, http, tids):
    # The fixture cannot reply to either request until both POSTs reach it.
    http.overlap = threading.Barrier(2)
    http.release = threading.Event()
    pending = set()
    for tid, text in zip(tids, ('fixture-X', 'fixture-Y')):
        req = dict(threadId=tid, input=[dict(type='text', text=text)])
        pending.add((tid, a.send('turn/start', req)['turn']['id']))
    http.release.set()
    until = time.monotonic() + 20
    while pending:
        event = a.receive(until)
        if event.get('method') == 'turn/completed':
            params = event['params']
            check(params['turn']['status'] == 'completed', 'overlap failed')
            pending.remove((params['threadId'], params['turn']['id']))
    for tid, suffix in zip(tids, 'XY'):
        thread = a.send('thread/read', dict(threadId=tid, includeTurns=True))['thread']
        turn, = thread['turns']
        answers = [i.get('text') for i in turn['items'] if i['type'] == 'agentMessage']
        check(answers == ['fixture-reply-' + suffix], 'misrouted answer')
    check(not http.overlap.broken, 'no overlap')
    check(sorted(http.seen) == [['fixture-X'], ['fixture-Y']], 'crossed contexts')


def probe(first, second):
    with tempfile.TemporaryDirectory(prefix='work-e3-', dir='/private/tmp') as tmp, \
            ThreadingHTTPServer(('127.0.0.1', 0), Fixture) as http:
        root = Path(tmp)
        work = root/'work'
        work.mkdir()
        port = http.server_port
        http.seen = []
        http.overlap = None
        worker = threading.Thread(target=http.serve_forever, daemon=True)
        worker.start()
        try:
            with server(root, first, port) as a:
                tid = a.start(work)
                a.turn(tid, 'fixture-A')
                files = list((root/'shared/sessions').rglob('*'+tid+'*.jsonl'))
                check(len(files) == 1, 'missing local rollout')
                meta = json.loads(files[0].read_text().splitlines()[0])['payload']
                check(meta['id'] == tid and meta['cwd'] == str(work), 'rollout identity')
                check(meta['thread_source'] == 'user' and meta['history_mode'] == 'paginated',
                      'unexpected record type')
                with server(root, second, port) as b:
                    listed(b, tid, first)
                    history(b, tid, 1)
                    refused(b, tid, 'already has an active writer')
            with server(root, second, port) as b:
                listed(b, tid, first)
                b.resume(tid)
                b.turn(tid, 'fixture-B')
            with server(root, first, port) as a:
                history(a, tid, 2)
            with server(root, second, port, 'separate') as x:
                check(not x.recent(), 'leaked into separate home')
                refused(x, tid, 'no rollout found')
            cmd, env = isolated(root, root/'shared', ORCA, port)
            cp = subprocess.run(cmd+['exec', 'resume', '--skip-git-repo-check', tid, 'fixture-C'],
                                env=env, cwd=work, stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=20)
            check(cp.returncode == 0, 'CLI resume failed')
            with server(root, second, port) as b:
                history(b, tid, 3)
                pair = ['fixture-A', 'fixture-reply-1', 'fixture-B']
                check(http.seen == [pair[:1], pair, pair+['fixture-reply-2', 'fixture-C']],
                      'model input lost prior context or repeated a call')
                http.seen = []
                tids = [b.start(work), b.start(work)]
                check(len(set(tids)) == 2 and set(tids) <= set(b.send('thread/loaded/list', {})['data']),
                      'two distinct loaded threads required')
                parallel(b, http, tids)
        finally:
            http.shutdown()
            worker.join()
    check(not root.exists(), 'temporary home remains')
    print(f'{first} -> {second} -> CLI (simulated clients) | vscode | listed + read | writer blocked | '
          '3 turns | separate home empty | 2 concurrent threads')


def verify_builds():
    for path, sha in BUILDS.values():
        digest = hashlib.sha256()
        with Path(path).open('rb') as binary:
            for block in iter(lambda: binary.read(1024 * 1024), b''):
                digest.update(block)
        check(digest.hexdigest() == sha, 'build changed')


if __name__ == '__main__':
    verify_builds()
    probe(ORCA, DESK)
    probe(DESK, ORCA)
