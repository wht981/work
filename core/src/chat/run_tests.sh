#!/bin/sh
# core/src/chat 独立可复跑测试入口（#66）。
# CI 不加载未注册模块：本脚本临时把 `pub mod chat;` 挂入 core/src/lib.rs，
# 运行 records crate 的真实编译与测试，无论成败都用 trap 逐字节恢复
# lib.rs。若 lib.rs 已有非预期改动则报错退出，绝不覆盖。
set -eu
cd "$(dirname "$0")/../../.."
LIB=core/src/lib.rs
MARKER='pub mod chat;'

if ! git diff --exit-code -- "$LIB" >/dev/null 2>&1; then
  echo "run_tests.sh: $LIB 已有未暂存改动，拒绝覆盖" >&2
  exit 1
fi
if ! git diff --cached --exit-code -- "$LIB" >/dev/null 2>&1; then
  echo "run_tests.sh: $LIB 已有暂存改动，拒绝覆盖" >&2
  exit 1
fi

BACKUP="$(mktemp "${TMPDIR:-/tmp}/work-chat-lib.XXXXXX")"
cp "$LIB" "$BACKUP"
restore() {
  cp "$BACKUP" "$LIB"
  rm -f "$BACKUP"
}
trap restore EXIT INT TERM

printf '\n%s\n' "$MARKER" >> "$LIB"
set +e
sh app/cargo.sh test --locked --offline -p records
CODE=$?
set -e
restore
trap - EXIT INT TERM
if ! git diff --exit-code -- "$LIB" >/dev/null 2>&1; then
  echo "run_tests.sh: $LIB 恢复后仍有差异" >&2
  exit 1
fi
exit $CODE
