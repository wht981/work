"""Measure the offline C3 binary separately from Cargo and rustc (macOS/Linux)."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[3]


def binary(env):
    command = ["sh", "app/cargo.sh", "test", "--locked", "--offline", "-p", "records",
               "--test", "wave_c3", "--no-run", "--message-format=json-render-diagnostics"]
    output = subprocess.check_output(command, cwd=ROOT, env=env, text=True)
    records = (json.loads(line) for line in output.splitlines())
    (path,) = (r["executable"] for r in records if r.get("executable")
               and r["target"]["name"] == "wave_c3" and r["profile"]["test"])
    return path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--long", action="store_true", help="add 1025 rows per type")
    args = parser.parse_args()
    if args.long and "CI" in os.environ:
        parser.error("long run is manual only")
    if sys.platform not in ("darwin", "linux"):
        parser.error("use Cargo directly on this platform")
    sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    dirty = bool(subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT))
    print(f"C3 head={sha} dirty={dirty} long={args.long}", flush=True)
    with tempfile.TemporaryDirectory(prefix="work-c3-") as tmp:
        env = dict(os.environ, TMPDIR=tmp, TEMP=tmp, TMP=tmp, WORK_QUIET="1",
                   CARGO_BUILD_JOBS="2", WORK_C3_LONG="1" if args.long else "0")
        path = binary(env)
        pid = os.posix_spawn(path, [path, "--nocapture", "--test-threads=1"], env)
        _, status, usage = os.wait4(pid, 0)
        if status:
            raise SystemExit(f"C3 test failed ({os.waitstatus_to_exitcode(status)})")
        scale = 1 if sys.platform == "darwin" else 1024
        print(f"C3 test_process_peak_rss_bytes={usage.ru_maxrss * scale}")


if __name__ == "__main__":
    main()
