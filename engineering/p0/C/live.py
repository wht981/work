"""C3: one temporary Codex server, authenticated WebSockets and loopback-only fake SSE."""
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import secrets
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

import websockets
from websockets.sync.client import connect as open_ws

from blank import BINARY, SHA256, check_boundary, digest, sandbox, timeout
from probe import require


@contextmanager
def launch(root, port):
    home, work, tmp = (root / name for name in ('profile', 'work', 'tmp'))
    for folder in (home, work, tmp):
        folder.mkdir()
    check_boundary(root)
    token = secrets.token_urlsafe(32)
    key = root / 'ws-local'
    key.write_text(token)
    key.chmod(0o600)
    url = f'http://127.0.0.1:{port}/v1'
    (home / 'config.toml').write_text(f'''
model_provider = "fixture"
model = "fixture-local"
cli_auth_credentials_store = "file"
approval_policy = "never"
sandbox_mode = "read-only"
[analytics]
enabled = false
[model_providers.fixture]
name = "fixture"
base_url = "{url}"
wire_api = "responses"
requires_openai_auth = false
request_max_retries = 0
stream_max_retries = 0
''')
    env = dict(CFFIXED_USER_HOME=str(root), HOME=str(root), CODEX_HOME=str(home),
               TMPDIR=str(tmp), PATH='/usr/bin:/bin')
    cmd = sandbox(root)
    cmd[2] += f'''
(allow mach-lookup (global-name "com.apple.cfprefsd.daemon") (global-name "com.apple.cfprefsd.agent"))
(allow user-preference-read (preference-domain "com.openai.codex"))
(allow ipc-posix-shm-read* (ipc-posix-name-prefix "apple.cfprefs."))
(allow system-socket (socket-domain AF_INET))
(allow network-bind network-inbound (local ip "localhost:*"))
(allow network-outbound (remote ip "localhost:{port}"))
'''
    cmd += ['app-server', '--listen', 'ws://127.0.0.1:0', '--ws-auth', 'capability-token', '--ws-token-file', str(key)]
    with tempfile.TemporaryFile(dir=root) as log:
        child = subprocess.Popen(cmd, cwd=work, env=env, stdin=subprocess.DEVNULL,
                                 stdout=subprocess.DEVNULL, stderr=log)
        try:
            for _ in range(200):
                info = re.search(rb'listening on: (ws://127[.]0[.]0[.]1:[0-9]+)', os.pread(log.fileno(), 10000, 0))
                if child.poll() is not None or info:
                    break
                time.sleep(.025)
            require(info and child.poll() is None)
            sock = (info[1].decode(), token)
            yield sock, home, work, url
            require(child.poll() is None and not any(work.iterdir()))
        finally:
            if child.poll() is None:
                child.terminate()
                try:
                    child.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()


class Fixture(ThreadingHTTPServer):
    """One artificial Responses stream per accepted POST. No tools or redirects."""
    daemon_threads = False

    def __init__(self, handler=None):
        super().__init__(('127.0.0.1', 0), handler or Handler)
        self.gates = [threading.Event() for _ in range(3)]
        self.receipts = []
        self.failed = threading.Event()
        self.lock = threading.Lock()

    def get_request(self):
        conn, address = super().get_request()
        conn.settimeout(5)
        return conn, address

    def handle_error(self, *_):
        self.failed.set()  # Never log request bodies or headers.

    def finish_stream(self):
        for gate in self.gates:
            gate.set()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def send_error(self, *args, **kwargs):
        self.server.failed.set()
        super().send_error(*args, **kwargs)

    def read_input(self):
        size = int(self.headers.get('Content-Length', 0))
        require(self.path == '/v1/responses' and 0 < size < 2000000)
        require('Authorization' not in self.headers)
        body = json.loads(self.rfile.read(size))
        require(body['model'] == 'fixture-local' and body['stream'])
        return body

    def do_POST(self):
        s = self.server
        body = self.read_input()
        markers = {part.get('text') for item in body['input'] if item.get('role') == 'user'
                   for part in item['content'] if part.get('type') == 'input_text'}
        with s.lock:
            s.receipts.append(('writer-A' in markers, 'writer-B' in markers))
            n = len(s.receipts)
            require(n <= 2)
        send = self.begin_stream()
        self.write_message(send, n, s.gates)

    def begin_stream(self):
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()

        def send(kind, **kw):
            data = json.dumps(dict(type=kind, **kw))
            self.wfile.write(f'event: {kind}\ndata: {data}\n\n'.encode())
            self.wfile.flush()

        return send

    def write_message(self, send, n, gates):
        item = dict(type='message', id=f'msg_{n}', role='assistant', content=[])
        res = dict(id=f'resp_{n}')
        send('response.created', response=res)
        send('response.output_item.added', output_index=0, item=item)
        for piece, gate in zip(['first ', 'second ', 'third'], gates):
            send('response.output_text.delta', item_id=item['id'], output_index=0,
                 content_index=0, delta=piece)
            require(gate.wait(15))
        item.update(status='completed', content=[dict(type='output_text',
                    text='first second third', annotations=[])])
        send('response.output_item.done', output_index=0, item=item)
        send('response.completed', response=dict(**res, status='completed', output=[item]))


class Client:
    def __init__(self, ws, home):
        self.ws = ws
        self.seq = 0
        self.events = []
        self.calls = []
        result = self.call('initialize', clientInfo=dict(name='p0_c3', version='1'))
        require(result['codexHome'] == str(home))
        ws.send(json.dumps(dict(method='initialized')))

    def receive(self):
        msg = json.loads(self.ws.recv(timeout=5))
        if 'method' in msg:
            require('id' not in msg and msg['method'] not in ('configWarning', 'error'))
            self.events.append(msg)
        return msg

    def call(self, method, **params):
        self.seq += 1
        self.calls.append(method)
        self.ws.send(json.dumps(dict(method=method, id=self.seq, params=params)))
        while True:
            msg = self.receive()
            if 'method' not in msg:
                require(msg['id'] == self.seq and 'error' not in msg)
                return msg['result']

    def wait(self, method, tid):
        while True:
            msg = self.receive()
            if msg['method'] == method:
                require(msg['params']['threadId'] == tid)
                return msg['params']

    def delta(self, tid, turn, text):
        p = self.wait('item/agentMessage/delta', tid)
        require(p['turnId'] == turn and p['delta'] == text)

    def passive(self):
        require(not any(m['method'].startswith(('turn/', 'item/')) for m in self.events))

    def snapshot(self, tid, turn, done=False):
        # Check one known thread on this server. This fixture has exactly one turn.
        require(tid in self.call('thread/loaded/list', limit=1)['data'])
        thread = self.call('thread/read', threadId=tid)['thread']
        require(thread['id'] == tid and not thread['turns'])
        require(thread['status']['type'] == ('idle' if done else 'active'))
        page = self.call('thread/turns/list', threadId=tid, limit=1, itemsView='notLoaded')
        row, = page['data']
        require(row['id'] == turn and row['status'] == ('completed' if done else 'inProgress'))
        require(not page.get('nextCursor') and not row['items'])

    def start(self, tid, text):
        turn = self.call('turn/start', threadId=tid, input=[dict(type='text', text=text)])['turn']
        require(turn['status'] == 'inProgress' and turn['id'])
        return turn['id']


@contextmanager
def connect(sock, home, client=Client):
    with open_ws(sock[0], additional_headers={'Authorization': 'Bearer ' + sock[1]},
                 proxy=None, open_timeout=4, close_timeout=2, ping_interval=None,
                 max_size=4*1024*1024) as ws:
        yield client(ws, home)


@contextmanager
def setup(fixture=Fixture, client=Client):
    with tempfile.TemporaryDirectory(dir='/private/tmp', prefix='c3-') as d, fixture() as http:
        root = Path(d)
        worker = threading.Thread(target=http.serve_forever, args=(.05,))
        worker.start()
        try:
            with launch(root, http.server_port) as (sock, home, work, url):
                yield lambda: connect(sock, home, client), work, url, http
        finally:
            http.finish_stream()
            http.shutdown()
            worker.join()
    require(not root.exists() and not http.failed.is_set())


def prepare(a, work, url, approval='never'):
    require(approval in ('never', 'untrusted'))
    c = a.call('config/read', includeLayers=False)['config']
    require(c['model_provider'] == 'fixture' and c['model'] == 'fixture-local')
    f = c['model_providers']['fixture']
    require(f['base_url'] == url and f['wire_api'] == 'responses')
    require(f['stream_max_retries'] == f['request_max_retries'] == 0)
    require(not any(f[k] for k in ('requires_openai_auth', 'env_key', 'experimental_bearer_token',
                                   'auth', 'credential_file', 'http_headers', 'env_http_headers')))
    x = a.call('thread/start', modelProvider='fixture', model='fixture-local',
               cwd=str(work), sandbox='read-only', approvalPolicy=approval)
    require(x['modelProvider'] == 'fixture' and x['model'] == 'fixture-local')
    require(x['cwd'] == str(work) and x['approvalPolicy'] == approval)
    require(x['sandbox'] == dict(type='readOnly', networkAccess=False))
    return x['thread']['id']


class OneAttempt:
    """Test-only grant for one owner and one thread. Never reclaim on lost ack."""
    def __init__(self, owner, tid):
        self.owner, self.tid = owner, tid
        self.lock = threading.Lock()
        self.used = False

    def dispatch(self, caller, tid, text):
        with self.lock:
            if caller is not self.owner or tid != self.tid or self.used:
                return None
            self.used = True
        return caller.start(tid, text)


def check_reconnect(r, tid, turn, http, observer=None):
    r.snapshot(tid, turn)
    require(http.receipts == [(True, False)])
    http.finish_stream()
    if observer:
        end = observer.wait('turn/completed', tid)['turn']
        require(end['id'] == turn and end['status'] == 'completed')
    else:
        # No listener left. Poll a bounded read until the terminal state arrives.
        for _ in range(50):
            if r.call('thread/read', threadId=tid)['thread']['status']['type'] == 'idle':
                break
            time.sleep(.05)
    r.snapshot(tid, turn, done=True)
    r.passive()
    require(set(r.calls) == {'initialize', 'thread/loaded/list', 'thread/read', 'thread/turns/list'})


def scenario(mode):
    with setup() as (new, work, url, http), new() as a, new() as b:
        tid = prepare(a, work, url)
        grant = OneAttempt(a, tid)
        require(not grant.dispatch(b, tid, 'writer-B'))
        turn = grant.dispatch(a, tid, 'writer-A')
        a.delta(tid, turn, 'first ')
        b.snapshot(tid, turn)
        b.passive()
        require(any(m['method'] == 'thread/started' and m['params']['thread']['id'] == tid
                    for m in b.events))
        require(any(m['method'] == 'thread/status/changed' and m['params']['threadId'] == tid
                    and m['params']['status']['type'] == 'active' for m in b.events))
        require(http.receipts == [(True, False)])
        if mode in ('guarded', 'unguarded'):
            # Keep A and B connected through completion in both controls.
            if mode == 'unguarded':
                require(b.start(tid, 'writer-B') == turn)
            else:
                require(not grant.dispatch(b, tid, 'writer-B'))
                require(not grant.dispatch(a, tid, 'writer-A'))
                require('turn/start' not in b.calls and a.calls.count('turn/start') == 1)
            http.finish_stream()
            end = a.wait('turn/completed', tid)['turn']
            require(end['id'] == turn and end['status'] == 'completed')
            b.snapshot(tid, turn, done=True)
            b.passive()
            require(any(m['method'] == 'thread/status/changed' and m['params']['threadId'] == tid
                        and m['params']['status']['type'] == 'idle' for m in b.events))
            if mode == 'unguarded':
                require(len(http.receipts) == 2 and http.receipts[1][1])
        else:
            if mode == 'subscribe':
                http.gates[0].set()
                a.delta(tid, turn, 'second ')
                b.snapshot(tid, turn)
                b.passive()
                x = b.call('thread/resume', threadId=tid)['thread']
                require(x['id'] == tid and x['status']['type'] == 'active')
                require(x['turns'][-1]['id'] == turn and x['turns'][-1]['status'] == 'inProgress')
                items = x['turns'][-1]['items']
                require(any(i['type'] == 'agentMessage' and i['text'].strip() == 'first second'
                            for i in items))
                http.gates[1].set()
                a.delta(tid, turn, 'third')
                b.delta(tid, turn, 'third')
                a.ws.close()
                with new() as r:
                    check_reconnect(r, tid, turn, http, b)
            else:
                require(mode == 'drop')
                for c in (a, b):
                    c.ws.socket.shutdown(socket.SHUT_RDWR)
                    c.ws.close()
                time.sleep(.4)
                with new() as r:
                    check_reconnect(r, tid, turn, http)
    if mode != 'unguarded':
        require(http.receipts == [(True, False)])
    print(mode, '| matched original turn through completed | local POSTs', len(http.receipts))


if __name__ == '__main__':
    try:
        require(sys.platform == 'darwin' and len(sys.argv) == 1 and websockets.__version__ == '15.0.1')
        require(BINARY.resolve(strict=True) == BINARY and digest() == SHA256)
        signal.signal(signal.SIGALRM, timeout)
        for name in ('subscribe', 'drop', 'unguarded', 'guarded'):
            signal.alarm(35)
            scenario(name)
            signal.alarm(0)
        print('PASS | Codex 0.178.0 | fixture only | temporary roots removed')
    except Exception as exc:
        signal.alarm(0)
        import traceback
        lines = [frame.lineno for frame in traceback.extract_tb(exc.__traceback__)
                 if frame.filename == __file__]
        print('live.py', lines, type(exc).__name__)
        sys.exit('STOP | 未取得完整证据，禁止自动重发。')
