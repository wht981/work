"""Compact Cargo diagnostics for trusted application checks. Never run from Git hooks."""
import argparse
from collections import Counter
import json
import subprocess
import sys

# df0428b. These tests deliberately panic on the first difference. Match both
# exact loop bodies and the path, once each, independently of line numbers.
KNOWN = {
    '''for missing in must_list.difference(&listed) {
panic!("event {missing} deviates from the envelope but is not listed");
}''',
    '''for extra in listed.difference(&canonical_deviants) {
panic!("event {extra} is listed but matches the canonical envelope");
}''',
}


def report(lines, details):
    remaining = KNOWN.copy()
    seen, warnings = set(), Counter()
    ok = True
    finished = False
    for raw in lines:
        record = json.loads(raw)
        if finished:
            print("Clippy 终态后仍有输出", file=sys.stderr)
            ok = False
        if record["reason"] == "build-finished":
            finished = True
            if record.get("success") is not True:
                print("Clippy 未报告构建成功", file=sys.stderr)
                ok = False
            continue
        if record["reason"] != "compiler-message":
            continue
        msg = record["message"]
        code = (msg.get("code") or {}).get("code", msg["level"])
        span = next((s for s in msg["spans"] if s["is_primary"]), {})
        path = span.get("file_name", "cargo")
        location = f"{path}:{span.get('line_start', 0)}:{span.get('column_start', 0)}"
        key = (location, code, msg["level"], msg["message"])
        if key in seen:
            continue
        seen.add(key)
        blocked = msg["level"] in ("error", "failure-note") or code == "unknown_lints"
        legacy = False
        if code == "clippy::never_loop":
            source = "\n".join(s["text"].strip() for s in span.get("text", []))
            if path == "contracts/src/api/tests.rs" and source in remaining:
                remaining.remove(source)
                legacy = True
            else:
                blocked = True
        if blocked:
            ok = False
            print(f"{location} [{code}] {msg.get('rendered') or msg['message']}", file=sys.stderr)
        elif msg["level"] == "warning":
            warnings[code] += 1
            if details or legacy:
                print(f"{location} [{code}] {msg['message']}")
    if not finished:
        print("Clippy 缺少 build-finished，检查未完成", file=sys.stderr)
        return False
    if not ok:
        return False
    print(f"Rust 提示 {sum(warnings.values())} 处。", " ".join(
        f"{k.removeprefix('clippy::')}={v}" for k, v in warnings.most_common()))
    if warnings and not details:
        print("定位文件和行号请运行 npm run lint:rust -- --report")
    return ok


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--report", action="store_true")
    args = parser.parse_args()
    # A clean macOS checkout needs frontendDist before generate_context!().
    if sys.platform == "darwin":
        subprocess.run(["npm", "run", "web"], check=True)
    cmd = ["sh", "app/cargo.sh", "clippy", "--quiet", "--workspace", "--locked",
           "--all-targets", "--message-format=json", "--", "-W", "clippy::never_loop",
           "-W", "clippy::cognitive_complexity", "-W", "clippy::excessive_nesting"]
    with subprocess.Popen(cmd, stdout=subprocess.PIPE, text=True) as proc:
        ok = report(proc.stdout, args.report)
    return proc.returncode or int(not ok)


if __name__ == "__main__":
    sys.exit(main())
