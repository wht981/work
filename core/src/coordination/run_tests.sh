#!/bin/sh
# #71 coordination 子目录独立可复跑测试入口。
# 开始时若 core/src/lib.rs 与 HEAD 不一致则报错退出、绝不覆盖；
# mktemp 备份原字节并 trap 恢复（成功、失败、信号均恢复）。
# 测试命令先落临时日志再取真实退出码，不依赖 tee/pipefail。
set -eu

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
LIB="$ROOT/core/src/lib.rs"
MARKER='pub mod coordination;'

if [ -n "$(git -C "$ROOT" status --porcelain -- core/src/lib.rs)" ] || ! git -C "$ROOT" diff --quiet HEAD -- core/src/lib.rs; then
    echo "run_tests.sh: core/src/lib.rs 与 HEAD 不一致，拒绝覆盖退出。" >&2
    exit 1
fi
if grep -qF "$MARKER" "$LIB"; then
    echo "run_tests.sh: core/src/lib.rs 已包含 $MARKER，拒绝重复挂载。" >&2
    exit 1
fi

BACKUP="$(mktemp -d "${TMPDIR:-/tmp}/work-71-lib.XXXXXX")"
cp "$LIB" "$BACKUP/lib.rs"
restore() {
    cp "$BACKUP/lib.rs" "$LIB"
    rm -rf "$BACKUP"
}
trap restore EXIT INT TERM

printf '\n// Temporary mount by core/src/coordination/run_tests.sh; restored on exit.\n%s\n' "$MARKER" >> "$LIB"

cd "$ROOT"
set +e
sh app/cargo.sh test --locked --offline -p records > "$BACKUP/test.log" 2>&1
CODE=$?
set -e
cat "$BACKUP/test.log"

COUNT="$(grep -c '^test coordination::tests::' "$BACKUP/test.log" || true)"
echo "coordination 模块测试函数数（执行行数）: $COUNT"
grep '^test coordination::tests::' "$BACKUP/test.log" || true
grep 'test result:' "$BACKUP/test.log" || true

if [ "$CODE" -ne 0 ]; then
    exit "$CODE"
fi
if grep -q 'test result: FAILED' "$BACKUP/test.log" || ! grep -q 'test result: ok' "$BACKUP/test.log"; then
    exit 1
fi
if [ "$COUNT" -lt 25 ]; then
    echo "coordination 模块测试数不足 25（实际 $COUNT）。" >&2
    exit 1
fi
exit 0
