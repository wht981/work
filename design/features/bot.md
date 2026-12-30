# Bot · 从可选配置到协作

## BOT-001 · 创建并选择 Bot

- 定义 有约定
- 产品 自由组织
- 预期 保存具名配置，核对模型和环境归属，普通对话可不选 Bot。
- 换序 编辑前目录已失效，使用前需重新核对。
- 禁止 保存不授权执行，模型同名不代表能力一致。
- 模块 coordination harness
- 接口 coordination.SaveBot
- 工单 #71 #154 #158 #245 #246
- 场景 T5
- 检查 core/src/coordination/tests.rs#t08_bot_config_versions_identity_and_model_ownership
- 缺口 配置归属与运行时真实能力需分别验证。

## BOT-002 · 对话中更换 Bot 版本

- 定义 有约定
- 产品 委托的连续性
- 预期 已有对话固定所选版本，主动升级后下一次发送采用新版，原尝试保留原配置身份。
- 换序 旧版本正在输出时编辑配置，再发送或重开。
- 禁止 不得把旧结果归给新 Bot 或无提示扩大权限。
- 模块 coordination chat dispatch events
- 接口 coordination.SaveBot chat.SelectChatTarget
- 工单 #66 #71 #155 #158 #165 #247 #248 #249 #252
- 场景 chat.unknown T1 T5
- 检查 core/src/coordination/tests.rs#t08_bot_config_versions_identity_and_model_ownership core/src/chat/tests.rs#receipt_source_matrix_requires_matching_frozen_identity
- 缺口 须复验主动升级、在途回复、停用和重开后的版本归属。

## BOT-003 · 暂停、重新启用或删除 Bot

- 定义 有约定
- 产品 委托的连续性
- 预期 检查在途运行、角色和未处理工作，再决定如何处置。
- 换序 禁用后重新启用，旧提案不得自动生效。
- 禁止 不得悄悄改派或终止已有运行。
- 模块 coordination dispatch
- 接口 coordination.ChangeBotState
- 工单 #71 #158 #161 #250
- 场景 T7
- 检查 core/src/coordination/tests.rs#t09_bot_disable_enable_pauses_director_stales_proposals_keeps_runs core/src/coordination/tests.rs#t10_bot_delete_requires_preview_roles_and_is_terminal
- 缺口 需组合复验并发删除、旧提示和延迟回执。

## BOT-004 · 删除或撤回 Bot 记忆来源

- 定义 有约定
- 产品 理解与成长
- 预期 按授权范围读取，来源失效后拒绝再次使用。
- 换序 生成预览后来源撤权，再次发送时须重新检查。
- 禁止 不得复制到其他身份或继续使用过期内容。
- 模块 coordination materials
- 接口 coordination.ChangeBotMemory
- 工单 #71 #158 #160 #251
- 场景 T6
- 检查 core/src/coordination/tests.rs#t11_bot_memory_crud_expiry_scope_and_source_revocation
- 缺口 尚需追踪缓存与上下文实际披露。

## BOT-005 · 让多个 AI 参与同一对话

- 定义 待定义
- 产品 自由组织
- 预期 候选为显式选择参与者，每条回复标明来源，能指定谁发言。
- 换序 A 正在回复时移除 B，B 的旧回执迟到。
- 禁止 不得默认全员转发、循环互答或启动任务编排。
- 模块 coordination chat events
- 接口 coordination.SetParticipation
- 工单 #71 #155 #157 #158
- 场景 T5
- 检查 core/src/coordination/tests.rs#t02_participation_six_combos_and_invalid_kinds
- 缺口 本人已暂停多 AI 群聊，先完成单 Bot，再推进任务编排。成员关系仅作参照。发言顺序、可见历史、费用和中断范围待定义。

## BOT-006 · 让 Director 提议协作

- 定义 有约定
- 产品 时间与专注
- 预期 提案面向明确任务和角色，由用户决定是否执行。
- 换序 更换 Director 或输入版本后再确认，旧提案应失效。
- 禁止 不把聊天、读取提案或加入群聊当作批准。
- 模块 coordination
- 接口 coordination.SetDirector coordination.ProposeCoordination coordination.SelectCoordination
- 工单 #71 #161 #162
- 场景 T7
- 检查 core/src/coordination/tests.rs#t13_director_change_stales_dependent_proposals_and_no_memory_copy core/src/coordination/tests.rs#t14_proposal_pairing_origin_and_director_snapshot_validation
- 缺口 需对照当前图版本和真实授权，不能由角色存在推导已执行。

## BOT-007 · 获准分派并把结果交回

- 定义 有约定
- 产品 委托的连续性
- 预期 依据确认过的任务图占用名额，交给仍在等的原工具或留待查看。
- 换序 父运行已结束或结果被复验退回，先核对来源、版本与授权。
- 禁止 不重复交还、不自动重启父运行、不代人验收。
- 模块 coordination dispatch delivery
- 接口 coordination.SelectCoordination execution.ReturnToolResult
- 工单 #161 #162 #163 #164 #166
- 场景 T7 T8 T10
- 检查 core/src/coordination/domain/swarm/tests.rs#original_waiting_tool_only_old_revision_ended_parent_and_duplicates_do_not_send
- 缺口 需把交付证据、复验范围与原尝试结合，再做组合演练。
