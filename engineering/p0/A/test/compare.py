"""macOS only. Run from engineering/p0/A after building both local app bundles."""
import argparse
import ctypes as c
import json
import os
import platform
import select
import shutil
import sqlite3
import statistics
import subprocess
import time
import uuid
from contextlib import closing
from pathlib import Path

LOCAL = Path('.local').resolve()
APPS = {
    'Electron': Path('out/Work A.app/Contents/MacOS/Electron').resolve(),
    'Tauri': Path('out/Work A Rust.app/Contents/MacOS/work-a-tauri').resolve(),
}
DRAFT = "如果两个会话都在等……\n先看 C 的回车验证 '？"
LIB = c.CDLL(None)


def require(ok, reason):
    if not ok:
        raise RuntimeError(reason)


def footprint(pid, app):
    # macOS sys/resource.h rusage_info_v2 begins with a UUID, then 18 uint64s.
    # ri_phys_footprint follows ri_resident_size. Inspect only this launch's group.
    rows = []
    for token in subprocess.check_output(['ps', '-axo', 'pid=']).split():
        child = int(token)
        if LIB.responsibility_get_pid_responsible_for_pid(child) != pid:
            continue
        info = (c.c_uint64 * 20)()
        name = c.create_string_buffer(256)
        require(LIB.proc_name(child, name, len(name)) > 0, 'unreadable process name')
        require(LIB.proc_pid_rusage(child, 2, c.byref(info)) == 0, 'unreadable footprint')
        rows.append([name.value.decode(), info[9]])
    names = ' '.join(row[0] for row in rows)
    expected = ['WebContent', 'GPU', 'Networking'] if app == 'Tauri' else ['Renderer', 'Electron']
    require(len(rows) >= 4 and all(s in names for s in expected), f'incomplete group {names}')
    return rows


def launch(app, name, mode):
    env = dict(os.environ, WORK_QUIET='1', WORK_A_PROFILE=name, WORK_A_MODE=mode)
    cmd = [LOCAL / 'launch', APPS[app]]
    launched_at = time.perf_counter()
    with subprocess.Popen(cmd, env=env, stdout=subprocess.PIPE, bufsize=0,
                          start_new_session=True) as proc:
        def line():
            require(select.select([proc.stdout], [], [], 20)[0], f'{app} {mode} timeout')
            return proc.stdout.readline().strip()
        try:
            pid = int(line())
            result = {'pid': pid}
            if mode in ('save', 'bench'):
                require(line() == b'WORK ready', f'{app} {mode} not ready')
                ready = time.perf_counter()
                result['ms'] = round((ready - launched_at) * 1000, 2)
            if mode == 'bench':
                samples = []
                for delay in (2, 3, 4):
                    time.sleep(max(0, ready + delay - time.perf_counter()))
                    samples.append(footprint(pid, app))
                result['samples'] = samples
                result['MiB'] = round(statistics.median(
                    sum(size for _, size in sample) for sample in samples) / 2**20, 2)
            require(line() == b'WORK done', f'{app} {mode} failed')
            require(proc.wait(timeout=10) == 0, f'{app} {mode} exit failed')
            return result
        finally:
            if proc.poll() is None:
                # The launcher and its child have their own session.
                try:
                    os.killpg(proc.pid, 9)
                except ProcessLookupError:
                    pass


def verify(path):
    with closing(sqlite3.connect(path.as_uri() + '?mode=ro', uri=True)) as db:
        rows = db.execute('SELECT title, version, draft, revision FROM delivery').fetchall()
        require(rows == [('输入框的回车行为', 'C', DRAFT, 1)], 'unexpected persisted row')
        require(db.execute('PRAGMA integrity_check').fetchone() == ('ok',), 'bad SQLite file')


def run_pair(app, index):
    name = 'check-' + uuid.uuid4().hex
    profile = (LOCAL / 'tauri' if app == 'Tauri' else LOCAL) / name
    path = profile / 'draft.sqlite'
    try:
        fresh = launch(app, name, 'save')
        verify(path)
        if index == 0:
            launch(app, name, 'reopen')
            verify(path)
            with closing(sqlite3.connect(path)) as db:
                db.execute('BEGIN IMMEDIATE')
                launch(app, name, 'locked')
                db.rollback()
            verify(path)
        reopen = launch(app, name, 'bench')
        require(fresh['pid'] != reopen['pid'], 'same process')
        verify(path)
        return {'app': app, 'round': index, 'fresh': fresh, 'reopen': reopen}
    finally:
        if profile.exists():
            shutil.rmtree(profile)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--rounds', type=int, default=8)
    args = parser.parse_args()
    require(args.rounds > 0 and platform.system() == 'Darwin', 'requires macOS and positive rounds')
    LOCAL.mkdir(exist_ok=True)
    subprocess.run(['clang', '-Wall', '-Werror', 'test/launch.c', '-o', LOCAL / 'launch'], check=True)
    sizes = {app: sum(p.stat().st_size for p in binary.parents[2].rglob('*')
                      if not p.is_symlink() and p.is_file()) for app, binary in APPS.items()}
    data = {'macOS': platform.mac_ver()[0], 'arch': platform.machine(), 'bytes': sizes, 'runs': []}
    for index in range(args.rounds + 1):
        for app in list(APPS)[::1 if index % 2 == 0 else -1]:
            row = run_pair(app, index)
            data['runs'].append(row)
            print(index, app, row['fresh']['ms'], row['reopen']['ms'], row['reopen']['MiB'], flush=True)
    for app in APPS:
        rows = [r for r in data['runs'] if r['app'] == app and r['round']]
        print(app, 'bundle MiB', round(sizes[app] / 2**20, 2))
        for stage, key in [('fresh', 'ms'), ('reopen', 'ms'), ('reopen', 'MiB')]:
            values = [r[stage][key] for r in rows]
            print(stage, key, 'median/min/max', statistics.median(values), min(values), max(values))
    (LOCAL / 'measurements.json').write_text(json.dumps(data, indent=2) + '\n')


if __name__ == '__main__':
    main()
