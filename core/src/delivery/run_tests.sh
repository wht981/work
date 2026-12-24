#!/bin/sh
# 独立复跑 core/src/delivery/ 的单元测试：临时把 `pub mod delivery;` 挂到
# core/src/lib.rs，编译运行 records crate 的本模块测试，退出前逐字节恢复
# lib.rs。集成方（#74）负责正式根注册；本脚本不改动任何其他文件。
set -eu
cd "$(git rev-parse --show-toplevel)"
LIB=core/src/lib.rs
if ! git diff --exit-code -- "$LIB" >/dev/null; then
  echo "run_tests.sh: $LIB 不干净，拒绝运行" >&2
  exit 1
fi
BACKUP=$(mktemp)
cp "$LIB" "$BACKUP"
restore() {
  cp "$BACKUP" "$LIB"
  rm -f "$BACKUP"
}
trap restore EXIT
trap 'restore; exit 130' INT
trap 'restore; exit 143' TERM
printf '\npub mod delivery;\n' >> "$LIB"
set +e
sh app/cargo.sh test --locked --offline -p records
CODE=$?
set -e
restore
trap - EXIT INT TERM
git diff --exit-code -- "$LIB"
exit "$CODE"
