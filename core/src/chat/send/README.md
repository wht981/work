# 发送与回执

## 模块边界

- 稳定约束 同一请求只派发一次。失联保留未知，迟到证据只能更新原尝试。换环境不改历史，也不清草稿。
- 当前实现 [发送入口](../send.rs)在 Immediate 事务中先查原请求。[冻结](freeze.rs)解析一次路由，[登记](registration.rs)复核写权并提交，再调用执行端口。[回执](receipt.rs)按原快照判断是否更新。
- 演化条件 若新增身份字段，分开核对冻结内容、回执归属与实时路由条件。不得从当前选择推断原尝试。
- 入口 `send/receipt.rs#transition`
- 反例 `locality_tests.rs#foreign_generation_cannot_release_writer_or_consume_evidence`

[主动核对](reconcile.rs)复核请求主体，再登记查询、检查实时读权并按原快照查询。只将请求号与本次核对一致的回执交给通用回执处理。错返其他请求时，查询号仍已使用，另一请求的证据和写权保留，之后可独立入账。[入站](inbound.rs)按来源去重，冲突不能覆盖原消息。真实许可核销归派发域。

从仓库根复跑 `sh core/src/chat/run_tests.sh --lib chat::locality_tests::`。核对[两次变更](../LOCALITY.md)与[对话模块](../README.md)的组合验证边界。

#213 让重放判断、路由冻结、[目录与消息核对](../catalog.rs)和写权登记共用一个事务。
`chat_attempts` 插入后立即调用原 `spend_grant`。此时 `last_insert_rowid()` 指向
本次尝试，同号去重结果尚未写入。适配器须核对原请求和冻结输入，再登记相应动作。
失败则整笔回滚，事务提交前不允许调用执行端口。见
[登记失败与原号重试](../model_switch_tests.rs)。

主动核对时，执行适配器仅在派发账本已按原请求、Run 和消息版本确认未发并释放写权后，
才可转交 `NotSentClaim`。Chat 在回执事务内重读冻结输入、状态和修订，只对仍为
`unknown` 的原尝试登记证明并解除写权。切换后的选择与已耗许可不变。普通
`apply_receipt` 不能用未发声明解锁。见 [切换后核对](../model_switch_tests.rs)。

## 可信未发后的人工重试

在受信用户会话的 `Core::with_chat` 中，宿主取得本人确认后调用
`chat.retry_message(&new_request, original_request_id, new_grant_id, true)`。
只处理原 `chat.send`，仍使用原消息、修订和目标。新草稿留给下一条消息。
派发域确认未发并记录回执后，另行批准并绑定新的单次许可。许可早于证明、
证明缺失、原尝试未知或已受理都不能重试。重新打开不会触发执行。

[请求绑定](retry.rs)沿用原冻结输入，重试时追加原请求、新许可和来源标识。
[许可选择](../../compose/ports.rs)按当前请求的冻结记录核对指定许可。两张许可同时有效时，
重试只核销指定的一张。指定许可无效时拒绝，不改用另一张。普通发送仍要求候选唯一。
同号同参只重放本地结果。普通发送换号不能重发同一消息修订。
[组合入口](../../compose/chat.rs)在登记事务提交前核对两条 Run 及回执，
仅将新 Run 的 `retry_of` 绑定到原 Run。写权、许可核销、出站仍走原派发路径。
再次确证未发后，下一次只能从这次尝试继续。失败时停止新发送，保留原尝试供核对。

离线复跑 `sh app/cargo.sh test --locked --offline -p records --test manual_retry`。
[临时库对照](../../../tests/manual_retry.rs)覆盖双连接、登记中断和关联失败回滚。
