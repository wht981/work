"""C3 native probe. Local SSE only. Never grants a command approval."""
import json
import signal
import sys
import threading
import traceback

import live
from probe import require

ASK = 'item/commandExecution/requestApproval'
RESOLVED = 'serverRequest/resolved'


class Handler(live.Handler):
    def do_POST(self):
        body = self.read_input()
        s = self.server
        who, = [p['text'][-1] for m in body['input'] if m.get('role') == 'user'
                for p in m['content'] if p.get('text') in ('probe-A', 'probe-B')]
        outputs = [m['call_id'] for m in body['input'] if m.get('type') == 'function_call_output']
        with s.lock:
            s.receipts.append((who, outputs))
            n = sum(label == who for label, _ in s.receipts)
            require(n <= 2)
        send = self.begin_stream()
        if n == 2:
            require(who == 'A' and outputs == ['call_A'])
            self.write_message(send, who, s.gates)
            return
        require(not outputs)
        if who == 'B' and s.streaming:
            # Hold the response open after a single fragment. No synthetic terminal event.
            send('response.created', response=dict(id='resp_B'))
            item = dict(type='message', id='msg_B', role='assistant', content=[])
            send('response.output_item.added', output_index=0, item=item)
            send('response.output_text.delta', item_id='msg_B', output_index=0,
                 content_index=0, delta='pending-B')
            require(s.release_b.wait(15))
            return
        if who == 'A':
            require(s.release_a.wait(15))
        require(any(t.get('name') == 'exec_command' for t in body['tools']))
        cmd = 'work_fixture_never_run_' + who  # nonexistent, also no child exec in outer sandbox
        item = dict(type='function_call', call_id='call_' + who, name='exec_command',
                    arguments=json.dumps(dict(cmd=cmd)))
        res = dict(id='resp_call_' + who)
        send('response.created', response=res)
        send('response.output_item.done', output_index=0, item=item)
        send('response.completed', response=dict(**res, status='completed', output=[item]))


class Model(live.Fixture):
    def __init__(self):
        super().__init__(Handler)
        self.streaming = False
        self.release_a = threading.Event()
        self.release_b = threading.Event()
        super().finish_stream()  # let the final A text stream through

    def finish_stream(self):
        self.release_a.set()
        self.release_b.set()


class Client(live.Client):
    def receive(self):
        msg = json.loads(self.ws.recv(timeout=5))
        if 'method' in msg:
            require('id' not in msg or msg['method'] == ASK)
            require(msg['method'] not in ('configWarning', 'error'))
            self.events.append(msg)
        return msg

    def matching(self, method, tid):
        return [m for m in self.events
                if m['method'] == method and m['params'].get('threadId') == tid]

    def one(self, method, tid):
        # Notifications may precede the response to our outstanding call.
        while not self.matching(method, tid):
            require('method' in self.receive())
        event, = self.matching(method, tid)
        return event

    def approval(self, tid, turn, label):
        event = self.one(ASK, tid)
        p = event['params']
        require(type(event['id']) is int and p['turnId'] == turn)
        require(p['itemId'] == 'call_' + label)
        require(p['command'].split()[-1] == 'work_fixture_never_run_' + label)
        return event

    def waiting(self, tid):
        thread = self.call('thread/read', threadId=tid)['thread']
        require(thread['id'] == tid and thread['status']['type'] == 'active')
        require('waitingOnApproval' in thread['status']['activeFlags'])
        require(not self.matching(RESOLVED, tid) and not self.matching('turn/completed', tid))

    def mismatched_interrupt(self, tid, wrong_turn):
        self.seq += 1
        self.ws.send(json.dumps(dict(method='turn/interrupt', id=self.seq,
                                     params=dict(threadId=tid, turnId=wrong_turn))))
        while True:
            m = self.receive()
            if 'method' not in m:
                require(m['id'] == self.seq and m['error']['code'] == -32600)
                return

    def decline(self, ask):
        require(ask in self.events and ask['method'] == ASK)
        require(not self.matching(RESOLVED, ask['params']['threadId']))
        self.ws.send(json.dumps(dict(id=ask['id'], result=dict(decision='decline'))))

    def terminal(self, tid, turn, expected, ask):
        end = self.one('turn/completed', tid)['params']['turn']
        require(end['id'] == turn and end['status'] == expected)
        if ask:
            resolved = self.one(RESOLVED, tid)['params']
            require(resolved['requestId'] == ask['id'])
            item, = [m['params'] for m in self.matching('item/completed', tid)
                     if m['params']['item']['type'] == 'commandExecution']
            require(item['turnId'] == turn and item['item']['id'] == ask['params']['itemId'])
            require(item['item']['status'] == 'declined')
        row, = self.call('thread/turns/list', threadId=tid, itemsView='notLoaded')['data']
        require(row['id'] == turn and row['status'] == expected)


class Pending:
    """Host check on a real received request, scoped to its originating connection."""
    def __init__(self, client, event):
        self.client = client
        self.event = event
        self.sent = False

    def answer(self, thread, turn):
        p = self.event['params']
        if self.sent or (thread, turn) != (p['threadId'], p['turnId']):
            return False
        self.sent = True
        self.client.decline(self.event)
        return True


def pair(mode):
    with live.setup(Model, Client) as (new, work, url, http), new() as core, new() as peer:
        http.streaming = mode == 'stream'
        continuing = mode == 'continue'
        if continuing:
            http.gates[0].clear()
        right = peer if mode == 'split' else core
        a = live.prepare(core, work, url, 'untrusted')
        b = live.prepare(right, work, url, 'untrusted')
        require(a != b)
        ta = core.start(a, 'probe-A')
        focus = b  # host-side selection only, never sent to Codex
        tb = right.start(b, 'probe-B')
        require(ta != tb)
        if http.streaming:
            right.delta(b, tb, 'pending-B')
            ask_b = None
        else:
            ask_b = right.approval(b, tb, 'B')
            right.waiting(b)
        http.release_a.set()
        ask_a = core.approval(a, ta, 'A')
        require(ask_a['params']['threadId'] != focus)
        if ask_b:
            require(ask_b['id'] != ask_a['id'])
        pending = Pending(core, ask_a)
        require(not pending.answer(focus, tb))
        core.waiting(a)
        if continuing:
            require(pending.answer(a, ta))
            core.delta(a, ta, 'first ')
        right.mismatched_interrupt(b, ta)
        if ask_b:
            right.waiting(b)
        require(right.call('turn/interrupt', threadId=b, turnId=tb) == {})
        right.terminal(b, tb, 'interrupted', ask_b)
        http.release_b.set()
        if continuing:
            require(len(http.receipts) == 3 and not core.matching('turn/completed', a))
            http.gates[0].set()
        else:
            core.waiting(a)
            require(len(http.receipts) == 2)
            require(pending.answer(a, ta))
        require(not pending.answer(a, ta))
        core.terminal(a, ta, 'completed', ask_a)
        require(''.join(m['params']['delta'] for m in core.matching('item/agentMessage/delta', a)
                        if m['params']['turnId'] == ta) == 'first second third')
        peer.call('thread/read', threadId=a)
        require(not peer.matching(ASK, a))
        other = peer if right is core else core
        require(not other.matching(ASK, b))
        require(any('waitingOnApproval' in m['params']['status'].get('activeFlags', [])
                    for m in peer.matching('thread/status/changed', a)))
        require(core.calls.count('turn/start') + peer.calls.count('turn/start') == 2)
    require(sorted(http.receipts) == [('A', []), ('A', ['call_A']), ('B', [])])
    state = 'streaming' if continuing else 'waiting'
    print(mode, '| wrong pair -32600 | B interrupted | A', state, '→ completed | POST A2 B1')


def rejoin():
    with live.setup(Model, Client) as (new, work, url, http), new() as first, new() as second:
        http.release_a.set()
        tid = live.prepare(first, work, url, 'untrusted')
        turn = first.start(tid, 'probe-A')
        original = first.approval(tid, turn, 'A')
        second.waiting(tid)
        require(not second.matching(ASK, tid))
        thread = second.call('thread/resume', threadId=tid, excludeTurns=True)['thread']
        require(thread['id'] == tid)
        replay = second.approval(tid, turn, 'A')
        require(replay['id'] == original['id'])
        second.decline(replay)
        first.terminal(tid, turn, 'completed', original)
        second.terminal(tid, turn, 'completed', replay)
    require(http.receipts == [('A', []), ('A', ['call_A'])])
    print('rejoin | same pending request on both | second declined | both completed | POST A2')


if __name__ == '__main__':
    try:
        require(sys.platform == 'darwin' and len(sys.argv) == 1 and live.websockets.__version__ == '15.0.1')
        require(live.BINARY.resolve(strict=True) == live.BINARY and live.digest() == live.SHA256)
        signal.signal(signal.SIGALRM, live.timeout)
        for name in ('shared', 'split', 'stream', 'continue', 'rejoin'):
            signal.alarm(35)
            if name == 'rejoin':
                rejoin()
            else:
                pair(name)
            signal.alarm(0)
        print('PASS | Codex 0.178.0 | loopback fixture only | zero grants | temporary roots removed')
    except Exception as exc:
        signal.alarm(0)
        print('probe lines', [f.lineno for f in traceback.extract_tb(exc.__traceback__)
                              if f.filename == __file__], type(exc).__name__)
        sys.exit('STOP | 结果未知，禁止自动补发。')
