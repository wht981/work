"""Verify a trusted local test page in a new ego(lite) Space. No profile import."""
import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile
from threading import Thread
from urllib.parse import urlsplit


@contextmanager
def fixture():
    marker = "work-" + secrets.token_hex(12)

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path != "/" + marker:
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.send_header("Cache-Control", "no-store")
            self.send_header("Content-Security-Policy", "default-src 'none'")
            self.end_headers()
            self.wfile.write(f"<title>Work QA</title><h1>{marker}</h1>".encode())

        def log_message(self, *args):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}/{marker}", marker
        finally:
            server.shutdown()
            thread.join()


def validate(url, expected):
    parsed = urlsplit(url)
    if (parsed.scheme != "http" or not parsed.port or
            parsed.netloc != f"127.0.0.1:{parsed.port}" or parsed.query or parsed.fragment
            or "\\" in url or not expected.strip()):
        raise ValueError("只允许可信的 http://127.0.0.1:端口/路径 和非空预期文本，禁止凭证和查询串")


def round_trip(cli, code, marker):
    result = subprocess.run([cli, "nodejs"], input=code, text=True, capture_output=True, timeout=45)
    # Do not echo unexpected tab contents or user information.
    if result.returncode or marker not in (result.stdout.splitlines() + result.stderr.splitlines()):
        raise SystemExit("ego(lite) 未确认操作，请核对本轮 Space 和控制权，不自动重试或接管")


def verify(cli, url, expected, shot):
    validate(url, expected)
    name = "work-" + secrets.token_hex(12)
    print("ego(lite) Space", name, flush=True)
    data = json.dumps(dict(name=name, url=url, expected=expected, shot=shot))
    # CLI runs in an independent JS runtime. Serialize data, never interpolate source.
    round_trip(cli, 'const cfg = ' + data + '\n' + """
const task = await createTaskSpace(cfg.name)
const page = task.page('p1')
await page.goto(cfg.url)
const ok = await page.evaluate(({url, expected}) =>
  location.href === url && document.body.innerText.includes(expected),
  {url: cfg.url, expected: cfg.expected})
if (!ok) throw Error('unexpected page')
if (cfg.shot) await page.screenshot({path: cfg.shot})
console.log('verified ' + cfg.name)
""", "verified " + name)
    finish(cli, name)
    if shot and (not Path(shot).is_file() or not Path(shot).stat().st_size):
        raise SystemExit("未生成截图")
    print("页面已验证，任务已结束", shot or "")


def finish(cli, name):
    round_trip(cli, 'const name = ' + json.dumps(name) + '\n' + """
const task = await useTaskSpace(name)
await task.finish({keep: []})
console.log('finished ' + name)
""", "finished " + name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--url")
    parser.add_argument("--expect")
    parser.add_argument("--screenshot", action="store_true")
    args = parser.parse_args()
    if os.getenv("CI") or os.getenv("WORK_QUIET"):
        parser.error("CI 和自动测试禁止连接个人浏览器，使用无头测试")
    if (args.url is None) != (args.expect is None):
        parser.error("--url 和 --expect 必须一起提供")
    cli = shutil.which("ego-browser")
    if not cli:
        parser.error("未找到 ego-browser，请使用无头测试，不会打开系统浏览器")
    if args.url is not None:
        try:
            validate(args.url, args.expect)
        except ValueError as error:
            parser.error(str(error))
    shot = str(Path(tempfile.mkdtemp(prefix="work-ego-")) / "page.png") if args.screenshot else None
    if args.url is None:
        with fixture() as (url, marker):
            verify(cli, url, marker, shot)
    else:
        verify(cli, args.url, args.expect, shot)


if __name__ == "__main__":
    main()
