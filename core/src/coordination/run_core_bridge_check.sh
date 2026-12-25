#!/bin/sh
# #71 真实 #70 Core 纯 safe Rust 桥接验证：在 /tmp 隔离副本同时挂载
# `pub mod coordination;` 与 `pub mod dispatch;`，追加 core_bridge_tests.rs，
# 前台执行真实 cargo test。绝不修改作者工作树 lib.rs；退出码取真实 cargo 退出码。
set -eu

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/work-71-core-bridge.XXXXXX")"
cleanup() {
    rm -rf "$TMP"
}
trap cleanup EXIT INT TERM

mkdir -p "$TMP/src"
git -C "$ROOT" ls-files -z -c -o --exclude-standard | tar -C "$ROOT" --null -T - -cf - | tar -C "$TMP/src" -xf -

LIB="$TMP/src/core/src/lib.rs"
if grep -q 'pub mod coordination;' "$LIB" || grep -q 'pub mod dispatch;' "$LIB"; then
    echo "run_core_bridge_check.sh: 原 lib.rs 已含目标模块，退出。" >&2
    exit 1
fi
printf '\npub mod coordination;\npub mod dispatch;\n' >> "$LIB"
cat "$ROOT/core/src/coordination/core_bridge_tests.rs" >> "$TMP/src/core/src/coordination/tests.rs"

cd "$TMP/src"
set +e
sh app/cargo.sh test --locked --offline -p records > "$TMP/test.log" 2>&1
CODE=$?
set -e
cat "$TMP/test.log"

if grep -E '^warning: (unused|field|variable|struct|method|function|constant|type)' "$TMP/test.log"; then
    echo "run_core_bridge_check.sh: 存在编译 warning。" >&2
    exit 1
fi

grep -E '^error' "$TMP/test.log" && exit 1

RAN=$(grep -c '^test coordination::tests::real_core_safe_bridge_' "$TMP/test.log" || true)
echo "真实 Core safe Rust 桥接测试函数数: $RAN"
if [ "$CODE" -ne 0 ]; then
    exit "$CODE"
fi
if [ "$RAN" -lt 4 ]; then
    echo "真实 Core 桥接测试数不足 4（实际 $RAN）。" >&2
    exit 1
fi
if ! grep -q 'test result: ok' "$TMP/test.log" || grep -q 'test result: FAILED' "$TMP/test.log"; then
    exit 1
fi
echo "safe-rust real-Core bridge check PASSED"
exit 0
