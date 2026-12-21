"""Opt-in macOS smoke test. Only the pinned CLI, in a new deny-default sandbox."""
import hashlib
import json
from pathlib import Path
import signal
import subprocess
import sys
import tempfile

from probe import TARGET, Stop, handshake, request, require, validate

BINARY = Path('/opt/homebrew/lib/node_modules/@openai/codex/node_modules/'
              '@openai/codex-darwin-arm64/vendor/aarch64-apple-darwin/bin/codex')
SHA256 = '0c74a23811249746933bfb63fa345d14486cd88f199701b600ea503466e27532'


def digest():
    result = hashlib.sha256()
    with BINARY.open('rb') as binary:
        for chunk in iter(lambda: binary.read(1024 * 1024), b''):
            result.update(chunk)
    return result.hexdigest()


def sandbox(root):
    # No user files, network, Mach services (including Keychain), or forks.
    profile = f'''(version 1)
(deny default)
(allow process-exec (literal "{BINARY}"))
(allow file-read* file-map-executable (literal "{BINARY}")
    (subpath "/usr/lib") (subpath "/System/Library"))
(allow file-read* (literal "/") (literal "/dev/random") (literal "/dev/urandom"))
(allow file-read-metadata (literal "/private") (literal "/private/tmp")
    (literal "/private/etc") (subpath "/private/etc/codex")
    (subpath "/etc"))
(allow file-read* file-write* (subpath "{root}") (literal "/dev/null"))
(allow sysctl-read)'''
    return ['/usr/bin/sandbox-exec', '-p', profile, str(BINARY)]


def check_boundary(root):
    # Same policy, substitute cat only for this positive/negative file check.
    cmd = sandbox(root)
    cmd[2] = cmd[2].replace(str(BINARY), '/bin/cat')
    cmd[-1] = '/bin/cat'
    with tempfile.TemporaryDirectory(prefix='p0-c-control-', dir='/private/tmp') as control:
        for folder in (root, Path(control)):
            sample = folder / 'synthetic.txt'
            sample.write_bytes(b'synthetic')
            result = subprocess.run(cmd + [str(sample)], cwd=root, env={'LC_ALL': 'C'},
                                    stdin=subprocess.DEVNULL, capture_output=True, timeout=5)
            if folder == root:
                require(result.returncode == 0 and result.stdout == b'synthetic')
            else:
                require(result.returncode != 0 and not result.stdout
                        and b'Operation not permitted' in result.stderr)
            sample.unlink()
    print('sandbox | synthetic file inside readable, outside denied')


def run(root):
    check_boundary(root)
    home, work, tmp = (root / name for name in ('empty', 'work', 'tmp'))
    for path in (home, work, tmp):
        path.mkdir()
    env = dict(HOME=str(root), CODEX_HOME=str(home), TMPDIR=str(tmp), PATH='/usr/bin:/bin')
    cmd = sandbox(root)
    version_home = root / 'version'
    version_home.mkdir()
    version = subprocess.run(cmd + ['--version'], cwd=version_home, timeout=8,
                             env=dict(env, CODEX_HOME=str(version_home)),
                             stdin=subprocess.DEVNULL, capture_output=True)
    require(version.returncode == 0 and version.stdout.strip() == b'codex-cli 0.178.0')
    print('codex-cli 0.178.0 | SHA-256 OK | sandbox-exec | stdio')
    require(not any(home.iterdir()))
    args = ['app-server', '--listen', 'stdio://', '-c', 'cli_auth_credentials_store="file"',
            '-c', 'analytics.enabled=false']
    child = subprocess.Popen(cmd + args, cwd=work, env=env, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    notices = set()

    def receive():
        line = child.stdout.readline(1024 * 1024)
        if not line:
            return None
        require(line.endswith(b'\n'))
        frame = json.loads(line)
        require(isinstance(frame, dict))
        if 'method' in frame:
            require('id' not in frame)
            require(frame['method'] in ('configWarning', 'remoteControl/status/changed'))
            notices.add(frame['method'])
        return frame

    def exchange(msg):
        validate(msg)
        child.stdin.write(json.dumps(msg).encode() + b'\n')
        child.stdin.flush()
        print('>', msg['method'], end='', flush=True)
        if 'id' not in msg:
            print()
            return
        while True:
            frame = receive()
            require(frame is not None)
            if 'method' not in frame:
                code = frame.get('error', {}).get('code')
                print('', code if type(code) is int else 'response')
                return frame

    try:
        signal.alarm(20)
        handshake(exchange, home)
        for n, name in [(2, 'thread/loaded/list'), (3, 'thread/list'),
                        (4, 'thread/read'), (5, 'thread/turns/list'),
                        (6, 'thread/items/list'), (7, 'thread/loaded/list')]:
            if n in (4, 5, 6):
                # Independent negative probes. This is never a fallback chain.
                error = (-32600, f'thread not loaded: {TARGET}')
                if n == 6:
                    error = (-32601, 'thread/items/list is not supported yet')
                request(exchange, n, name, expected_error=error)
            else:
                page = request(exchange, n, name)
                require(page['data'] == [] and page.get('nextCursor') is None)
        child.stdin.close()
        while True:
            frame = receive()
            if frame is None:
                break
            require('method' in frame)
        require(child.wait(timeout=5) == 0)
    finally:
        signal.alarm(0)
        if child.poll() is None:
            child.kill()
            child.wait()
        child.stdout.close()
        if not child.stdin.closed:
            child.stdin.close()
    require(not any(home.rglob('rollout-*.jsonl')) and not any(work.iterdir()))
    print('notifications:', sorted(notices), '| temporary SQLite:', bool(list(home.glob('*.sqlite'))))
    print('History unavailable | 手选报告')
    print('PASS | empty list, loaded 0 → 0, no launch events or rollout files')


def timeout(*_):
    raise Stop()


if __name__ == '__main__':
    try:
        require(sys.platform == 'darwin' and len(sys.argv) == 1)
        require(BINARY.resolve(strict=True) == BINARY and digest() == SHA256)
        signal.signal(signal.SIGALRM, timeout)
        with tempfile.TemporaryDirectory(prefix='p0-c-', dir='/private/tmp') as folder:
            run(Path(folder))
    except (Stop, OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError):
        sys.exit('STOP | 隔离、版本或协议不符合预期，结果未知。改用手选报告。')
