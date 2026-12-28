"""Read-only by default. Protection can add backups but cannot remove any checkout."""
import argparse
import json
import subprocess

from dashboard.common import branch_name
from . import preview


def command(args):
    parser = argparse.ArgumentParser(prog="git work lifecycle archive",
                                     description="只读盘点，或在新建临时库演练恢复")
    parser.add_argument("--branch", action="append", type=branch_name, help="仅核对此任务分支，可重复")
    parser.add_argument("--online", action="store_true", help="只读核对 GitHub PR 和当前分支")
    parser.add_argument("--drill", action="store_true", help="仅在自建临时 Git 库演练")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--protect", action="store_true", help="核实丢失分支并保存提交，不清理现场")
    mode.add_argument("--background", action="store_true", help=argparse.SUPPRESS)
    options = parser.parse_args(args)
    try:
        if options.protect or options.background:
            if options.branch or options.online or options.drill:
                parser.error("保护模式单独使用，核对当前克隆")
            from .watch import scan
            result = scan(options.background)
            if result is None:
                return 0
            print(json.dumps(result, ensure_ascii=False, indent=2))
            return int(not result["online"] or any(
                r["state"] != "saved" for r in result["branches"].values()))
        if options.drill:
            if options.online or options.branch:
                parser.error("演练不接受真实对象或在线查询")
            from .drill import rehearse
            result = rehearse()
        else:
            result = preview.preview(options.branch, options.online)
        print(json.dumps(result, ensure_ascii=False, indent=2))
    except (OSError, KeyError, TypeError, ValueError, subprocess.SubprocessError):
        parser.exit(1, "归档依据无法核实，保留现场。\n")
    return 0
