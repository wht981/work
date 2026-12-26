# 摄入与去重

## 模块边界

- 稳定约束 同一档案、来源、账户和事件号只接受同一份不可变内容。来源前进后再送原通知，不得重复更新投影或清理关联。
- 当前实现 [Batch::stage](../ingest.rs) 先排除旧代并重读来源。[Ledger::check](ledger.rs) 对照已持久化与批内暂存指纹，只有新通知进入[投影判断](projection.rs)。
- 演化条件 若改变迟到修订的处理，先核对各行是否接受和是否要登记事件号。若只变更同批重复的返回值，不应触及锚点清理或游标有效期。
- 入口 `domain/ingest/ledger.rs#check`
- 反例 `tests/replay.rs#duplicate_in_same_batch_and_after_source_advance_keeps_first_projection`

从仓库根运行 `sh core/src/events/run_tests.sh --lib events::tests::replay::`。
两次投递同一批次，来源已前进仍只留原行和一笔日志。另跑 `events::tests::dedup::` 核对低修订不会复活已删除行。
投影和去重写入只能借用同一笔事务。关联批次发生冲突时只提交隔离证据。

[返回 Events](../../README.md)
