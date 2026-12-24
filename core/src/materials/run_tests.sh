#!/bin/sh
# 子目录独立可复跑测试入口：临时在 core/src/lib.rs 注册模块，跑完必恢复。
set -eu
DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT=$(CDPATH= cd -- "$DIR/../../.." && pwd)
LIB="$ROOT/core/src/lib.rs"

if ! git -C "$ROOT" diff --quiet HEAD -- core/src/lib.rs; then
  echo "core/src/lib.rs 与 HEAD 不一致，拒绝覆盖" >&2
  exit 2
fi

BACKUP=$(mktemp)
cp "$LIB" "$BACKUP"
restore() {
  cp "$BACKUP" "$LIB"
  rm -f "$BACKUP"
}
trap restore EXIT INT TERM

printf '\npub mod materials;\n' >> "$LIB"
cd "$ROOT"
STATUS=0
sh app/cargo.sh test --locked --offline -p records "$@" || STATUS=$?
exit "$STATUS"
