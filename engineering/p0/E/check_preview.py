"""在一次性空仓验证差异摘要是否改变索引。只需要 Python 3 和 Git。"""

import os
from pathlib import Path
import subprocess
import tempfile


def check(condition, message):
    if not condition:
        raise RuntimeError(message)


def experiment(root):
    repo = root / "sample"
    repo.mkdir()
    # 不继承调用者的 GIT_DIR、GIT_INDEX_FILE、凭证助手、全局配置或 Hook。
    env = {"HOME": str(root), "PATH": os.environ["PATH"], "LC_ALL": "C",
           "GIT_CONFIG_NOSYSTEM": "1", "GIT_TERMINAL_PROMPT": "0"}

    def git(*args):
        return subprocess.run(["git", *args], cwd=repo, env=env, check=True,
                              capture_output=True, text=True).stdout.rstrip("\n")

    print(git("--version"))
    git("init", "-q")
    git("-c", "user.name=Example", "-c", "user.email=example@example.invalid",
        "commit", "-q", "--allow-empty", "-m", "synthetic baseline")
    base = git("rev-parse", "HEAD")
    new_file = repo / "draft.txt"
    new_file.write_text("synthetic draft\n", encoding="utf-8")
    before = git("status", "--porcelain=v1")
    check(before == "?? draft.txt" and not git("ls-files", "--stage"), "初始索引异常")

    # 对照组只查询。单看 diff 会漏掉未跟踪文件。
    check(not git("diff", "--numstat", base), "意外包含未跟踪文件")
    check(git("ls-files", "--others", "--exclude-standard") == "draft.txt", "漏掉新文件")
    check(not git("ls-files", "--stage"), "对照组改变了索引条目")
    print("对照组 | 未跟踪清单可见 draft.txt，索引条目为 0")

    # 只复现被研究的 Git 操作，不启动客户端。
    git("add", "-N", ".")
    summary = git("diff", "--numstat", base)
    after = git("status", "--porcelain=v1")
    entry = git("ls-files", "--stage")
    check(summary == "1\t0\tdraft.txt", "摘要未计入新文件")
    check(after == " A draft.txt" and entry.endswith("\tdraft.txt"), "未复现意向添加")
    check(not git("diff", "--cached", "--name-only"), "文件内容已暂存")
    print(f"反例   | {before!r} → {after!r}，索引新增 1 项，摘要 +1 / -0，内容未暂存")

    git("add", "-N", ".")
    check(git("ls-files", "--stage") == entry and git("rev-parse", "HEAD") == base,
          "重复后索引条目或提交不同")
    check(new_file.read_bytes() == b"synthetic draft\n", "工作文件内容变化")
    print("重复   | 索引仍有该条目，提交和文件内容不变")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="work-p0-e-") as directory:
        experiment(Path(directory))
