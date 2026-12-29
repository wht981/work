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

首读在内部批次缓存记录本档案当时最后一条日志的位置 `read_through`。它可能晚于本批末游标。重放先核权，核对订阅、游标、进度和原事务，再按日志顺序检查两个区间。

- 从起始游标之后到本批末游标，逐条核对当前可见变更、原批次引用及行内容。已隐藏的行仍占原引用位置，返回值只从获准的日志生成。若缓存漏掉可见变更，或原先跳过的行恢复可见，返回 `reset`，避免旧游标跳过消息。引用错位、内容变化或原日志缺失也不能交付半批。
- 从末游标之后到首读截点，按当前可见性重新判断 `more`。恢复可见的后续消息可从末游标取得。首读之后才写入的消息仍可补读，不改变旧批次的 `more`。

旧缓存没有 `read_through`，或该截点早于末游标、无法在原档案定位时，返回 `reset`。此字段仅用于内部缓存，不修改公共游标、批次或 SQLite 表结构。

遇到 `reset` 停止使用旧增量，经 `rebuild_view` 重新核权、取完整快照并读完分页，以末页的变更游标和新请求号订阅。重建失败保持暂停。收到 `denied` 不补查，重授后重新取页。来源投递的缺号由[消息流](../ingest/README.md)处理，订阅不按日志序号猜测被过滤的行。

## 同一对话的并行查询

查询 B 重建时可能先从 Chat 读到查询 A 尚在等候的消息。共享日志仍由[增量投影](../ingest/projection.rs)发布。B 的[末页游标](../query.rs)记录快照已包含、日志截点尚未覆盖的消息行 ID 与修订。翻页时日志已前进则保留冻结页的全部消息修订。[首读与缓存重放](changes.rs)按同一份记录去重，进度越过对应日志后移除记录。A 补齐缺号时仍能依序收到完整事务。见 `v4_j04_normal` 的 `parallel_rebuild`。

Core 为游标、订阅和消息流绑定用途、来源、档案。老版本未绑定来源的句柄不可继续使用，按原查询重新取页并用新请求号订阅。读取共享行时还会核对消息的原路由和 Run，换来源不继承旧记录。见 `v4_j05_reject` 的 `reject_other_source`。未修改公共契约或表结构。

运行 `sh app/cargo.sh test --locked --offline -p records --lib events::tests::stream::`。
其中 `cached_replay_` 三项覆盖缓存同时缺行与引用、末游标前恢复可见，以及末游标后恢复可见与首读后新增消息的区别。
`missing_cached_log_resets_instead_of_skipping_a_visible_message` 删除已成批的首条日志，
`changed_visible_log_cannot_replace_an_already_delivered_batch` 隐藏首行后改写第二行的同修订摘要，
`cached_batch_requires_matching_change_metadata_and_exact_row_references` 验证批次截点、修订、行引用和内容，
`expired_cursor_rebuilds_filtered_snapshot_and_rejects_delayed_old_stream` 验证过期后重建、过滤与重订阅。

[返回 Events](../../README.md)

## 原生通知与本地变更分开

[Core 接线](../../../compose/events.rs) 只接受可信宿主给出的身份、时钟和原生端口。
同一用户的独立观察窗口使用各自稳定的 `SessionPrincipal::with_purpose`，同一窗口重订沿用原用途。
读历史、普通视图订阅和原生观察互不代开。

1. 显式调用 `compose_subscribe_native_session`。Harness 校验能力与原生读权，提供临时句柄。
   [原生进度](native.rs) 用该句柄登记独立的 `NativeSession` 订阅，空查询号不会命中普通视图。
   原请求仅能找回仍有效的进度。开订结果不明时先核实原请求，不自动换号重试。
2. 适配器在原回调上固定订阅号、连接代次与完整 `NativeKey`。用 `compose_deliver_native_event`
   传入该绑定、当前游标、稳定事件号与内容引用。引用不携带正文或控制指令。每次先由 Harness
   复核订阅，再在更新游标的同一事务内核对主体、对话归属和授权版本。两次检查间若另一连接提交，
   本次不交付，保留原游标重新核对。有效新事件返回一次引用，同号同引用返回空，同号异引用拒绝。
   去重范围为同档案、观察主体、用途与原会话，沿用 Events 保留窗口。通知不写 Chat、Run 或审批。
3. 取消用 `compose_cancel_native_session` 先停止本地交付，再由 Harness 释放原观察资源。
   只有本地 `compose_cancel_view` 时不会主动调用原生端口，需带端口补做取消。撤权、换代或到期后
   不允许重用旧进度。重新观察须显式使用新请求号。

运行 `sh app/cargo.sh test --locked --offline -p records --test session_subscription`。
用例覆盖两窗口、临时库重开、撤回后立即重授、迟到通知与进度写入失败。真实协议回调另验。
