#!/bin/sh
# #67 子目录独立测试入口：临时把 `pub mod project;` 挂到 core/src/lib.rs，
# 真实编译运行本模块测试，结束时逐字节恢复 lib.rs。
# 若 lib.rs 开始时非干净状态（相对 HEAD 有改动），报错退出，绝不覆盖。
set -eu
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
LIB="$ROOT/core/src/lib.rs"
if [ -n "$(git -C "$ROOT" status --porcelain -- core/src/lib.rs)" ]; then
    echo "core/src/lib.rs 非干净状态，拒绝覆盖" >&2
    exit 1
fi
BACKUP="$(mktemp "${TMPDIR:-/tmp}/work-67-lib.XXXXXX")"
cp "$LIB" "$BACKUP"
restore() {
    cp "$BACKUP" "$LIB"
    rm -f "$BACKUP"
}
trap restore EXIT INT TERM
printf '\npub mod project;\n' >> "$LIB"
set +e
sh "$ROOT/app/cargo.sh" test --locked --offline -p records
CODE=$?
set -e
exit "$CODE"
