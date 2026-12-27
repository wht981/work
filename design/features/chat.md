# Chat · 从起草到重开

## CHAT-001 · 新建普通对话

- 定义 有约定
- 产品 人的连续性
- 预期 从空白起草，新建后只出现一条对话，可先不选 Bot。
- 换序 同一请求双击应得到原结果，换正文复用原请求应报冲突。
- 禁止 不得在创建时派发或因此启动原生服务。
- 模块 chat
- 接口 chat.CreateChat
- 工单 #41 #66 #155
- 场景 —
- 检查 core/src/chat/tests.rs#request_ledger_replay_and_conflict
- 缺口 需在实际入口验证新建、重开及未选目标时零启动。

## CHAT-002 · 重命名已有对话

- 定义 待定义
- 产品 自由组织
- 预期 候选为直接改标题并保留消息、草稿和关联。
- 换序 旧窗口晚提交时展示冲突，重开仍可分辨哪个标题生效。
- 禁止 改标题不得创建副本、改写历史或中断执行。
- 模块 chat
- 接口 —
- 工单 #41 #66 #155
- 场景 —
- 检查 —
- 缺口 创建时有 title。改名动作、空标题、自动标题与手改优先级尚缺定义。

## CHAT-003 · 查找并重开旧对话

- 定义 有约定
- 产品 自由组织
- 预期 分页浏览旧对话，进入后按原顺序查看历史消息。
- 换序 切到另一条后旧页才返回，结果只能归到原对话。
- 禁止 不得重复插入边界消息或泄露不可读记录。
- 模块 chat events
- 接口 chat.ReadChat
- 工单 #66 #157
- 场景 —
- 检查 core/src/chat/tests.rs#list_and_messages_paginate_with_cursors
- 缺口 分页有单测，列表与消息快照并发更新仍需联调。

## CHAT-004 · 发送后归档对话

- 定义 待决定
- 产品 自由组织
- 预期 归档后可找回历史，在途尝试仍能按原身份核对。
- 换序 发送后先归档，再收到回执或消息，最后重开并恢复。
- 禁止 不因归档自动停跑、重发、改归属或把受理当完成。
- 模块 chat dispatch events
- 接口 chat.ChangeChat execution.ReconcileRun
- 工单 #66 #155 #156 #157
- 场景 chat.unknown chat.accepted T9
- 检查 core/src/chat/tests.rs#archive_restore_delete_and_impact core/src/chat/tests.rs#inbound_conflict_quarantine_and_archived_reject
- 缺口 现有测试分别覆盖归档和拒收归档入站。迟到消息保留位置、提醒与是否自动回列表待决定。

## CHAT-005 · 恢复或删除对话

- 定义 有约定
- 产品 自由组织
- 预期 恢复归档项可继续查看，删除前先核对影响与处置权限。
- 换序 预览后另一端写入，再用旧确认删除应被拒绝。
- 禁止 不可把归档当删除，读权限不提供处置权。
- 模块 chat
- 接口 chat.ChangeChat
- 工单 #66 #155
- 场景 —
- 检查 core/src/chat/tests.rs#archive_restore_delete_and_impact core/src/chat/tests.rs#write_requires_read_and_delete_requires_dispose
- 缺口 重开后关联任务和未确认尝试的处理需组合复验。

## CHAT-006 · 从历史分叉

- 定义 有约定
- 产品 人的连续性
- 预期 从指定消息和版本创建新对话，原历史不变。
- 换序 确认前源版本变化，需重新预览截断点。
- 禁止 不继承源草稿、旧写权或原生执行状态。
- 模块 chat harness
- 接口 chat.CreateChat
- 工单 #66 #69 #160
- 场景 —
- 检查 core/src/chat/tests.rs#fork_validates_source_cutoff_and_keeps_fresh_draft core/src/harness/tests/binding.rs#fork_binding_keeps_source_and_records_pairs
- 缺口 原生分叉不可用时的降级及披露内容仍需核对。

## CHAT-007 · 切换对话后恢复草稿

- 定义 有约定
- 产品 人的连续性
- 预期 保存文本、反向选区与检查点，重开回到已保存的版本。
- 换序 先改材料再恢复旧检查点，应复核位置与版本。
- 禁止 不得覆盖新草稿、顺带外查或发送。
- 模块 chat materials
- 接口 chat.SaveCheckpoint chat.RelocateCheckpoint
- 工单 #66 #68 #160
- 场景 T0
- 检查 core/src/chat/tests.rs#utf16_offsets_validate_and_reverse_selection_survives core/src/chat/tests.rs#reopen_recovers_saved_revisions_only core/src/chat/tests.rs#relocate_rejects_wrong_material_and_stale_confirmation
- 缺口 T0 仅作手选重开参照，跨窗口冲突与真实输入法仍待验证。

## CHAT-008 · 保存消息并纠正投递目标

- 定义 有约定
- 产品 委托的连续性
- 预期 保存消息后可追加纠正，新尝试使用新目标。
- 换序 先纠正再收到旧消息的回执，应按冻结身份处理。
- 禁止 不改写原文、不把旧回执交给新目标。
- 模块 chat dispatch
- 接口 chat.SaveMessage chat.CorrectMessageTarget
- 工单 #66 #155 #156
- 场景 chat.unknown T1
- 检查 core/src/chat/tests.rs#save_message_checks_and_correction_appends core/src/chat/tests.rs#corrected_target_routes_new_attempts_while_preserving_history
- 缺口 复验纠正与撤权并发时原尝试可见范围。

## CHAT-010 · 发送一句并查看回复

- 定义 有约定
- 产品 委托的连续性
- 预期 目录与许可有效时只发送一次，消息显示在原对话。
- 换序 重开后收到同来源消息，应去重并保留原顺序。
- 禁止 不得重复核销或把样例回复当真实执行。
- 模块 chat dispatch compose
- 接口 chat.SaveMessage execution.SubmitRun
- 工单 #66 #70 #155 #156 #165 #166
- 场景 chat.ready T1
- 检查 core/src/chat/scenario_tests.rs#scenario_ready_send_once_and_reply_attribution core/src/chat/tests.rs#inbound_register_dedups_by_source_ref
- 缺口 T1 覆盖离线装配，实际外部执行与显示需另验。

## CHAT-011 · 目录没准备好时继续起草

- 定义 有约定
- 产品 人的连续性
- 预期 读取中、无模型或断线时能编辑，暂不可提交。
- 换序 连接恢复后先复核目录和选择，再由人决定发送。
- 禁止 不得代选、丢选区、复用过期许可或自动排队。
- 模块 chat harness
- 接口 chat.SelectChatTarget harness.RefreshHarnessCapabilities
- 工单 #66 #69 #154 #155
- 场景 chat.loading chat.empty chat.offline
- 检查 core/src/chat/scenario_tests.rs#scenario_loading_empty_offline_blocked_zero_effects
- 缺口 不同客户端的离线目录提示和草稿恢复待复验。

## CHAT-012 · 未获发送许可

- 定义 有约定
- 产品 委托的连续性
- 预期 提交时解释受限原因，保留输入。
- 换序 先显示可发送，再撤权，应重新检查。
- 禁止 不得申请实例、启动或发送。
- 模块 chat dispatch pool
- 接口 execution.SubmitRun
- 工单 #26 #66 #70 #156
- 场景 chat.denied
- 检查 core/src/chat/scenario_tests.rs#scenario_denied_no_grant_zero_external_calls
- 缺口 外部适配器的启动计数需逐一验证。

## CHAT-013 · 确认未发后人工重试

- 定义 有约定
- 产品 委托的连续性
- 预期 能证明零发送时释放写权，保留草稿，新尝试需新许可。
- 换序 登记成功后申请失败，再次打开仍能区分未发和未知。
- 禁止 不得复用已核销许可或自行补发。
- 模块 chat dispatch pool
- 接口 execution.SubmitRun execution.ReconcileRun
- 工单 #26 #66 #156 #165
- 场景 chat.not-sent T9
- 检查 core/src/chat/scenario_tests.rs#scenario_not_sent_releases_writer_and_grant_stays_spent
- 缺口 需复核不同故障点可证明零发送的界线。

## CHAT-014 · 回执丢失后核对原尝试

- 定义 有约定
- 产品 委托的连续性
- 预期 按原尝试主动核对，先未知、后受理。
- 换序 切走改稿再回来，两次查询都定位原请求。
- 禁止 不得重发、覆盖新稿或提前解除写权。
- 模块 chat dispatch compose
- 接口 execution.ReconcileRun
- 工单 #66 #155 #156 #165 #166
- 场景 chat.unknown T9
- 检查 core/src/chat/scenario_tests.rs#scenario_unknown_two_reconciles_then_accepted core/src/chat/tests.rs#receipt_source_matrix_requires_matching_frozen_identity
- 缺口 需按候选版本复验重启、退订及跨服务代次。

## CHAT-015 · 失去核对权限

- 定义 有约定
- 产品 委托的连续性
- 预期 读权被撤销或过期时保持未知，仅展示允许的本地信息。
- 换序 第一次核对后失权，再次尝试须阻止外查。
- 禁止 不延长许可、不外查、不释放写权或补发。
- 模块 chat dispatch
- 接口 execution.ReconcileRun execution.RevokeExecutionGrant
- 工单 #66 #70 #156
- 场景 chat.revoked chat.expired T9
- 检查 core/src/chat/scenario_tests.rs#scenario_revoked_and_expired_never_query
- 缺口 需组合验证撤权与异步回执同时到达。

## CHAT-016 · 受理后等待结果

- 定义 有约定
- 产品 时间与专注
- 预期 受理记录和运行终态分别显示，停止查受理。
- 换序 新消息先显示，旧请求后到，仍应关联原轮。
- 禁止 不得标为已完成、创建验收或重复查受理。
- 模块 chat dispatch events
- 接口 execution.ReadRun events.ReadViewChanges
- 工单 #66 #73 #156 #157
- 场景 chat.accepted T1
- 检查 core/src/chat/scenario_tests.rs#scenario_accepted_stops_acceptance_queries
- 缺口 需验证流重放、快照重建和迟到终态。

## CHAT-021 · 在同一对话切换模型

- 定义 有约定
- 产品 委托的连续性
- 预期 选择新模型后复核目录、目标与版本，下一次提交走新目标。
- 换序 A 切 B 再切 A，先前 A 的迟到目录和错配回执须识别。
- 禁止 不迁移旧轮次、不默认共享上下文、不发给旧模型。
- 模块 chat harness dispatch
- 接口 chat.SelectChatTarget harness.PreviewSessionRoute
- 工单 #66 #69 #154 #155 #156
- 场景 chat.ready chat.loading T5
- 检查 core/src/chat/scenario_tests.rs#scenario_aba_switch_drops_stale_catalogs_and_foreign_receipts core/src/chat/tests.rs#select_target_checks_revision_ownership_route_and_location
- 缺口 需区分同环境换模型与跨环境接续，核对实际发送目标及费用提示。
