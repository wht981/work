"""Manual macOS binary evidence only. No account, history, or model operations."""
import argparse
from contextlib import suppress
import json
import os
from pathlib import Path
import re
import selectors
import shutil
import signal
import subprocess
import sys
import tempfile
import time

SANDBOX = "/usr/bin/sandbox-exec"
# Deny by default, including network, launching helpers, and access to user homes.
PROFILE = r"""
(version 1)
(deny default)
(allow process-exec (literal (param "EXE")))
(allow sysctl-read)
(allow process-info* (target self))
(allow signal (target self))
(allow file-map-executable (literal (param "EXE")))
(allow file-read* (subpath "/private/var/db/timezone"))
(allow file-read-metadata)
(allow file-read* (literal "/") (subpath "/System") (subpath "/usr/lib") (subpath "/usr/share")
       (subpath "/private/etc") (literal "/dev/null") (literal "/dev/random")
       (literal "/dev/urandom") (literal (param "EXE")))
(allow file-write* (literal "/dev/null"))
(allow file-read* file-write* (subpath (param "ROOT")))
"""
CLIENTS = {"codex": "app-server", "opencode": "acp", "kimi": "acp"}


def binary(name):
    raw = shutil.which(name)
    if not raw:
        return None
    path = Path(raw).resolve(strict=True)
    if name == "codex" and path.name == "codex.js":
        path = (path.parents[1] / "node_modules/@openai/codex-darwin-arm64/vendor"
                / "aarch64-apple-darwin/bin/codex").resolve(strict=True)
    if (path.name != name or not path.is_relative_to("/opt/homebrew")
            or ".app/" in str(path) or not os.access(path, os.X_OK)):
        raise ValueError("unverified CLI")
    with path.open("rb") as stream:
        if stream.read(4) != bytes.fromhex("cffaedfe"):
            raise ValueError("not a native CLI")
    return path


def initialize(name):
    params = {"clientInfo": {"name": "work-a8", "version": "0.1.0"}}
    obj = {"id": 1, "method": "initialize", "params": params}
    if name != "codex":
        obj["jsonrpc"] = "2.0"
        params.update(protocolVersion=1, clientCapabilities={})
    return json.dumps(obj).encode() + b"\n"


def first_line(exe, root, arg, payload):
    args = [SANDBOX, "-D", f"EXE={exe}", "-D", f"ROOT={root}", "-p", PROFILE, str(exe), arg]
    env = dict(HOME=str(root), TMPDIR=str(root), CODEX_HOME=str(root), PATH="/usr/bin:/bin",
               CI="1", BROWSER="none", XDG_CONFIG_HOME=str(root), XDG_DATA_HOME=str(root),
               XDG_STATE_HOME=str(root), XDG_CACHE_HOME=str(root))
    with subprocess.Popen(args, env=env, cwd=root, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                          start_new_session=True) as proc, selectors.DefaultSelector() as poll:
        try:
            if payload:
                proc.stdin.write(payload)
                proc.stdin.flush()
            poll.register(proc.stdout, selectors.EVENT_READ)
            data = bytearray()
            until = time.monotonic() + 10
            while len(data) < 65536:
                remaining = until - time.monotonic()
                if remaining <= 0 or not poll.select(remaining):
                    raise TimeoutError
                chunk = os.read(proc.stdout.fileno(), 4096)
                if not chunk:
                    if data and not payload:
                        return bytes(data)
                    return None
                data.extend(chunk)
                if b"\n" in data:
                    return bytes(data.split(b"\n", 1)[0])
            raise ValueError("frame limit")
        finally:
            if proc.poll() is None:
                with suppress(ProcessLookupError):
                    os.killpg(proc.pid, signal.SIGKILL)
            proc.wait(timeout=3)


def verified(name, line, version):
    obj = json.loads(line)
    if (not isinstance(obj, dict) or type(obj.get("id")) is not int
            or obj["id"] != 1 or "error" in obj or "method" in obj):
        return False
    result = obj.get("result")
    if not isinstance(result, dict):
        return False
    if name == "codex":
        agent = result.get("userAgent")
        return isinstance(agent, str) and agent.split(" ", 1)[0].endswith("/" + version)
    info = result.get("agentInfo")
    expected = "opencode" if name == "opencode" else "kimi code cli"
    return (obj.get("jsonrpc") == "2.0" and type(result.get("protocolVersion")) is int
            and result["protocolVersion"] == 1 and isinstance(info, dict)
            and str(info.get("name")).lower() == expected and info.get("version") == version)


def probe(name):
    row = dict(binary="untested", login="untested", model="untested",
               work_e2e="untested", user_trial="untested", model_calls=0)
    try:
        exe = binary(name)
        if not exe:
            row["reason"] = "no_cli_on_path"
        elif sys.platform != "darwin" or not Path(SANDBOX).is_file():
            row["reason"] = "no_sandbox"
        else:
            with tempfile.TemporaryDirectory(dir="/private/tmp") as tmp:
                line = first_line(exe, tmp, "--version", None)
                match = re.fullmatch(rb"(?:codex-cli |kimi, version )?(\d+\.\d+\.\d+)", line or b"")
                if not match:
                    row["reason"] = "version_unverified"
                    return row
                row["version"] = match[1].decode()
                frame = first_line(exe, tmp, CLIENTS[name], initialize(name))
                if not frame:
                    row["binary"] = "eof_before_initialize_reply"
                elif verified(name, frame, row["version"]):
                    row["binary"] = "initialize_reply"
                else:
                    row["binary"] = "unverified_reply"
    except json.JSONDecodeError:
        row["reason"] = "invalid_initialize_reply"
    except BrokenPipeError:
        row["reason"] = "closed_before_initialize"
    except TimeoutError:
        row["reason"] = "timeout"
    except OSError:
        row["reason"] = "sandbox_io_error"
    except (ValueError, subprocess.SubprocessError, RecursionError):
        row["reason"] = "isolation_or_protocol_failure"
    return row


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--manual", required=True, action="store_true")
    cli.add_argument("--client", choices=CLIENTS)
    args = cli.parse_args()
    if os.environ.get("CI") or os.environ.get("WORK_QUIET"):
        sys.exit("manual binary check only")
    print(json.dumps({name: probe(name) for name in CLIENTS if args.client in (None, name)}, indent=2))
