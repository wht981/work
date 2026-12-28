"""Work development dashboard. Run from a trusted repository root."""
import argparse
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from dashboard.display import render
from dashboard.snapshot import cache, collect, encode, FAILURES


def positive(value):
    number = int(value)
    if number < 1:
        raise argparse.ArgumentTypeError("必须大于零")
    return number


def main():
    if sys.argv[1:2] == ["--features"]:
        from flow.features import command
        return command(["board", *sys.argv[2:]])
    parser = argparse.ArgumentParser(description="Work 全仓开发总览。默认离线，只读，无后台进程。")
    parser.epilog = "按产品功能查看证据，使用 dashboard --features --help"
    parser.add_argument("--online", action="store_true", help="只读查询 wht981/work")
    parser.add_argument("--state", type=Path, help="仓外私有快照目录")
    parser.add_argument("--report", type=Path, help="#122 JSON 文件")
    parser.add_argument("--trust-report", help="已独立核对来源的报告 SHA-256")
    parser.add_argument("--hours", type=positive, default=24, help="报告有效小时数")
    parser.add_argument("--idle-days", type=positive, default=3)
    parser.add_argument("--queue-days", type=positive, default=2)
    parser.add_argument("--behind", type=positive, default=5)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--all", action="store_true", help="展开历史、工单和证据入口")
    mode.add_argument("--json", action="store_true")
    mode.add_argument("--delta", action="store_true", help="自上次 --delta 的 JSON 变化")
    opts = parser.parse_args()
    if opts.delta and not opts.state:
        parser.error("--delta 需 --state")
    if opts.trust_report and not opts.report:
        parser.error("--trust-report 需 --report")
    try:
        with cache(opts.state) as state:
            result = collect(state, opts)
    except FAILURES:
        sys.exit("快照目录不可用、正被占用或内容损坏。保留原件，检查权限或改用新目录。")
    if opts.json or opts.delta:
        print(encode(result).decode())
    else:
        render(result, opts)
    if result["sources"]["git"]["state"] != "current":
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
