"""Synthetic macOS tests only. Every process and database has a short-lived owner."""
import ctypes as c
import json
import os
import resource
import socket
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager, closing
from pathlib import Path

BIN = Path(os.environ['CARGO_TARGET_DIR']).resolve() / 'release'
LIB = c.CDLL(None)


def check(condition, message):
    if not condition:
        raise AssertionError(message)


def until(fn, timeout=12):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = fn()
        if result:
            return result
        time.sleep(.02)
    raise TimeoutError(fn)


def request(op='status', endpoint='core.sock', **args):
    with socket.socket(socket.AF_UNIX) as channel:
        channel.settimeout(4)
        channel.connect(endpoint)
        channel.sendall(json.dumps(dict(op=op, **args)).encode() + b'\n')
        with channel.makefile('rb') as reader:
            return json.loads(reader.readline())


def idle():
    state = request()
    return state if not (state['active'] or state['queued']) else None


def children():
    return [worker['pid'] for worker in request()['workers']]


def gone(pids):
    for pid in pids:
        try:
            os.kill(pid, 0)
            return False
        except ProcessLookupError:
            pass
    return True


def start_host(layout='shared', shell=False, client=False):
    Path("a3.fixture").write_text("synthetic-only")
    binary = 'a3-shell' if shell else 'a3-host'
    env = {k: os.environ[k] for k in ['PATH', 'TMPDIR', 'WORK_QUIET']}
    env.update(HOME=os.getcwd(), TMPDIR=os.getcwd())
    return subprocess.Popen([BIN / binary, 'client' if client else layout], env=env,
                            stdin=subprocess.DEVNULL, start_new_session=True)


@contextmanager
def launch(layout='shared', shell=False, client=False):
    proc = start_host(layout, shell, client)
    endpoint = 'view.sock' if shell else 'core.sock'

    def ready():
        check(proc.poll() is None, f'premature exit {proc.returncode}')
        try:
            state = request(endpoint=endpoint)
            return state.get('view') if shell else state['host'] == proc.pid
        except (FileNotFoundError, ConnectionRefusedError):
            return False
    try:
        until(ready)
        yield proc
    finally:
        if proc.poll() is None:
            try:
                request('quit', endpoint=endpoint)
                check(proc.wait(timeout=6) == 0, 'unclean shutdown')
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait()


def batch(count, delay=200, offset=0):
    return [dict(id=i, session=i, scope=i % 2, delay=delay) for i in range(offset, offset+count)]


def submit(tasks):
    return request('submit', tasks=tasks)


def failures(layout):
    with launch(layout):
        jobs = batch(8, 1500)
        check(submit(jobs)['new'] == 8, 'initial admission')
        until(lambda: request()['accepted'] == 8)
        check(submit(jobs)['new'] == 0, 'duplicate was executed')
        check(submit([dict(jobs[0], delay=10)])['error'] == 'conflict', 'id reuse')
        check(submit([dict(jobs[0], id=42)])['error'] == 'busy', 'two writers')
        check(submit([dict(jobs[0], scope=8)])['error'] == 'invalid', 'unregistered scope')
        check(submit(batch(130, offset=100))['error'] == 'capacity', 'unbounded queue')
        before = children()
        request('fail', slot=0)
        state = until(idle)
        lost = 4 if layout == 'shared' else 1
        check(state['unknown'] == lost and state['done'] == 8-lost, state)
        check(submit(jobs)['new'] == 0, 'replayed unknown')
        check(submit([dict(jobs[0], id=43)])['error'] == 'busy', 'unknown overwritten')
        check(submit(batch(8, 20, 50))['new'] == 8, 'pool unavailable')
        state = until(idle)
        check(state['done'] == 16-lost and state['unknown'] == lost, state)
        after = children()
        check(before[0] != after[0] and before[1:] == after[1:], 'unrelated process restarted')
        check(state['sent'] == 16 and seen() == list(range(8)) + list(range(50, 58)),
              'duplicate dispatch')
    until(lambda: gone(before + after))
    return dict(layout=layout, unknown=lost, unaffected=8-lost, replacement=1, sends=16)


@contextmanager
def profile():
    saved = Path.cwd()
    with tempfile.TemporaryDirectory(prefix='a3-', dir=os.environ['TMPDIR']) as path:
        os.chdir(path)
        try:
            yield
        finally:
            os.chdir(saved)


def seen():
    return sorted(int(line) for f in Path('.').glob('received-*') for line in f.read_text().splitlines())


def window(op='status'):
    return request(op, endpoint='view.sock')


def windows():
    with launch(shell=True) as shell:
        check(window()['view']['host'] == shell.pid, 'wrong embedded core')
        submit(batch(8, 850))
        until(lambda: request()['accepted'] == 8)
        pids = children()
        window('close')
        until(lambda: not window()['exists'] and window()['view'] is None)
        check(request()['active'] > 0, 'window did not close during execution')
        check(until(idle)['done'] == 8, 'background progress')
        window('open')
        rendered = until(lambda: window()['view'])
        check(rendered['host'] == shell.pid and rendered['done'] == 8, rendered)
        submit(batch(2, 9000, 10))
        until(lambda: request()['accepted'] == 2)
    until(lambda: gone(pids))
    with launch(shell=True) as after:
        check(after.pid != shell.pid, 'expected fresh shell')
        state = window()['view']
        check(state['done'] == 8 and state['unknown'] == 2, state)
        check(not children() and seen() == list(range(8)) + [10, 11], 'unexpected replay')
    return {'closedWindowCompleted': 8, 'interruptedOnQuit': 2, 'automaticReplay': 0}


def reconnect():
    with launch() as daemon:
        with launch(shell=True, client=True) as first:
            check(window()['view']['host'] == daemon.pid, 'wrong daemon')
            submit(batch(8, 1300))
            until(lambda: request()['accepted'] == 8)
            pids = children()
        check(request()['active'] > 0 and first.poll() == 0, 'shell did not exit during execution')
        check(until(idle)['done'] == 8, 'task not completed while detached')
        with launch(shell=True, client=True) as second:
            view = window()['view']
            check(second.pid != first.pid and view['host'] == daemon.pid and view['done'] == 8, view)
            check(children() == pids and seen() == list(range(8)), 'wrong worker set or replay')
    until(lambda: gone(pids))
    return {'completedWithoutShell': 8, 'newShellSameHost': True, 'automaticReplay': 0}


def trim():
    with launch():
        jobs = batch(8, 1600)
        for job in jobs[1::2]:
            job['delay'] = 180
        submit(jobs)
        until(lambda: request()['accepted'] == 8)
        before = children()
        check(request('trim')['released'] == 0, 'trimmed busy process')
        until(lambda: request()['done'] == 4)
        check(request('trim')['released'] == 1 and children() == before[:1], 'wrong idle process')
        until(lambda: gone(before[1:]))
        check(until(idle)['done'] == 8, 'interrupted live tasks')
        check(request('trim')['released'] == 1 and not children(), 'idle process leak')
        until(lambda: gone(before))
        submit(batch(1, 10, 9))
        after = children()
        check(len(after) == 1 and after[0] not in before, 'wrong restart scope')
        check(until(idle)['done'] == 9 and seen() == list(range(8)) + [9], 'trim replay')
    until(lambda: gone(after))
    return {'busyReleased': 0, 'partiallyIdleReleased': 1, 'remainingReleased': 1, 'onDemand': 1}


def recovery():
    with launch() as daemon:
        duplicate = start_host()
        check(duplicate.wait(timeout=4) == 23, 'duplicate core took ownership')
        check(request()['host'] == daemon.pid, 'socket ownership changed')
        job = dict(batch(1)[0], lose_ack=True)
        submit([job])
        check(until(idle)['unknown'] == 1 and seen() == [0], 'lost receipt')
        check(submit([job])['new'] == 0, 'lost receipt retried')
        queued = batch(12, 10000, 2)
        submit(queued)
        until(lambda: request()['accepted'] == 8)
        workers = children()
        daemon.kill()
        daemon.wait(timeout=5)
    until(lambda: gone(workers))
    received = seen()
    check(len(received) == 9 and len(set(received)) == 9, received)
    with launch() as fresh:
        state = request()
        check(fresh.pid != daemon.pid, 'process was not restarted')
        check(state['unknown'] == 9 and state['held'] == 4 and state['sent'] == 9, state)
        check(submit(queued)['new'] == 0 and not children(), 'automatic retry')
        check(submit(batch(2, 10, 40))['new'] == 2, 'unrelated work blocked')
        check(until(idle)['done'] == 2 and seen() == received+[40, 41], 'replayed on recovery')
        pids = children()
    until(lambda: gone(pids))
    return {'lostAck': 1, 'interrupted': 8, 'heldUnsent': 4, 'replayed': 0, 'newCompleted': 2}


def physical(pid):
    # macOS rusage_info_v2. UUID plus 18 uint64s, including ri_phys_footprint.
    info = (c.c_uint64 * 20)()
    check(LIB.proc_pid_rusage(pid, 2, c.byref(info)) == 0, 'process sampling failed')
    return info[9]


def cpu():
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return usage.ru_utime + usage.ru_stime


def measure(layout, count):
    prior = cpu()
    with launch(layout) as daemon:
        jobs = batch(count, 160)
        began = time.monotonic()
        check(submit(jobs)['new'] == count, 'batch failed')
        samples = []
        peak = 0
        max_queue = 0
        while True:
            state = request()
            pids = [w['pid'] for w in state['workers']]
            samples.append(sum(physical(pid) for pid in [daemon.pid]+pids))
            peak = max(peak, state['active'])
            max_queue = max(max_queue, state['queued'])
            if state['done'] == count:
                break
            check(time.monotonic()-began < 25, state)
            time.sleep(.03)
        elapsed = time.monotonic()-began
        check(peak == 8 and len(pids) == (2 if layout == 'shared' else 8), state)
        check(state['sent'] == count and seen() == list(range(count)), 'receipt mismatch')
        check(state['unknown'] == 0 and not state['queued'], state)
        with closing(sqlite3.connect('file:runs.sqlite?mode=ro', uri=True)) as db:
            check(db.execute('PRAGMA integrity_check').fetchone()[0] == 'ok', 'database integrity')
            check(db.execute('SELECT count(*) FROM runs WHERE slot%2!=scope OR sent!=1').fetchone()[0] == 0,
                  'wrong scope or duplicate')
    used = cpu() - prior
    until(lambda: gone(pids))
    return dict(layout=layout, sessions=count, workers=len(pids), peakActive=peak, peakQueued=max_queue,
                elapsedMs=round(elapsed*1000, 1), cpuMs=round(used*1000, 1),
                sampledPeakMiB=round(max(samples)/2**20, 2), samples=len(samples))


def main():
    check(sys.platform == 'darwin' and os.environ.get('WORK_QUIET') == '1', 'macOS quiet experiment only')
    result = {'checks': {}, 'runs': []}
    for key, fn in [('sharedCrash', lambda: failures('shared')),
                    ('dedicatedCrash', lambda: failures('dedicated')),
                    ('trim', trim), ('restart', recovery), ('embedded', windows), ('daemon', reconnect)]:
        with profile():
            result['checks'][key] = fn()
            print(key, result['checks'][key], flush=True)
    for n in (10, 30, 100):
        for rnd in range(4):
            for layout in (['shared','dedicated'] if rnd % 2 == 0 else ['dedicated','shared']):
                with profile():
                    result['runs'].append(dict(round=rnd+1, **measure(layout, n)))
        for layout in ('shared','dedicated'):
            group = [r for r in result['runs'] if r['layout'] == layout and r['sessions'] == n]
            print(n, layout, {k: round(statistics.median(r[k] for r in group), 2)
                             for k in ('elapsedMs','cpuMs','sampledPeakMiB')}, flush=True)
    output = Path('.local/a3-results.json')
    lines = [json.dumps(r) for r in result['runs']]
    output.write_text('{"checks": ' + json.dumps(result['checks'], indent=2)
                      + ', "runs": [\n  ' + ',\n  '.join(lines) + '\n]}\n')
    print('PASS', output.resolve())


if __name__ == '__main__':
    main()
