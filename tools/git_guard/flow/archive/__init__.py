"""Read-only by default. Return requires explicit prior consent from the task owner."""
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
    mode.add_argument("--release", metavar="SHA", help="原负责人交还本工作树，允许完整合入后回收")
    mode.add_argument("--withdraw", metavar="SHA", help="撤销指定版本的交还")
    mode.add_argument("--collect", action="store_true", help="仅在主工作树处理已明确交还的任务")
    mode.add_argument("--background", action="store_true", help=argparse.SUPPRESS)
    options = parser.parse_args(args)
    try:
        if options.release is not None or options.withdraw is not None or options.collect:
            if options.branch or options.online or options.drill:
                parser.error("交还与回收选项单独使用")
            from . import retire
            if options.collect:
                print(json.dumps(retire.collect(), ensure_ascii=False))
            else:
                print(retire.release(options.release or options.withdraw, options.withdraw is not None))
            return 0
        if options.protect or options.background:
            if options.branch or options.online or options.drill:
                parser.error("保护模式单独使用，核对当前克隆")
            from .watch import scan
            result = scan(options.background)
            if result is None:
                return 0
            if options.background and result["online"]:
                from .retire import background
                background()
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
