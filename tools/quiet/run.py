"""Run a package's automated checks without implicitly opening a preview."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "git_guard"))
from quiet import check_text, isolated


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["test", "e2e", "visual", "preview", "probe"])
    parser.add_argument("--manual", action="store_true", help="only after explicit preview request")
    parser.add_argument("--dir", type=Path, default=Path.cwd())
    args = parser.parse_args()
    script = {"e2e": "test:e2e", "visual": "test:visual"}.get(args.mode, args.mode)
    if args.mode == "preview":
        if not args.manual or os.getenv("CI") or os.getenv("WORK_QUIET"):
            parser.error("预览仅限本人明确要求、本地 --manual 且不在自动测试中")
    elif args.manual:
        parser.error("--manual 只适用于 preview")
    if args.mode == "probe":
        binary = args.dir.resolve() / "node_modules/.bin/electron"
        if not binary.is_file():
            parser.error("请用 --dir 指定已安装 Electron 的可信模块")
        with isolated() as env:
            return subprocess.call([str(binary), str(Path(__file__).with_name("probe.cjs").resolve())], env=env)
    path = args.dir.resolve() / "package.json"
    if not path.is_file():
        parser.error(f"未找到 {path}，请用 --dir 指定模块")
    raw = path.read_text()
    check_text(str(path), raw)
    if not json.loads(raw).get("scripts", {}).get(script):
        parser.error(f"缺少 {script}，不会回退到 start 或其他模式")
    cmd = ["npm", "run", script]
    if args.manual:
        return subprocess.call(cmd, cwd=path.parent, env=dict(os.environ, WORK_PREVIEW="1"))
    with isolated() as env:
        if args.mode == "visual":
            env["WORK_ARTIFACTS"] = tempfile.mkdtemp(prefix="work-visual-")
            print("截图目录", env["WORK_ARTIFACTS"], flush=True)
        return subprocess.call(cmd, cwd=path.parent, env=env)


if __name__ == "__main__":
    sys.exit(main())
