"""Use python3 -IB tools/git_guard/rehearsal from a trusted Work tree."""
import argparse
from pathlib import Path
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description="Work 多分支集成预演")
    actions = parser.add_subparsers(required=True, dest="action")
    run = actions.add_parser("run", help="按当前提交更新组合")
    run.add_argument("--local", nargs="+", default=[])
    run.add_argument("--pr", nargs="+", type=int, default=[])
    run.add_argument("--after", action="append", default=[], metavar="CHILD=PARENT")
    run.add_argument("--force", action="store_true")
    run.add_argument("--trusted-tree", help="明确已审查整个组合树后允许执行离线测试")
    check = actions.add_parser("check", help="更新过期状态")
    replay = actions.add_parser("replay", help="按原提交重放 Git 和静态检查")
    preview = actions.add_parser("preview", help="通过后重建主线与组合副本，不启动窗口")
    for cmd in (run, check, replay, preview):
        cmd.add_argument("state", type=Path, help="工作树外的专属目录")
        cmd.add_argument("--output", type=Path, help="另存只读快照，须为工作树外的新文件")
    preview.add_argument("destination", type=Path)
    args = parser.parse_args()
    root = subprocess.check_output(["git", "work", "root"], text=True).strip()
    sys.path[:0] = [str(Path(root) / "tools/git_guard"), str(Path(__file__).resolve().parent.parent)]
    from rehearsal import engine
    if args.action == "run":
        report = engine.run(args.state, args.local, args.pr, args.after, args.trusted_tree, args.force)
    elif args.action == "check":
        report = engine.check(args.state)
    else:
        report = engine.rebuild(args.state, getattr(args, "destination", None))
    name = "replay.json" if args.action == "replay" else "report.json"
    if args.output:
        engine.store.outside(args.output)
        with args.output.open("xb") as output:
            output.write(engine.store.serial(report))
    print(report["status"], args.state / name, report.get("treeSha", ""))
    return {"passed": 0, "failed": 1, "incomplete": 2, "stale": 3}[report["status"]]


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, KeyError, OSError, subprocess.SubprocessError, KeyboardInterrupt) as exc:
        print("预演未完成", type(exc).__name__, "请核对目录、输入、工具与版本，保留原证据", file=sys.stderr)
        sys.exit(2)
