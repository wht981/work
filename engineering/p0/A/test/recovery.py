"""Offline compatibility and failure checks for copies of synthetic databases."""
import os
import select
import shutil
import sqlite3
import subprocess
import tempfile
import uuid
from contextlib import closing
from pathlib import Path

from compare import APPS, LOCAL, require, verify


def run(app, name, mode, expected=b'WORK done'):
    env = dict(os.environ, WORK_QUIET='1', WORK_A_PROFILE=name, WORK_A_MODE=mode)
    result = subprocess.run([APPS[app]], env=env, stdout=subprocess.PIPE, timeout=15)
    require(result.stdout.strip().endswith(expected), f'{app}: {mode} failed')
    if expected == b'WORK done':
        require(result.returncode == 0, 'unclean exit')


def compare_copies():
    name = 'check-' + uuid.uuid4().hex
    paths = {'Electron': LOCAL / name, 'Tauri': LOCAL / 'tauri' / name}
    try:
        with tempfile.TemporaryDirectory(dir=LOCAL) as scratch:
            for app, profile in paths.items():
                run(app, name, 'save')
                file = profile / 'draft.sqlite'
                verify(file)
                shutil.copyfile(file, Path(scratch) / app)
            for app, profile in paths.items():
                file = profile / 'draft.sqlite'
                other = 'Tauri' if app == 'Electron' else 'Electron'
                for case in ('unsupported', 'corrupt'):
                    if case == 'unsupported':
                        with closing(sqlite3.connect(file)) as db:
                            db.execute('PRAGMA user_version=2')
                    else:
                        file.write_bytes(b'not a database')
                    before = file.read_bytes()
                    run(app, name, 'reopen', b'WORK failed')
                    require(file.read_bytes() == before, 'unexpected database overwrite')
                    shutil.copyfile(Path(scratch) / other, file)
                    run(app, name, 'reopen')
                    verify(file)
                print(f'{app} rejected both bad files and reopened both copies from {other}')
    finally:
        for profile in paths.values():
            if profile.exists():
                shutil.rmtree(profile)


def check_single_instance():
    for app in APPS:
        name = 'check-' + uuid.uuid4().hex
        profile = (LOCAL / 'tauri' if app == 'Tauri' else LOCAL) / name
        try:
            run(app, name, 'save')
            env = dict(os.environ, WORK_QUIET='1', WORK_A_PROFILE=name, WORK_A_MODE='bench')
            with subprocess.Popen([APPS[app]], env=env, stdout=subprocess.PIPE) as owner:
                try:
                    require(select.select([owner.stdout], [], [], 15)[0], 'owner timeout')
                    require(owner.stdout.readline().strip() == b'WORK ready', 'owner not ready')
                    again = subprocess.run([APPS[app]], env=env, stdout=subprocess.PIPE, timeout=4)
                    require(again.returncode == 0 and not again.stdout, 'duplicate owner')
                    require(owner.poll() is None, 'lost original owner')
                    require(owner.communicate(timeout=12)[0].strip() == b'WORK done', 'owner failure')
                finally:
                    if owner.poll() is None:
                        owner.kill()
            verify(profile / 'draft.sqlite')
            print(f'{app} retained the first writer and rejected the second launch')
        finally:
            if profile.exists():
                shutil.rmtree(profile)


if __name__ == '__main__':
    compare_copies()
    check_single_instance()
