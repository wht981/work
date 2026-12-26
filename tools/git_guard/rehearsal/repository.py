"""Local read-only object access and disposable, deterministic Git plumbing."""
import os
from pathlib import Path
import re
import subprocess
import tempfile
from contextlib import contextmanager

SHA = re.compile("[0-9a-f]{40}")
BRANCH = re.compile("[a-z0-9-]+/[1-9][0-9]*-[a-z0-9]+(?:-[a-z0-9]+)*")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def command(args, **kwargs):
    return subprocess.run(args, capture_output=True, stdin=subprocess.DEVNULL,
                          timeout=60, **kwargs)


def read(*args, **kwargs):
    return command(args, check=True, **kwargs).stdout.decode().strip()


def environment(home):
    paths = [p for p in os.environ["PATH"].split(os.pathsep) if p.startswith("/")]
    return dict(PATH=os.pathsep.join(paths), HOME=str(home), LC_ALL="C",
                GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
                GIT_NO_REPLACE_OBJECTS="1", GIT_NO_LAZY_FETCH="1",
                GIT_OPTIONAL_LOCKS="0", GIT_TERMINAL_PROMPT="0",
                GIT_ALLOW_PROTOCOL="", GIT_ATTR_NOSYSTEM="1")


def local(*args):
    return read("git", *args, env=environment("/var/empty"))


def refs():
    return dict(line.split(" ") for line in local(
        "for-each-ref", "--format=%(refname:strip=2) %(objectname)", "refs/heads/").splitlines())


class Objects:
    def __init__(self, directory):
        self.cwd = directory
        self.env = environment(directory)
        self.git("init", "--bare", "--template=", "-q")
        objects = Path(local("rev-parse", "--git-path", "objects")).resolve()
        require(os.pathsep not in str(objects), "对象目录不能含路径分隔符")
        self.env["GIT_ALTERNATE_OBJECT_DIRECTORIES"] = str(objects)
        for role in ("AUTHOR", "COMMITTER"):
            self.env[f"GIT_{role}_DATE"] = "2001-01-01T00:00:00Z"
            self.env[f"GIT_{role}_NAME"] = "Rehearsal"
            self.env[f"GIT_{role}_EMAIL"] = "offline@example.invalid"

    def call(self, *args):
        return command(["git", *args], cwd=self.cwd, env=self.env)

    def git(self, *args):
        return read("git", *args, cwd=self.cwd, env=self.env)

    def ancestor(self, old, new):
        result = self.call("merge-base", "--is-ancestor", old, new)
        require(result.returncode in (0, 1), "缺少提交或完整历史")
        return result.returncode == 0

    def merge(self, head, other):
        result = self.call("merge-tree", "--write-tree", "--name-only", "-z", head, other)
        require(result.returncode in (0, 1), "无法组合，检查共同历史和 Git 版本")
        tree, *paths = result.stdout.split(b"\0")
        if result.returncode:
            names = [safe_path(path) for path in paths[:paths.index(b"")]]
            return None, names
        merge = self.git("commit-tree", tree.decode(), "-p", head, "-p", other, "-m", "rehearsal")
        return merge, []

    def export(self, sha, destination):
        # No checkout hooks, filters, submodules, archive attributes or symlinks.
        rows = self.call("ls-tree", "-rz", sha)
        rows.check_returncode()
        entries = []
        for row in filter(None, rows.stdout.split(b"\0")):
            meta, raw = row.split(b"\t", 1)
            mode, kind, oid = meta.split()
            parts = raw.decode().split("/")
            require(mode in (b"100644", b"100755") and kind == b"blob"
                    and all(p.casefold() not in ("", ".", "..", ".git") for p in parts),
                    "只可导出普通文件")
            entries.append((destination.joinpath(*parts), mode, oid))
        result = subprocess.run(["git", "cat-file", "--batch"], cwd=self.cwd, env=self.env,
                                input=b"".join(oid + b"\n" for _, _, oid in entries),
                                capture_output=True, timeout=120, check=True)
        destination.mkdir(mode=0o700)
        offset = 0
        for path, mode, oid in entries:
            end = result.stdout.index(b"\n", offset)
            actual, kind, size = result.stdout[offset:end].split()
            offset = end + 2 + int(size)
            require(actual == oid and kind == b"blob" and offset <= len(result.stdout), "对象不完整")
            path.parent.mkdir(parents=True, exist_ok=True)
            with path.open("xb") as out:
                out.write(result.stdout[end+1:offset-1])
            path.chmod(0o700 if mode == b"100755" else 0o600)


def safe_path(raw):
    path = raw.decode(errors="replace")
    return path if re.fullmatch(r"[\w./-]{1,180}", path) and not re.search(
        r"[\w-]{30,}", path) else "[redacted]"


@contextmanager
def isolated(state):
    with tempfile.TemporaryDirectory(prefix="git-", dir=state) as directory:
        yield Objects(Path(directory))
