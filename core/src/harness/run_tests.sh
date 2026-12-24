#!/bin/sh
# Standalone repeatable test entry for the harness module (issue #69).
# The committed core/src/lib.rs does not register this module, so this
# script temporarily mounts it, runs the real crate tests and always
# restores lib.rs to its original bytes — on success, failure or signal.
set -eu

ROOT=$(git rev-parse --show-toplevel)
LIB="$ROOT/core/src/lib.rs"
MARKER='pub mod harness;'

# Refuse to run over someone else's uncommitted lib.rs changes.
if ! git -C "$ROOT" diff --quiet -- core/src/lib.rs; then
  echo "run_tests.sh: core/src/lib.rs 有未提交改动，退出以避免覆盖。" >&2
  exit 1
fi
if grep -qF "$MARKER" "$LIB"; then
  echo "run_tests.sh: core/src/lib.rs 已包含 $MARKER，退出以避免重复挂载。" >&2
  exit 1
fi

BACKUP=$(mktemp -d)
cp "$LIB" "$BACKUP/lib.rs"
restore() {
  cat "$BACKUP/lib.rs" > "$LIB"
  rm -rf "$BACKUP"
}
trap restore EXIT INT TERM

printf '\n// Temporary mount by core/src/harness/run_tests.sh; restored on exit.\n%s\n' "$MARKER" >> "$LIB"

cd "$ROOT"
set +e
sh app/cargo.sh test --locked --offline -p records 2>&1 | tee "$BACKUP/test.log"
set -e
# POSIX sh has no PIPESTATUS; judge from the captured test output.
if grep -q 'test result: FAILED' "$BACKUP/test.log" || ! grep -q 'test result: ok' "$BACKUP/test.log"; then
  STATUS=1
else
  STATUS=0
fi

COUNT=$(grep -c '^test harness::tests::' "$BACKUP/test.log" || true)
echo "harness 模块测试函数数（执行行数）: $COUNT"
grep '^test harness::tests::' "$BACKUP/test.log" || true
grep 'test result:' "$BACKUP/test.log" || true
exit "$STATUS"
