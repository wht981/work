# 订阅补读

## 模块边界

- 稳定约束 当前读权优先于句柄状态与游标期限。补读一次交付完整可见事务，空批不推进。失败后必须能从原进度继续。
- 当前实现 [订阅核权](../subscription.rs)检查读者、归属、查询权限与订阅状态。[游标解析](../cursor.rs)检查用途、绑定、代次和期限。[补读](changes.rs)重新过滤缓存，或把下一游标、批次与进度一起写入。
- 演化条件 若调整过期返回，直接补读与重放缓存中的下一游标都要验证。不要同时改变订阅寿命、事件去重或撤权后的返回顺序。
- 入口 `domain/subscription/changes.rs#read_view_changes`
- 反例 `tests/expiry.rs#expired_subscription_cursor_resets_on_cache_hit_and_direct_read`

从仓库根运行 `sh core/src/events/run_tests.sh --lib events::tests::expiry::`。
进度游标到期时返回 Reset，订阅仍为 live。撤权后相同请求应返回 Denied。
再跑 `events::tests::atomicity::failed_next_progress`，确认第二次补读失败后旧批次仍能重放，已提交事件仍可去重。

[返回 Events](../../README.md)
