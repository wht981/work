"""E6. Three simulated clients, one real local Codex process, no external model."""
from contextlib import contextmanager, ExitStack
import hashlib
from http.server import ThreadingHTTPServer
import json
from pathlib import Path
import re
import secrets
import select
import subprocess
import sys
import tempfile
import threading
import time

from websockets.sync.client import connect

sys.path.insert(0, str(Path(__file__).resolve().parent))
from check_handoff import (DESK, ORCA, Fixture, Rpc, check, history, isolated,
                           prepare_home, verify_builds)


@contextmanager
def listener(root, home, host, port):
    cmd, env = isolated(root, home, host, port)
    cmd[2] += '\n(allow network-bind network-inbound (local ip "localhost:*"))'
    env.update(NO_PROXY='127.0.0.1,localhost', no_proxy='127.0.0.1,localhost')
    token = secrets.token_hex(32)
    args = ['app-server', '--listen', 'ws://127.0.0.1:0', '--ws-auth', 'capability-token',
            '--ws-token-sha256', hashlib.sha256(token.encode()).hexdigest()]
    with subprocess.Popen(cmd+args, env=env, cwd=root/'work', stdin=subprocess.DEVNULL,
                          stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, bufsize=0) as proc:
        try:
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline and select.select([proc.stderr], [], [], 2)[0]:
                line = proc.stderr.readline()
                check(line, 'listener exited')
                match = re.search(rb'listening on: (ws://127\.0\.0\.1:\d+)', line)
                if match:
                    yield match[1].decode()+'/rpc', token
                    return
            raise TimeoutError('listener')
        finally:
            if proc.poll() is None:
                proc.terminate()
            try:
                proc.wait(4)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


class Client:
    start = Rpc.start
    resume = Rpc.resume

    def __init__(self, socket, home, name):
        self.socket = socket
        self.seq = 0
        self.events = []
        meta = self.send('initialize', dict(clientInfo=dict(name=name, version='1'),
                                            capabilities=dict(experimentalApi=True)))
        check(Path(meta['codexHome']) == home, 'unexpected profile')
        self.socket.send(json.dumps(dict(method='initialized', params={})))

    def receive(self, deadline):
        msg = json.loads(self.socket.recv(timeout=max(0, deadline-time.monotonic())))
        if 'method' in msg:
            check('id' not in msg, 'unexpected server request')
            self.events.append(msg)
        return msg

    def send(self, method, params):
        self.seq += 1
        self.socket.send(json.dumps(dict(method=method, id=self.seq, params=params)))
        deadline = time.monotonic()+10
        while time.monotonic() < deadline:
            msg = self.receive(deadline)
            if msg.get('id') == self.seq:
                check('result' in msg, method+' failed')
                return msg['result']
        raise TimeoutError(method)

    def event(self, method, tid, turn):
        deadline = time.monotonic()+10
        while time.monotonic() < deadline:
            for i, msg in enumerate(self.events):
                p = msg['params']
                if (msg['method'] == method and p.get('threadId') == tid
                        and p.get('turnId', p.get('turn', {}).get('id')) == turn):
                    return self.events.pop(i)['params']
            self.receive(deadline)
        raise TimeoutError(method)

    def begin(self, tid, marker):
        result = self.send('turn/start', dict(threadId=tid, input=[dict(type='text', text=marker)]))
        return result['turn']['id']

    def done(self, tid, turn):
        data = self.event('turn/completed', tid, turn)
        check(data['turn']['status'] == 'completed', 'turn failed')


def probe(host):
    with tempfile.TemporaryDirectory(dir='/private/tmp', prefix='work-e6-') as tmp, \
            ThreadingHTTPServer(('127.0.0.1', 0), Fixture) as http, ExitStack() as stack:
        root = Path(tmp)
        work, home = root/'work', root/'shared'
        work.mkdir()
        http.overlap, http.seen = None, []
        worker = threading.Thread(target=http.serve_forever, daemon=True)
        worker.start()
        stack.callback(worker.join)
        stack.callback(http.shutdown)
        prepare_home(home, http.server_port)
        url, token = stack.enter_context(listener(root, home, host, http.server_port))

        def client(name):
            socket = stack.enter_context(connect(url, proxy=None, open_timeout=5, close_timeout=1,
                                                 additional_headers={'Authorization': 'Bearer '+token}))
            return Client(socket, home, name)

        a, b, reader = [client('fixture-'+k) for k in 'abc']
        tid = a.start(work)
        a.done(tid, a.begin(tid, 'fixture-A'))
        history(reader, tid, 1)
        b.resume(tid)
        http.pause = threading.Event()
        try:
            turn = b.begin(tid, 'fixture-B')
            for peer in (a, b):
                delta = peer.event('item/agentMessage/delta', tid, turn)
                user = peer.event('item/completed', tid, turn)['item']
                check(user['type'] == 'userMessage' and user['content'][0]['text'] == 'fixture-B',
                      'user message mismatch')
                check(delta['delta'] == 'fixture-reply-2', 'delta mismatch')
                check(not any(e['method'] == 'turn/completed' and e['params']['turn']['id'] == turn
                              for e in peer.events), 'premature completion')
        finally:
            http.pause.set()
        a.done(tid, turn)
        b.done(tid, turn)
        turn = a.begin(tid, 'fixture-C')
        b.done(tid, turn)
        a.done(tid, turn)
        history(reader, tid, 3)
        methods = {m['method'] for m in reader.events}
        check('thread/status/changed' in methods, 'missing global update')
        check(not methods.intersection({'item/agentMessage/delta', 'item/completed', 'turn/completed'}),
              'read-only observer received subscribed events')
        b.socket.close()
        a.done(tid, a.begin(tid, 'fixture-D'))
        b = client('fixture-b')
        b.resume(tid)
        history(b, tid, 4)
        prefix = []
        for i, letter in enumerate('ABCD', 1):
            prefix.append('fixture-'+letter)
            check(http.seen[i-1] == prefix, 'lost context')
            prefix.append('fixture-reply-'+str(i))

        http.pause.clear()
        try:
            turn = a.begin(tid, 'fixture-E')
            b.event('item/agentMessage/delta', tid, turn)
            check(b.begin(tid, 'fixture-F') == turn, 'overlap did not join active turn')
        finally:
            http.pause.set()
        a.done(tid, turn)
        b.done(tid, turn)
        check(http.seen[4:] == [prefix+['fixture-E'], prefix+['fixture-E', 'fixture-F']],
              'unexpected input after steering')
    check(not root.exists(), 'temporary home remains')
    print(host, '| 2 live subscribers | read only: no body events | 4 turns after reconnect | E+F one turn')


if __name__ == '__main__':
    verify_builds()
    probe(DESK)
    probe(ORCA)
