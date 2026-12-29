# Session · 从选环境到恢复

## SESSION-001 · 选择新上下文或接续原会话

- 定义 有约定
- 产品 人的连续性
- 预期 发送前预览新建、接续或分叉的可行性与限制。
- 换序 预览后切换档案或服务换代，原预览应失效。
- 禁止 不靠显示名复用账号，不在预览时发送。
- 模块 harness chat
- 接口 harness.PreviewSessionRoute
- 工单 #69 #154 #155
- 场景 chat.ready T5
- 检查 core/src/harness/tests/preview.rs#preview_resume_ready_persists_immutable_route core/src/harness/tests/preview.rs#preview_stale_after_reselection_or_generation_change
- 缺口 需核对实际客户端能力、不可用原因和撤销选择。

## SESSION-002 · 只读查看原生历史

- 定义 有约定
- 产品 人的连续性
- 预期 检查读权和无副作用能力后才可读取原生上下文。
- 换序 读完后切换账号，旧身份的结果不能显示在新账号。
- 禁止 不得顺带订阅、恢复、抢写权或派发。
- 模块 harness codex
- 接口 harness.InspectNativeSession
- 工单 #16 #69 #154
- 场景 T2 T5
- 检查 core/src/harness/tests/observation.rs#inspect_requires_side_effect_free_and_grant
- 缺口 不同协议是否真能无副作用读取需逐一复验。

## SESSION-003 · 订阅后停止接收事件

- 定义 有约定
- 产品 时间与专注
- 预期 显式订阅，过期、撤权或代次变化时停止。
- 换序 取消后收到迟到事件，应按原订阅和代次过滤。
- 禁止 不能把收到通知当作写权或审批权。
- 模块 harness events
- 接口 harness.SubscribeNativeSession events.CancelView
- 工单 #69 #73 #157
- 场景 T2 T3 T5
- 检查 core/src/harness/tests/observation.rs#subscribe_deadline_replay_and_cancel core/src/harness/tests/observation.rs#subscription_stops_on_revoke_expiry_and_generation
- 缺口 不同协议重放、订阅与消息视图仍需接线验证。

## SESSION-004 · 两端竞争同一执行上下文

- 定义 有约定
- 产品 委托的连续性
- 预期 同一线程在前次未结束时只能保留一个写入者。
- 换序 断线重开或路由改名后再次发送，应识别在途尝试。
- 禁止 不得通过别名或旧许可绕过占用。
- 模块 chat harness dispatch
- 接口 execution.SubmitRun harness.PreviewSessionRoute
- 工单 #69 #155 #156 #165
- 场景 chat.unknown T9
- 检查 core/src/chat/scenario_tests.rs#writer_lock_blocks_same_thread_until_terminal core/src/harness/tests/binding.rs#bind_enforces_unique_native_key_under_racing_claims
- 缺口 本地互斥不能证明外部直连互斥，仍需按可信范围说明。

## SESSION-005 · 跨环境接续同一对话

- 定义 有约定
- 产品 人的连续性
- 预期 历史默认保留在 Work，向新环境披露前预览并确认接收者、内容范围和版本。
- 换序 预览后材料版本变更或撤权，应重新核对再交接。
- 禁止 不默认复制历史、原生线程、凭据或授权。
- 模块 chat harness materials compose
- 接口 harness.PreviewSessionRoute chat.SelectChatTarget
- 工单 #69 #154 #155 #160 #259
- 场景 T5 T6
- 检查 core/src/harness/tests/directory.rs#same_name_environments_do_not_inherit_snapshots_or_grants
- 缺口 需验证取消、撤权和目标变化后原确认不再放行，仍保留本地可读历史。

## SESSION-006 · 服务中断后重开核对

- 定义 有约定
- 产品 委托的连续性
- 预期 定位原尝试和写权，能确认的只读核对，不明继续保留未知。
- 换序 发送已发生但回执未到时服务换代，旧审批不可复用。
- 禁止 不得自动重试、接管、恢复发送或确认成功。
- 模块 dispatch pool compose
- 接口 execution.ReconcileRun execution.ReadRun
- 工单 #26 #156 #165 #166
- 场景 chat.unknown T4 T9
- 检查 core/src/dispatch/tests/faults.rs#interrupted_after_send_reopens_without_resend_or_takeover core/src/dispatch/tests/reconnect.rs#reconnect_cannot_reinstate_old_approval_or_stop_authority
- 缺口 离线重开与真实外部服务重启须分开复验。

## SESSION-007 · 退出应用后继续运行

- 定义 延期
- 产品 时间与专注
- 预期 仅保留问题，后续再决定是否支持完整退出后的持续任务。
- 换序 关窗、退出应用、服务崩溃分开讨论。
- 禁止 不由开发 Agent 夜间工作推导产品需求，不自动启动后台服务。
- 模块 pool dispatch
- 接口 —
- 工单 #26 #156
- 场景 —
- 检查 —
- 缺口 未排期，关联仅供定位，不作为交付或验收条件。
