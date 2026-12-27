# Events · 查找与视图更新

## EVENTS-001 · 按读权查找并翻页

- 定义 有约定
- 产品 自由组织
- 预期 按当前权限查找可见内容，排序稳定，下一页沿用原查询。
- 换序 两次翻页间发生更新或切换账号，拒绝错误游标。
- 禁止 不从搜索结果透露隐藏摘要或不可读数量。
- 模块 events
- 接口 events.QueryView
- 工单 #48 #73 #157
- 场景 —
- 检查 core/src/events/tests/views.rs#query_orders_by_updated_desc_then_row_id_and_filters_entry_permission core/src/events/tests/paging.rs#cursor_binding_rejects_wrong_query_limit_reader_and_kind
- 缺口 需复验跨域过滤和同名项目排序。

## EVENTS-002 · 订阅变化并切换视图

- 定义 有约定
- 产品 人的连续性
- 预期 对同一视图增量更新，离开后可取消接收。
- 换序 先订阅再撤权，迟到增量不得继续显示。
- 禁止 重放不重复插入，取消旧订阅不影响新视图。
- 模块 events chat
- 接口 events.SubscribeView events.ReadViewChanges events.CancelView
- 工单 #73 #157
- 场景 chat.accepted
- 检查 core/src/events/tests/subscriptions.rs#subscribe_request_id_is_idempotent_and_conflicts_on_different_input core/src/events/tests/revocation.rs#revocation_blocks_everything_and_zero_snapshot_reads
- 缺口 需复验页面切换和旧流迟到时消息归属。

## EVENTS-003 · 视图失步后重建

- 定义 有约定
- 产品 人的连续性
- 预期 游标失效后重新取得有效快照，重建成功才切换视图。
- 换序 重建期间失败，保留原快照和仍有效的句柄。
- 禁止 不把缺少快照解释为删除，也不重跑原操作。
- 模块 events
- 接口 events.RebuildView
- 工单 #73 #157 #165
- 场景 T9
- 检查 core/src/events/tests/rebuild.rs#rebuild_atomically_switches_projection_and_closes_query_subscriptions core/src/events/tests/rebuild.rs#rebuild_failure_keeps_old_view_and_old_handles_working
- 缺口 重建与原生重连交错时需对照真实来源。
