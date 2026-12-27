"""Shared input bounds, normalized UTC timestamps and display fields."""
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import stat
import subprocess

REPO = "wht981/work"
WEB = "https://github.com/" + REPO
BRANCH = re.compile(r"[a-z0-9-]+/([1-9]\d*)-[a-z0-9]+(?:-[a-z0-9]+)*", re.ASCII)
SECRET = re.compile(r"(?i)(?:@|[/\\~]|://|[a-z0-9_-]{32,}|gh[pousr]_|github_pat_|sk-|"
                    r"key\b|token|secret|bearer|password|cookie|authorization|密钥|密码|令牌|[\x00-\x1f\x7f])")


def require(condition):
    if not condition:
        raise ValueError("invalid source")


def branch_name(name):
    require(isinstance(name, str) and len(name) <= 160 and BRANCH.fullmatch(name))
    return name


def sha(value):
    require(isinstance(value, str) and re.fullmatch("[a-f0-9]{40}", value) and value != "0"*40)
    return value


def caption(text, limit=64):
    if not isinstance(text, str) or SECRET.search(text) or not text.isprintable():
        return "（已省略）"
    return text[:limit]


def utc(timestamp):
    return datetime.fromtimestamp(timestamp, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def epoch(value):
    require(isinstance(value, str) and re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?(?:Z|\+00:00)", value))
    return int(datetime.fromisoformat(value.replace("Z", "+00:00")).timestamp())


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs))
    return result


def decode(data):
    return json.loads(data.decode("utf-8"), object_pairs_hook=unique)


def read_file(path, limit=2**20):
    path = Path(path)
    require(not path.is_symlink() and stat.S_ISREG(path.stat().st_mode))
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    require(len(data) <= limit)
    return data


def run(*args, data=b"", foreign_tree=False):
    env = dict(os.environ, GIT_OPTIONAL_LOCKS="0", GIT_TERMINAL_PROMPT="0", GIT_NO_LAZY_FETCH="1",
               GIT_NO_REPLACE_OBJECTS="1", GH_PROMPT_DISABLED="1", GH_NO_UPDATE_NOTIFIER="1")
    if foreign_tree:
        # A git alias in a linked checkout exports the caller's repository even with git -C.
        # Only re-discover the target repository. Keep read-only and prompt restrictions.
        for key in ("GIT_DIR", "GIT_COMMON_DIR", "GIT_WORK_TREE", "GIT_IMPLICIT_WORK_TREE",
                    "GIT_INDEX_FILE", "GIT_PREFIX", "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                    "GIT_GRAFT_FILE", "GIT_REPLACE_REF_BASE", "GIT_SHALLOW_FILE", "GIT_NAMESPACE"):
            env.pop(key, None)
    return subprocess.run(args, input=data, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                          env=env, timeout=25, check=True).stdout
