"""A4: real macOS Codex App Servers, one stdio client per process.

The default command uses only the loopback Responses fixture. No protocol
frames, authentication contents, real paths or thread IDs go into evidence.
"""
import contextlib
import ctypes
import hashlib
import json
import os
import queue
import re
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

BINARY = Path('/opt/homebrew/lib/node_modules/@openai/codex/node_modules/'
              '@openai/codex-darwin-arm64/vendor/aarch64-apple-darwin/bin/codex')
DIGEST = '0c74a23811249746933bfb63fa345d14486cd88f199701b600ea503466e27532'
LOCAL = Path(__file__).resolve().parents[1] / '.local'
MODEL = 'gpt-6-luna'
MARKERS = ['A41', 'A42', 'A43', 'A44']


def check(value, reason):
    if not value:
        raise RuntimeError(reason)


def verify():
    check(sys.platform == 'darwin' and BINARY.resolve(strict=True) == BINARY, 'requires pinned macOS CLI')
    sha = hashlib.sha256()
    with BINARY.open('rb') as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b''):
            sha.update(chunk)
    check(sha.hexdigest() == DIGEST, 'CLI changed; review the experiment before running')
    (LOCAL / 'tmp').mkdir(parents=True, exist_ok=True)


def profile(root, port, auth=None):
    # No forks, keychain, home directory scanning or writes outside this run.
    check(re.fullmatch(r'[A-Za-z0-9_./-]+', str(root)), 'unsupported temporary path')
    rules = f'''(version 1)
(deny default)
(allow process-exec (literal "{BINARY}"))
(allow file-read* file-map-executable (literal "{BINARY}")
    (subpath "/usr/lib") (subpath "/System/Library"))
(allow file-read* (literal "/") (literal "/dev/random") (literal "/dev/urandom"))
(allow file-read-metadata (literal "/private") (literal "/private/tmp")
    (literal "/private/etc") (subpath "/private/etc/codex") (subpath "/etc"))
(allow file-read* file-write* (subpath "{root}") (literal "/dev/null"))
(allow sysctl-read)
(allow mach-lookup (global-name "com.apple.cfprefsd.daemon") (global-name "com.apple.cfprefsd.agent"))
(allow user-preference-read (preference-domain "com.openai.codex"))
(allow ipc-posix-shm-read* (ipc-posix-name-prefix "apple.cfprefs."))
(allow system-socket (socket-domain AF_INET))
(allow network-outbound (remote ip "localhost:{port}"))'''
    for parent in root.parents:
        rules += f'\n(allow file-read-metadata (literal "{parent}"))'
    if auth:
        check(re.fullmatch(r'[A-Za-z0-9_./-]+', str(auth)), 'unsupported native login path')
        rules += f'\n(allow file-read* (literal "{auth}") (subpath "/private/etc/ssl"))'
    return rules


def footprint(pid):
    info = (ctypes.c_uint64 * 20)()
    check(ctypes.CDLL(None).proc_pid_rusage(pid, 2, ctypes.byref(info)) == 0, 'sampling failed')
    return info[9]


class Server:
    def __init__(self, root, port, live=False):
        self.root = root
        self.live = live
        work, home = root / 'empty', root / 'codex'
        for directory in (work, home):
            directory.mkdir(parents=True, exist_ok=True)
        tmp = root / "tmp"
        tmp.mkdir(exist_ok=True)
        env = dict(HOME=str(root), CFFIXED_USER_HOME=str(root), CODEX_HOME=str(home), TMPDIR=str(tmp),
                   PATH='/usr/bin:/bin', WORK_QUIET='1')
        args = ['app-server', '--stdio']
        config = ['analytics.enabled=false', 'feedback.enabled=false',
                  'cli_auth_credentials_store="file"', 'web_search="disabled"',
                  'model_reasoning_effort="low"', 'check_for_update_on_startup=false']
        auth = None
        if live:
            # Native client only. Never copy, parse, refresh or print login data here.
            auth = Path.home() / '.codex' / 'auth.json'
            check(auth.is_file() and not auth.is_symlink(), 'no standard file-backed login')
            (home / 'auth.json').symlink_to(auth)
            env.update(SSL_CERT_FILE='/etc/ssl/cert.pem',
                       HTTPS_PROXY=f'http://127.0.0.1:{port}', HTTP_PROXY=f'http://127.0.0.1:{port}')
        else:
            config += ['model_provider="fixture"', 'model_providers.fixture.name="Fixture"',
                       f'model_providers.fixture.base_url="http://127.0.0.1:{port}/v1"',
                       'model_providers.fixture.wire_api="responses"',
                       'model_providers.fixture.request_max_retries=0',
                       'model_providers.fixture.stream_max_retries=0']
        for item in config:
            args.extend(['-c', item])
        self.work = '/' if live else str(work)
        native = ['/usr/bin/sandbox-exec', '-p', profile(root, port, auth), str(BINARY)]
        if live:
            status = subprocess.run(native + ['login', 'status'], env=env, cwd=self.work,
                                    capture_output=True, timeout=10, stdin=subprocess.DEVNULL)
            check(status.returncode == 0 and b'Logged in using ChatGPT' in status.stderr + status.stdout,
                  'native ChatGPT login required')
        self.proc = subprocess.Popen(native + args, cwd=self.work, env=env,
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=subprocess.DEVNULL, start_new_session=True)
        self.messages = queue.Queue()
        self.reader = threading.Thread(target=self._read, daemon=True)
        self.reader.start()
        self.seq = 0
        self.events = []
        self.answers = {}

    def _read(self):
        try:
            for line in self.proc.stdout:
                frame = json.loads(line)
                if self.live and frame.get('method') in ('error', 'warning'):
                    message = str(frame.get('params', {})).lower()
                    categories = ('timeout', 'certificate', 'connect', 'websocket', 'unauthorized',
                                  'permission denied', 'operation not permitted', 'retry', 'unsupported',
                                  '401', '403', '429', '502', '503', 'disconnected')
                    print('server notice', [tag for tag in categories if tag in message], flush=True)
                if frame.get('method', '').startswith('account/'):
                    continue
                self.messages.put((time.monotonic_ns(), frame))
        finally:
            self.messages.put((0, None))

    def close(self):
        graceful = self.proc.poll() is None
        if graceful:
            self.proc.stdin.close()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
                raise RuntimeError('server did not exit after EOF')
        self.reader.join(timeout=3)
        self.proc.stdin.close()
        self.proc.stdout.close()
        check(not self.reader.is_alive(), 'reader leaked')
        check(self.proc.returncode == (0 if graceful else -9), 'unexpected child exit code')

    def send(self, method, params):
        self.seq += 1
        obj = dict(method=method, params=params)
        if method != 'initialized':
            obj['id'] = self.seq
        self.proc.stdin.write(json.dumps(obj).encode() + b'\n')
        self.proc.stdin.flush()
        return self.seq

    def wait(self, predicate, timeout=20):
        end = time.monotonic() + timeout
        while not predicate():
            try:
                stamp, frame = self.messages.get(timeout=max(0, end-time.monotonic()))
            except queue.Empty:
                raise RuntimeError('timeout waiting for server event') from None
            check(frame is not None, 'unexpected EOF')
            if 'method' in frame:
                check('id' not in frame, 'unexpected approval or tool request')
                self.events.append((stamp, frame['method'], frame.get('params', {})))
            else:
                self.answers[frame['id']] = frame

    def answer(self, rid):
        self.wait(lambda: rid in self.answers)
        frame = self.answers.pop(rid)
        if 'error' in frame:
            raise RuntimeError('RPC error %s' % frame['error']['code'])
        return frame['result']

    def call(self, method, **params):
        return self.answer(self.send(method, params))

    def init(self):
        self.call('initialize', clientInfo=dict(name='work_a4', title='A4', version='0.1'))
        self.send('initialized', {})
        check(self.loaded() == set(), 'unexpected loaded threads')
        return self

    def loaded(self):
        return set(self.call('thread/loaded/list')['data'])

    def new(self):
        result = self.call('thread/start', cwd=self.work, model=MODEL, sandbox='read-only',
                           approvalPolicy='never', ephemeral=self.live,
                           baseInstructions='Return the requested literal only. Never use tools.',
                           developerInstructions='Only answer with the requested literal.')
        check(result['model'] == MODEL, 'model fallback')
        check(result['modelProvider'] == ('openai' if self.live else 'fixture'), 'unexpected provider')
        check(result['sandbox']['type'] == 'readOnly' and result['approvalPolicy'] == 'never',
              'unexpected sandbox')
        return result['thread']['id']

    def turn(self, tid, marker):
        return self.send('turn/start', dict(threadId=tid, effort='low',
                                           input=[dict(type='text', text='Reply only '+marker)]))

    def event(self, name, tid, turn):
        return [(t, p) for t, m, p in self.events if m == name and p.get('threadId') == tid
                and p['turn']['id'] == turn]

    def finish(self, tid, turn, marker):
        self.wait(lambda: self.event('turn/completed', tid, turn), timeout=90 if self.live else 20)
        began = self.event('turn/started', tid, turn)
        ended = self.event('turn/completed', tid, turn)
        check(len(began) == len(ended) == 1, 'duplicate or missing lifecycle')
        status = ended[0][1]['turn']['status']
        check(status == 'completed', 'turn status '+status)
        items = [p['item'] for _, m, p in self.events if m == 'item/completed'
                 and p.get('threadId') == tid and p.get('turnId') == turn]
        check(all(x['type'] in ('userMessage', 'agentMessage', 'reasoning') for x in items),
              'unexpected tool activity')
        check([x['text'].strip() for x in items if x['type'] == 'agentMessage'] == [marker],
              'misrouted reply')
        return began[0][0], ended[0][0]


@contextlib.contextmanager
def server(root, port, live=False):
    instance = Server(root, port, live)
    try:
        yield instance.init()
    finally:
        instance.close()


class Responses(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        fx = self.server
        body = self.rfile.read(int(self.headers.get('Content-Length', '0')))
        keys = [key for key in MARKERS if ('Reply only '+key).encode() in body]
        if self.path != '/v1/responses' or len(keys) != 1 or self.headers.get('Authorization'):
            fx.invalid = True
            self.send_error(400)
            return
        key = keys[0]
        with fx.condition:
            fx.hits.append(key)
            fx.condition.notify_all()
        gate = fx.first if fx.split and key == MARKERS[0] else fx.gate
        if not gate.wait(timeout=25):
            fx.invalid = True
            return
        item = dict(id='msg_'+key, type='message', role='assistant', status='completed',
                    content=[dict(type='output_text', text=key, annotations=[])])
        events = [
            dict(type='response.created', response=dict(id='resp_'+key, status='in_progress')),
            dict(type='response.output_item.done', output_index=0, item=item),
            dict(type='response.completed', response=dict(id='resp_'+key, status='completed',
                                                          output=[item]))]
        payload = ''.join('event: '+e['type']+'\ndata: '+json.dumps(e)+'\n\n' for e in events).encode()
        try:
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.send_header('Content-Length', str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)
        except (BrokenPipeError, ConnectionResetError):
            pass  # Intentional kill while the fixture holds the response.


@contextlib.contextmanager
def fixture():
    with ThreadingHTTPServer(('127.0.0.1', 0), Responses) as fx:
        fx.gate = threading.Event()
        fx.first = threading.Event()
        fx.split = False
        fx.condition = threading.Condition()
        fx.hits = []
        fx.invalid = False
        runner = threading.Thread(target=fx.serve_forever, daemon=True)
        runner.start()
        try:
            yield fx
        finally:
            fx.first.set()
            fx.gate.set()
            fx.shutdown()
            runner.join()


def record(path, jobs):
    # Owned by the test driver, outside all server sandboxes. No real accounts.
    with contextlib.closing(sqlite3.connect(path)) as db, db:
        db.execute("CREATE TABLE receipts(attempt TEXT PRIMARY KEY, profile TEXT, "
                   "thread TEXT, turn TEXT, UNIQUE(profile, thread))")
        db.executemany("INSERT INTO receipts VALUES(?,?,?,NULL)", jobs)


def reconcile(replacement, path):
    with contextlib.closing(sqlite3.connect(path.as_uri() + '?mode=ro', uri=True)) as db:
        rows = db.execute("SELECT thread,turn,attempt FROM receipts WHERE profile=?",
                          (replacement.root.name,)).fetchall()
    check(rows, 'no receipts for the restarted profile')
    # Missing acceptance is not evidence of non-execution. No send or resume here.
    return [history(replacement, t, u, key) if u else 'unconfirmed' for t, u, key in rows]


def launch_turns(owners, markers=MARKERS, ledger=None):
    tids = [s.new() for s in owners]
    check(len(set(tids)) == len(tids), 'unexpected thread reuse')
    for s in set(owners):
        check(s.loaded() == {t for t, o in zip(tids, owners) if o is s}, 'unexpected thread owner')
    if ledger:
        record(ledger, [(m, s.root.name, t) for m, s, t in zip(markers, owners, tids)])
    pending = [s.turn(t, marker) for s, t, marker in zip(owners, tids, markers)]
    turns = [s.answer(rid)['turn']['id'] for s, rid in zip(owners, pending)]
    if ledger:
        with contextlib.closing(sqlite3.connect(ledger)) as db, db:
            db.executemany('UPDATE receipts SET turn=? WHERE attempt=?', zip(turns, markers))
    for s, t, u in zip(owners, tids, turns):
        s.wait(lambda: s.event('turn/started', t, u))
    return list(zip(owners, tids, turns, markers))


def history(s, tid, turn, marker):
    meta = s.call('thread/read', threadId=tid)['thread']
    check(meta['id'] == tid, 'different thread')
    page = s.call('thread/turns/list', threadId=tid, itemsView='full')
    rows = page['data']
    check(len(rows) <= 1 and not page.get('nextCursor'), 'unexpected history')
    if not rows:
        return 'empty'
    row = rows[0]
    items = row['items']
    check(row['id'] == turn, 'different turn')
    replies = [x['text'].strip() for x in items if x['type'] == 'agentMessage']
    check(not replies or replies == [marker], 'history reply mismatch')
    return row['status'] + ('+reply' if replies else '+noReply')


def trial(shared, crash, split=False):
    with tempfile.TemporaryDirectory(dir=LOCAL/'tmp', prefix='a4-') as d, fixture() as fx:
        with contextlib.ExitStack() as stack:
            fx.split = split
            count = 1 if shared else 4
            hosts = [stack.enter_context(server(Path(d)/str(i), fx.server_port)) for i in range(count)]
            check(len({s.proc.pid for s in hosts}) == count, 'PID collision')
            baseline = sum(footprint(s.proc.pid) for s in hosts)
            ledger = Path(d) / 'receipts.sqlite'
            jobs = launch_turns(hosts * 4 if shared else hosts, ledger=ledger)
            with fx.condition:
                check(fx.condition.wait_for(lambda: len(fx.hits) >= 4, timeout=10), 'no concurrency')
            check(sorted(fx.hits) == MARKERS and not fx.invalid, 'unexpected requests')
            active = sum(footprint(s.proc.pid) for s in hosts)
            victim = hosts[0] if crash else None
            if split:
                fx.first.set()
                _, t, u, key = jobs[0]
                victim.finish(t, u, key)
                check(history(victim, t, u, key) == 'completed+reply', 'pre-crash read failed')
            if victim:
                victim.proc.kill()
                check(victim.proc.wait(timeout=5) == -9, 'kill not observed')
                victim.reader.join(timeout=2)
                check(not victim.reader.is_alive(), 'pipe still held')
            fx.gate.set()
            completed = int(split)
            for s, t, u, key in jobs:
                if s is not victim:
                    s.finish(t, u, key)
                    completed += 1
            snapshots = []
            if victim:
                with server(victim.root, fx.server_port) as replacement:
                    check(replacement.proc.pid != victim.proc.pid, 'no fresh process')
                    snapshots = reconcile(replacement, ledger)
                    check(reconcile(replacement, ledger) == snapshots, 'unstable repeated read')
                    check(not replacement.loaded(), 'read reactivated thread')
            for s, t, u, key in jobs:
                if s is not victim:
                    check(history(s, t, u, key) == 'completed+reply', 'lost valid reply')
            affected = (4 if shared else 1) if crash else 0
            check(completed == 4 - affected + int(split), 'wrong blast radius')
            expected = ['interrupted+noReply'] * (4-completed) + ['completed+reply'] * int(split)
            check(sorted(snapshots) == sorted(expected), 'restart evidence changed: '+str(snapshots))
        check(sorted(fx.hits) == MARKERS and not fx.invalid, 'replay detected')
        return dict(processes=count, killed=int(crash), oneCompletedBeforeKill=split,
                    concurrent=4, completed=completed,
                    unknown=4-completed, restartHistory=sorted(snapshots), requests=len(fx.hits),
                    idleMiB=round(baseline/2**20, 2), inFlightMiB=round(active/2**20, 2))


def missing_receipt():
    # The server received the turn, but the caller never consumed its RPC result.
    with tempfile.TemporaryDirectory(dir=LOCAL/'tmp', prefix='a4-') as d, fixture() as fx:
        root, ledger = Path(d) / '0', Path(d) / 'receipts.sqlite'
        with server(root, fx.server_port) as original:
            tid = original.new()
            record(ledger, [(MARKERS[0], root.name, tid)])
            original.turn(tid, MARKERS[0])
            with fx.condition:
                check(fx.condition.wait_for(lambda: len(fx.hits) == 1, timeout=10), 'missing request')
            original.proc.kill()
            check(original.proc.wait(timeout=5) == -9, 'kill not observed')
        fx.gate.set()
        with server(root, fx.server_port) as replacement:
            check(replacement.proc.pid != original.proc.pid, 'server not replaced')
            check(reconcile(replacement, ledger) == ['unconfirmed'], 'guessed missing acceptance')
            # Observe the native history separately. A candidate is not a verified receipt.
            rows = replacement.call('thread/turns/list', threadId=tid, itemsView='full')['data']
            check(len(rows) == 1 and rows[0]['status'] == 'interrupted', 'unexpected candidate')
            check(not replacement.loaded(), 'read reactivated thread')
        check(fx.hits == MARKERS[:1] and not fx.invalid, 'receipt loss caused replay')
        return dict(requests=1, persistedTurn=False, recovery='unconfirmed', candidate='interrupted')


def proxy_port():
    proxy = urllib.parse.urlsplit(os.environ.get('HTTPS_PROXY', ''))
    check(proxy.scheme == 'http' and proxy.hostname in ('127.0.0.1', 'localhost')
          and proxy.port and not proxy.username and not proxy.password, 'expected existing local proxy')
    return proxy.port


def check_model(s):
    models = s.call('model/list', limit=100)['data']
    return any(m['model'] == MODEL and any(e['reasoningEffort'] == 'low'
               for e in m['supportedReasoningEfforts']) for m in models)


def online():
    with tempfile.TemporaryDirectory(dir=LOCAL/'tmp', prefix='live-') as d:
        with server(Path(d)/'one', proxy_port(), live=True) as s:
            check(check_model(s), 'requested model unavailable')
            jobs = launch_turns([s, s], ['OK7', 'OK9'])
            print('two live turns started', flush=True)
            spans = [s.finish(t, u, key) for s, t, u, key in jobs]
            overlap = min(end for _, end in spans) - max(beg for beg, _ in spans)
            check(overlap > 0, 'non-overlapping turns')
            usage = []
            for _, t, u, _ in jobs:
                counts = [p['tokenUsage']['last'] for _, name, p in s.events
                          if name == 'thread/tokenUsage/updated' and
                          p.get('threadId') == t and p.get('turnId') == u and p.get('tokenUsage')]
                usage.append({k: counts[-1][k] for k in ('inputTokens', 'outputTokens', 'totalTokens')}
                             if counts else None)
        check(not list(Path(d).rglob('rollout-*.jsonl')), 'unexpected transcript')
        return dict(model=MODEL, effort='low', ephemeral=True, processes=1, completed=2,
                    matched=2, overlapMs=round(overlap/1e6, 1), usage=usage)


def offline():
    rows = []
    missing = []
    for n in range(3):
        for failed in (False, True):
            for shared in ([True, False] if n % 2 == 0 else [False, True]):
                row = dict(round=n+1, **trial(shared, failed))
                rows.append(row)
                print(row, flush=True)
        row = dict(round=n+1, **trial(True, True, split=True))
        rows.append(row)
        print(row, flush=True)
        missing.append(missing_receipt())
        print('missing receipt', missing[-1], flush=True)
    return {'matrix': rows, 'missingReceipt': missing}


if __name__ == '__main__':
    verify()
    if sys.argv[1:] == ['--live-chatgpt']:
        result = online()
        print(result)
        name = 'a4-live'
    else:
        check(len(sys.argv) == 1, 'expected no arguments or --live-chatgpt')
        result = offline()
        name = 'a4-local'
    (LOCAL / (name + '.json')).write_text(json.dumps(result, indent=2) + '\n')
    print('PASS', name)
