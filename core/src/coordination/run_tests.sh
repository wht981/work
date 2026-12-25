#!/bin/sh
# 模块独立测试入口。模块已正式注册在 core/src/lib.rs 时直接运行真实测试，
# 不临时改写 lib.rs；未注册的旧分支/隔离副本才在临时副本挂载测试。
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../../.." && pwd)
LIB="$ROOT/core/src/lib.rs"
MARKER='pub mod coordination;'

if grep -qF "$MARKER" "$LIB"; then
    cd "$ROOT"
    exec sh app/cargo.sh test --locked --offline -p records "$@"
fi

TMP_S=$(mktemp -d "${TMPDIR:-/tmp}/work-coordination-tests.XXXXXX")
trap 'rm -rf "$TMP_S"' EXIT INT TERM
mkdir -p "$TMP_S/src"
git -C "$ROOT" ls-files -z -c -o --exclude-standard | tar -C "$ROOT" --null -T - -cf - | tar -C "$TMP_S/src" -xf -
printf '\n%s\n' "$MARKER" >> "$TMP_S/src/core/src/lib.rs"
cd "$TMP_S/src"
exec sh app/cargo.sh test --locked --offline -p records "$@"
