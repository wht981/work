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

## 缺口与恢复

重放先核对缓存的订阅、起止游标、截点、进度和原事务，再按当前可见性过滤。按原批次顺序核对每个 `upsert` 的行引用。已隐藏的行仍占原位置，返回值只从当前获准的日志生成。可见变更及行内容须与原批一致。缺少引用行、含未引用行、内容不一致、日志缺失、顺序错误或下一位置无法核对时返回 `reset`，不交付半批。`more` 也要复核后续可见性。

遇到 `reset` 停止使用旧增量，经 `rebuild_view` 重新核权、取完整快照并读完分页，以末页的变更游标和新请求号订阅。重建失败保持暂停。收到 `denied` 不补查，重授后重新取页。来源投递的缺号由[消息流](../ingest/README.md)处理，订阅不按日志序号猜测被过滤的行。

运行 `sh app/cargo.sh test --locked --offline -p records --lib events::tests::stream::`。
其中 `missing_cached_log_resets_instead_of_skipping_a_visible_message` 删除已成批的首条日志，
`changed_visible_log_cannot_replace_an_already_delivered_batch` 隐藏首行后改写第二行的同修订摘要，
`cached_batch_requires_matching_change_metadata_and_exact_row_references` 验证批次截点、修订、行引用和内容，
`expired_cursor_rebuilds_filtered_snapshot_and_rejects_delayed_old_stream` 验证过期后重建、过滤与重订阅。

[返回 Events](../../README.md)
