"""Read-only task report and closed, disposable Git exercise."""
import argparse
import json

from flow.evidence import ERRORS
from .preview import inspect


def command(args):
    parser = argparse.ArgumentParser(prog="git work lifecycle backup", allow_abbrev=False)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--online", action="store_true", help="只读查询同名分支、主线及工单")
    mode.add_argument("--rehearse", action="store_true", help="只在新临时仓库演练")
    parser.add_argument("--json", action="store_true")
    opts = parser.parse_args(args)
    try:
        if opts.rehearse:
            from .drill import rehearse
            result = rehearse()
        else:
            result = inspect(opts.online)
    except ERRORS:
        parser.error("缺少可信证据，保留任务现场。请核对工作树根目录、分支、任务记录与 Git 版本。")
    print(json.dumps(result, ensure_ascii=False, indent=None if opts.json else 2))
    return 0
