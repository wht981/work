# 交还与后续核对的目标归属

## 模块边界

- 稳定约束 首次交还必须匹配原 Run、调用、复核 Run、交付及版本。已发送的结果不能因本地提交中断而再次发送。
- 当前实现 [交还流程](../returns.rs)用 [Target::matches](target.rs)核对冻结请求与桥接结果，提交时再核一次。重放只从目标相符且修订不旧的镜像刷新状态。披露许可、环境和实际回传由派发端核实。
- 演化条件 若新增目标字段，核对冻结请求、镜像和桥接返回值的对应关系。单独复验只读核对的错版反例，不能用首次交还通过推断后续核对也安全。
- 入口 `domain/returns/target.rs#matches`
- 反例 `locality_tests.rs#version_alone_invalidates_bridge_and_commit`

从仓库根运行 `sh core/src/coordination/run_tests.sh --lib version_alone_invalidates_bridge_and_commit`。只把版本 C 换成 B，桥接和直接提交均应拒绝，正确结果仍可提交并重放。

[后续核对](../reconcile.rs)校验 returnId，并复用 Target 比对 Run、调用、复核 Run、交付及版本。预检后原记录变动时，提交前重新核对。重放须有[一致的历史证据](history.rs)，旧缓存错版或缺证时保留原记录，不补送，不代为纠正。参见[历史反例](../../LOCALITY.md#存量反例)与[恢复测试](../../tests/return_history.rs)。

[返回协作域](../../README.md)
