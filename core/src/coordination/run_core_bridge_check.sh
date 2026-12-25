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
if [ "$RAN" -lt 6 ]; then
    echo "真实 Core 桥接测试数不足 6（实际 $RAN）。" >&2
    exit 1
fi
if ! grep -q 'test result: ok' "$TMP/test.log" || grep -q 'test result: FAILED' "$TMP/test.log"; then
    exit 1
fi
echo "safe-rust real-Core bridge check PASSED"

# 外部 crate 视角验证公开签名可用（正向）且私有字段字面量构造/外置 req 替换编译期不可通过（反向）
cat > "$TMP/src/core/tests/ext_three_phase_api.rs" <<'EXT_POS'
use handoff::api::execution::{ToolReturn};
use records::coordination::{
    ActorContext, CoordResult, ExecutionCoordinationPort, LinkStepRunPlan, ReconcileReturnQueryPlan,
    ReturnOriginReady, ReturnReconcileOutcome,
};

#[test]
fn external_public_three_phase_signatures_and_getters_compile() {
    let _: fn(&LinkStepRunPlan) -> &str = LinkStepRunPlan::proposal_id;
    let _: fn(&LinkStepRunPlan) -> &str = LinkStepRunPlan::step_id;
    let _: fn(&LinkStepRunPlan) -> &str = LinkStepRunPlan::child_run_id;
    let _: fn(&LinkStepRunPlan) -> Option<&str> = LinkStepRunPlan::parent_run_id;
    let _: fn(&LinkStepRunPlan, &mut dyn ExecutionCoordinationPort) -> CoordResult<()> =
        LinkStepRunPlan::apply_bridge;
    let _: fn(&ReturnOriginReady) -> &str = ReturnOriginReady::request_id;
    let _: fn(&ReturnOriginReady, &ActorContext, &str, &mut dyn ExecutionCoordinationPort) -> CoordResult<ToolReturn> =
        ReturnOriginReady::run_bridge;
    let _: fn(&ReconcileReturnQueryPlan) -> &str = ReconcileReturnQueryPlan::request_id;
    let _: fn(&ReconcileReturnQueryPlan, &ActorContext, &str, &mut dyn ExecutionCoordinationPort) -> CoordResult<ReturnReconcileOutcome> =
        ReconcileReturnQueryPlan::run_bridge;
}
EXT_POS

set +e
(cd "$TMP/src" && sh app/cargo.sh test --locked --offline -p records --test ext_three_phase_api) > "$TMP/ext-pos.log" 2>&1
POS_CODE=$?
set -e
cat "$TMP/ext-pos.log"
if [ "$POS_CODE" -ne 0 ] || ! grep -q 'test result: ok' "$TMP/ext-pos.log"; then
    echo "外部 crate 正向三段式接口测试失败" >&2
    exit 1
fi

cat > "$TMP/src/core/tests/ext_neg_private.rs" <<'EXT_NEG_PRIV'
use records::coordination::{LinkStepRunPlan, ReconcileReturnQueryPlan, ReturnOriginReady};

#[allow(dead_code)]
fn bad_link_literal() {
    let _ = LinkStepRunPlan {
        proposal_id: String::new(),
        step_id: String::new(),
        child_run_id: String::new(),
        parent_run_id: None,
        already_linked: false,
        principal_key: String::new(),
    };
}

#[allow(dead_code)]
fn bad_ready_literal() {
    let _ = ReturnOriginReady {
        step_id: String::new(),
        proposal_id: String::new(),
        params: String::new(),
        req: handoff::api::execution::ReturnToolResult {
            request_id: String::new(),
            expected_revision: 0,
            run_id: String::new(),
            call_id: String::new(),
            review_run_id: String::new(),
            delivery_id: String::new(),
            version: String::new(),
        },
        principal_key: String::new(),
    };
}

#[allow(dead_code)]
fn bad_query_literal() {
    let _ = ReconcileReturnQueryPlan {
        run_id: String::new(),
        call_id: String::new(),
        params: String::new(),
        req: handoff::api::execution::ReconcileToolReturn {
            request_id: String::new(),
            return_id: String::new(),
            expected_revision: 1,
        },
        principal_key: String::new(),
    };
}
EXT_NEG_PRIV

set +e
(cd "$TMP/src" && sh app/cargo.sh check --locked --offline -p records --test ext_neg_private) > "$TMP/ext-neg-priv.log" 2>&1
NEG_PRIV_CODE=$?
set -e
cat "$TMP/ext-neg-priv.log"
E0451_COUNT=$(grep -c 'error\[E0451\]' "$TMP/ext-neg-priv.log" || true)
echo "外部 crate 私有字段反向检查: exit=$NEG_PRIV_CODE, E0451=$E0451_COUNT"
if [ "$NEG_PRIV_CODE" -eq 0 ] || [ "$E0451_COUNT" -lt 3 ]; then
    echo "私有字段字面量构造未被 E0451 拒绝。" >&2
    exit 1
fi

cat > "$TMP/src/core/tests/ext_neg_arity.rs" <<'EXT_NEG_ARITY'
use handoff::api::execution::{ReconcileToolReturn, ReturnToolResult};
use records::coordination::{ActorContext, ExecutionCoordinationPort, ReconcileReturnQueryPlan, ReturnOriginReady};

#[allow(dead_code)]
fn bad_return_swap(
    ready: &ReturnOriginReady,
    actor: &ActorContext,
    req: &ReturnToolResult,
    exec: &mut dyn ExecutionCoordinationPort,
) {
    let _ = ready.run_bridge(actor, "t", req, exec);
}

#[allow(dead_code)]
fn bad_reconcile_swap(
    plan: &ReconcileReturnQueryPlan,
    actor: &ActorContext,
    req: &ReconcileToolReturn,
    exec: &mut dyn ExecutionCoordinationPort,
) {
    let _ = plan.run_bridge(actor, "t", req, exec);
}
EXT_NEG_ARITY

set +e
(cd "$TMP/src" && sh app/cargo.sh check --locked --offline -p records --test ext_neg_arity) > "$TMP/ext-neg-arity.log" 2>&1
NEG_ARITY_CODE=$?
set -e
cat "$TMP/ext-neg-arity.log"
E0061_COUNT=$(grep -c 'error\[E0061\]' "$TMP/ext-neg-arity.log" || true)
echo "外部 crate 替换 req 反向检查: exit=$NEG_ARITY_CODE, E0061=$E0061_COUNT"
if [ "$NEG_ARITY_CODE" -eq 0 ] || [ "$E0061_COUNT" -lt 2 ]; then
    echo "外置 req 参数未被 E0061 拒绝。" >&2
    exit 1
fi

echo "external-crate encapsulation checks PASSED"
exit 0
