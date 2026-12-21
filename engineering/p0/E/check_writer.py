"""Two local writers, two disposable profiles, one synthetic session log (POSIX)."""

import fcntl
import subprocess
import sys
import tempfile
from pathlib import Path

# B runs only while A explicitly allows it. No timing assumptions or real client.
WRITER_B = """
import fcntl
import sys
from pathlib import Path

with Path(sys.argv[1]).open("a") as lock:
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        sys.exit(23)
    log = Path(sys.argv[2])
    ordinal = len(log.read_text().splitlines()) + 1
    with log.open("a") as out:
        print(ordinal, file=out)
"""


def try_b(root, lock, log):
    result = subprocess.run(
        [sys.executable, "-I", "-B", "-c", WRITER_B, lock, log],
        cwd=root, stdin=subprocess.DEVNULL, timeout=10,
        env={"HOME": str(root / "b"), "TMPDIR": str(root)},
    )
    if result.returncode not in (0, 23):
        raise RuntimeError(f"writer B failed with exit {result.returncode}")
    return result.returncode == 0


def run(mode):
    with tempfile.TemporaryDirectory(prefix="work-e-writer-") as directory:
        root = Path(directory).resolve()
        for name in ("a", "b", "locks", "store", "other"):
            (root / name).mkdir()
        log, other = root / "store/events", root / "other/events"
        log.touch()
        other.touch()
        a, b = root / "a/lock", root / "b/lock"
        if mode != "profile":
            a = b = root / "locks/store"
        with a.open("a") as held:
            fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
            pending = len(log.read_text().splitlines()) + 1
            if mode == "recreated":
                a.unlink()  # Simulate deleting the coordination file during GC.
            if not try_b(root, root / "locks/other", other):
                raise RuntimeError("independent writer blocked")
            entered = try_b(root, b, log)
            with log.open("a") as out:
                print(pending, file=out)
        if not entered and not try_b(root, b, log):
            raise RuntimeError("writer still blocked after release")
        observed = (entered, log.read_text().splitlines(), other.read_text().splitlines())
        expected = (False, ["1", "2"], ["1"]) if mode == "stable" else (True, ["1", "1"], ["1"])
        if observed != expected:
            raise RuntimeError(f"{mode}: {observed}, expected {expected}")
        print(f"{mode}: B entered while A held lock = {entered}, log = {observed[1]}, other = {observed[2]}")


if __name__ == "__main__":
    for scenario in ("profile", "stable", "recreated"):
        run(scenario)
