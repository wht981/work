"""One local writer launch per issue. All writers share lifecycle's work-task.lock."""
import argparse
from contextlib import contextmanager
import fcntl
import json
import os
from pathlib import Path
import re
import secrets
import tempfile
import time

from guard import check_branch, git, require, value
from issues import available, live, number, status


def common_dir():
    return Path(os.fsdecode(git("rev-parse", "--git-common-dir")).rstrip("\n")).resolve()


@contextmanager
def locked():
    common = common_dir()
    with (common / "work-task.lock").open("a") as handle:
        fcntl.flock(handle, fcntl.LOCK_EX)
        yield


def path():
    return common_dir() / "work-launch.json"


def actor():
    from relay import identity, THREAD, KIMI
    who = identity()
    require(THREAD.fullmatch(who) or KIMI.fullmatch(who), "先核实当前聊天身份")
    return who


def load():
    file = path()
    require(not file.is_symlink(), "派工记录路径异常")
    if not file.exists():
        require(not file.with_suffix(".initialized").exists(), "派工记录丢失，先恢复备份")
        return {}
    try:
        from relay import THREAD, KIMI
        data = json.loads(file.read_text())
        require(data["version"] == 1 and isinstance(data["jobs"], dict), "派工记录版本异常")
        for key, row in data["jobs"].items():
            worker = row.get("worker")
            require(str(number(row["branch"])) == key and
                    re.fullmatch("[0-9a-f]{40}", row["base"]) and
                    re.fullmatch("[0-9a-f]{32}", row["token"]) and
                    (THREAD.fullmatch(row["planner"]) or KIMI.fullmatch(row["planner"])) and
                    row["state"] in ("reserved", "starting", "bound") and
                    (worker is None if row["state"] != "bound" else
                     THREAD.fullmatch(worker) or KIMI.fullmatch(worker)), "派工记录异常")
        return data["jobs"]
    except (KeyError, TypeError, ValueError, AttributeError) as exc:
        raise SystemExit("派工记录异常，保留现场核对") from exc


def save(jobs):
    file = path()
    with tempfile.NamedTemporaryFile("w", dir=file.parent, delete=False) as temp:
        json.dump(dict(version=1, jobs=jobs), temp)
        temp.flush()
        os.fsync(temp.fileno())
    os.replace(temp.name, file)
    file.with_suffix(".initialized").touch()


def unreserved(numbers):
    # Preflight is read-only. Only reserve under the shared lock grants a slot.
    jobs = load()
    taken = sorted(n for n in numbers if str(n) in jobs)
    require(not taken, f"已有派工预留 {taken}，用 lifecycle launch show 核对，勿重复创建")


def occupied(numbers):
    from lifecycle import active
    from relay import ledger
    from .inventory.readers import tree_index
    busy = {task["issue"] for task in active()}
    for name in tree_index():
        match = re.fullmatch(r"[^/]+/([1-9][0-9]*)-.+", name)
        if match:
            busy.add(int(match[1]))
    with ledger() as data:
        busy.update(int(n) for n in data["routes"])
    require(not busy.intersection(numbers), "同号工作树、任务或绑定已存在，核实原会话")


def confirm_base(base):
    require(value("rev-parse", "refs/heads/main") == base ==
            value("rev-parse", "refs/remotes/origin/main"), "主线已变化，暂停派工")


def reserve(branches, base):
    from .features.dispatch import baseline, require_free
    who = actor()
    for branch in branches:
        check_branch(branch)
    numbers = {number(b) for b in branches}
    require(len(numbers) == len(branches), "批内工单重复")
    unreserved(numbers)
    for n in sorted(numbers):
        item = live(n)
        available(item)
        require(status(item) == "ready", f"#{n} 不可派工")
    require_free(numbers)
    require(baseline() == base, "以最新主线重新预检")
    # Do not hold the local lock across network requests.
    with locked():
        confirm_base(base)
        occupied(numbers)
        unreserved(numbers)
        jobs = load()
        batch = {str(number(branch)): dict(branch=branch, planner=who, base=base,
                 state="reserved", token=secrets.token_hex(16), created=int(time.time()))
                 for branch in branches}
        jobs.update(batch)
        save(jobs)
        return batch


def available_worker(thread, key, branch, *, resume=False):
    """After start the launch slot disappears, but the relay route still owns the task."""
    from relay import archived, ledger, KIMI
    from lifecycle import active
    with ledger() as data:
        routes = data["routes"]
        existing = routes.get(key)
        require(not existing or (resume and existing == dict(branch=branch, thread=thread)),
                "该工单已有不同绑定，核对原会话")
        for other, route in routes.items():
            if other == key or route["thread"] != thread:
                continue
            require(other != "0" and not KIMI.fullmatch(thread) and archived(route["branch"]),
                    "该聊天已负责主规划或其他任务，核对执行者")
            require(not any(t["issue"] == int(other) for t in active()),
                    "该聊天还有在办任务，核对执行者")


def change(action, issue, token, *, thread=None, confirmed=False):
    from relay import THREAD, KIMI
    who = actor()
    key = str(issue)
    with locked():
        jobs = load()
        row = jobs.get(key)
        require(row and row["planner"] == who and row["token"] == token,
                "非原派工方或代次失效，禁止接管")
        if action == "begin":
            require(row["state"] == "reserved", "创建许可已使用，先回读宿主，禁止重发")
            confirm_base(row["base"])
            occupied({issue})
            row["state"] = "starting"
        elif action == "bind":
            require(row["state"] == "starting" and
                    (THREAD.fullmatch(thread) or KIMI.fullmatch(thread)), "未开始创建或聊天身份无效")
            require(who != thread and not any(j.get("worker") == thread for j in jobs.values()),
                    "不能将派工方或其他任务的执行者绑定为新聊天")
            available_worker(thread, key, row["branch"])
            row.update(state="bound", worker=thread)
        elif action == "cancel":
            require(confirmed and row["state"] != "bound", "仅可撤销已核实未创建的未绑定预留")
            occupied({issue})
            del jobs[key]
        else:
            raise SystemExit("未知派工操作")
        save(jobs)
        return dict(issue=issue, action=action, branch=row["branch"])


def check(issue, task):
    """Caller holds work-task.lock. No launch row means an existing/manual task."""
    jobs = load()
    row = jobs.get(str(issue))
    if jobs:
        from relay import identity
        worker = identity()
        require(not any(k != str(issue) and job.get("worker") == worker for k, job in jobs.items()),
                "该聊天已预留给其他任务")
    if row:
        require(row["state"] == "bound" and actor() == row["worker"],
                "派工尚未绑定本聊天，先等原规划方回读绑定，勿重复领取")
        require(task and task["branch"] == row["branch"] and task["base"] == row["base"],
                "派工分支或基线已变化，停止领取")
        available_worker(row["worker"], str(issue), row["branch"], resume=True)


def consumed(task):
    # A successful start has now persisted both the task record and the relay binding.
    jobs = load()
    if jobs.pop(str(task["issue"]), None):
        save(jobs)


def command(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    reserve_cmd = sub.add_parser("reserve", help="创建工作树和会话前，按整批固定分支独占预留")
    reserve_cmd.add_argument("branches", nargs="+")
    reserve_cmd.add_argument("--base", required=True)
    sub.add_parser("show").add_argument("issue", type=int, nargs="?")
    for action in ("begin", "bind", "cancel"):
        arg = sub.add_parser(action)
        arg.add_argument("issue", type=int)
        arg.add_argument("token")
        if action == "bind":
            arg.add_argument("thread")
        if action == "cancel":
            arg.add_argument("--confirmed-absent", action="store_true", required=True, dest="confirmed")
    args = vars(parser.parse_args(argv))
    action = args.pop("action")
    if action == "show":
        who = actor()
        out = {key: {k: v for k, v in row.items() if k != "token" or row["planner"] == who}
               for key, row in load().items() if not args["issue"] or int(key) == args["issue"]}
    elif action == "reserve":
        out = reserve(**args)
    else:
        out = change(action, **args)
    print(json.dumps(out, ensure_ascii=False))
