# 查询重建

## 模块边界

- 稳定约束 重建只替换本查询快照，不能降低共享当前修订。失败保留原快照与句柄，其他读者的订阅不受影响。
- 当前实现 [rebuild_view](rebuild.rs) 先验证读者与查询，再读取并检查完整快照。同一事务完成快照替换、查询换代、关闭旧流及[首屏签发](../query.rs)。
- 演化条件 若更改首屏过滤，复核普通查询与重建是否仍共用可见性判断。若改变快照来源，复核过期数据和读取失败，避免影响后续事件摄入。
- 入口 `domain/query/rebuild.rs#rebuild_view`
- 反例 `tests/rebuild.rs#b3_rebuild_is_query_scoped_and_does_not_touch_other_queries_or_readers`

从仓库根运行 `sh core/src/events/run_tests.sh --lib events::tests::rebuild::`。
同时核对撤权后快照读取为零、失败保旧句柄和旧快照不能使迟到事件生效。

[返回 Events](../../README.md)
